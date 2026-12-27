use karva_collector::{
    CollectedModule, CollectedPackage, CollectionSettings, ModuleType, collect_file_for_scheduling,
};

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::sync::Mutex;
use std::thread;

use anyhow::{Context as _, Result};
use camino::{Utf8Path, Utf8PathBuf};
use crossbeam_channel::unbounded;
use ignore::types::Types;
use ignore::{WalkBuilder, WalkState};
use karva_logging::Printer;
use karva_project::path::{TestPath, TestPathFunction};

/// Discovers test modules concurrently in the controller process.
///
/// Workers receive already-selected test paths, so repeating this directory
/// walk inside each worker would multiply collection cost.
pub struct ParallelCollector<'a> {
    /// Project root used to resolve collected module names.
    cwd: &'a Utf8Path,

    /// Syntax and discovery rules shared with single-file collection.
    settings: CollectionSettings<'a>,

    /// Report each skipped class once, in source path order across parallel walks.
    skipped_classes: Mutex<BTreeSet<(Utf8PathBuf, String)>>,

    /// Keep discovery within the requested execution parallelism.
    num_workers: usize,
}

enum CollectionMessage {
    Module(CollectedModule),
    Error(anyhow::Error),
}

impl<'a> ParallelCollector<'a> {
    /// Creates a controller-side collector rooted at `cwd`.
    pub fn new(cwd: &'a Utf8Path, settings: CollectionSettings<'a>, num_workers: usize) -> Self {
        Self {
            cwd,
            settings,
            skipped_classes: Mutex::default(),
            num_workers,
        }
    }

    fn collect_file(
        &self,
        path: &Utf8PathBuf,
        names: &[String],
    ) -> Result<Option<CollectedModule>> {
        Ok(collect_file_for_scheduling(
            path,
            self.cwd,
            &self.settings,
            names,
            |name| {
                let path = path.strip_prefix(self.cwd).unwrap_or(path);
                self.skipped_classes
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert((path.to_owned(), name.to_owned()));
            },
        )?)
    }

    /// Walks a directory concurrently while serializing package mutation on a receiver thread.
    fn collect_directory(&self, path: &Utf8PathBuf) -> Result<CollectedPackage> {
        let (tx, rx) = unbounded::<CollectionMessage>();

        let cloned_path = path.clone();

        // Spawn receiver thread to collect results
        let receiver_handle = thread::spawn(move || {
            let mut package = CollectedPackage::new(cloned_path);
            let mut first_error = None;

            for message in rx {
                match message {
                    CollectionMessage::Module(collected_module) => {
                        match collected_module.module_type() {
                            ModuleType::Test => {
                                package.add_module(collected_module);
                            }
                            ModuleType::Configuration => {
                                package.add_configuration_module(collected_module);
                            }
                        }
                    }
                    CollectionMessage::Error(error) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                    }
                }
            }

            if let Some(error) = first_error {
                Err(error)
            } else {
                Ok(package)
            }
        });

        let walker = self.create_parallel_walker(path)?;

        walker.run(|| {
            let tx = tx.clone();

            Box::new(move |entry| {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        if let Err(err) = tx.send(CollectionMessage::Error(
                            anyhow::Error::new(error).context("failed to walk test directory"),
                        )) {
                            tracing::warn!("failed to send walk error from worker thread: {err}");
                        }
                        return WalkState::Quit;
                    }
                };

                if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                    return WalkState::Continue;
                }

                let Ok(file_path) = Utf8PathBuf::from_path_buf(entry.into_path()) else {
                    return WalkState::Continue;
                };

                match self.collect_file(&file_path, &[]) {
                    Ok(Some(module)) => {
                        if let Err(err) = tx.send(CollectionMessage::Module(module)) {
                            tracing::warn!(
                                "failed to send collected module from worker thread: {err}"
                            );
                            return WalkState::Quit;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        if let Err(err) = tx.send(CollectionMessage::Error(error)) {
                            tracing::warn!(
                                "failed to send collection error from worker thread: {err}"
                            );
                            return WalkState::Quit;
                        }
                    }
                }

                WalkState::Continue
            })
        });

        // Drop the original sender to close the channel
        drop(tx);

        let package = receiver_handle
            .join()
            .map_err(|_| anyhow::anyhow!("Test collection thread panicked"))??;

        Ok(package)
    }

    /// Collects explicit files, functions, and directories into one package tree.
    ///
    /// All function selectors for a file share one parse, performed where its
    /// first selector appears so the first unreadable path is still the one
    /// reported. A whole-file selection does not replace them: a selector may
    /// name a function without the test prefix.
    pub fn collect_all(
        self,
        test_paths: Vec<TestPath>,
        printer: Printer,
    ) -> Result<CollectedPackage> {
        let mut session_package = CollectedPackage::new(self.cwd.to_path_buf());

        let mut function_names: HashMap<Utf8PathBuf, Vec<String>> = HashMap::new();
        for path in &test_paths {
            if let TestPath::Function(function) = path {
                function_names
                    .entry(function.path.clone())
                    .or_default()
                    .push(function.function_name.clone());
            }
        }

        for path in test_paths {
            match path {
                TestPath::Directory(dir_path) => {
                    let package = self.collect_directory(&dir_path)?;
                    session_package.add_package(package);
                }
                TestPath::Function(TestPathFunction {
                    path: file_path, ..
                }) => {
                    if let Some(names) = function_names.remove(&file_path)
                        && let Some(module) = self.collect_file(&file_path, &names)?
                    {
                        session_package.add_module(module);
                    }
                }
                TestPath::File(file_path) => {
                    if let Some(module) = self.collect_file(&file_path, &[])? {
                        session_package.add_module(module);
                    }
                }
            }
        }

        for (path, name) in self
            .skipped_classes
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            writeln!(
                printer.stream_for_message(),
                "warning[unsupported-test-class]: Karva does not collect test class `{name}` in `{path}`. Move its tests to module-level functions."
            )?;
        }
        session_package.shrink();

        Ok(session_package)
    }

    fn walker_threads(&self, available: usize) -> usize {
        // Zero asks ignore to pick its own thread count.
        self.num_workers.min(available).max(1)
    }

    /// Creates a configured parallel directory walker for Python file discovery.
    fn create_parallel_walker(&self, path: &Utf8PathBuf) -> Result<ignore::WalkParallel> {
        let num_threads = karva_static::max_parallelism()
            .context("Failed to determine collection worker count")?
            .get();

        Ok(WalkBuilder::new(path)
            .threads(self.walker_threads(num_threads))
            .standard_filters(true)
            .require_git(false)
            .git_global(false)
            .parents(true)
            .follow_links(true)
            .git_ignore(self.settings.respect_ignore_files)
            .types(python_file_types()?)
            .build_parallel())
    }
}

fn python_file_types() -> Result<Types> {
    let mut types = ignore::types::TypesBuilder::new();
    types
        .add("python", "*.py")
        .context("failed to register Python file pattern")?;
    types.select("python");
    types
        .build()
        .context("failed to build Python file type matcher")
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use super::*;

    use ruff_python_ast::PythonVersion;

    fn temp_path(dir: &tempfile::TempDir) -> &Utf8Path {
        Utf8Path::from_path(dir.path()).expect("temp path should be UTF-8")
    }

    fn collection_settings() -> CollectionSettings<'static> {
        CollectionSettings {
            python_version: PythonVersion::PY312,
            test_function_prefix: "test_",
            respect_ignore_files: true,
            collect_fixtures: false,
            collect_doctests: false,
        }
    }

    #[rstest::rstest]
    #[case(1, 8, 1)]
    #[case(2, 8, 2)]
    #[case(8, 2, 2)]
    #[case(0, 8, 1)]
    fn discovery_respects_worker_and_host_limits(
        #[case] requested: usize,
        #[case] available: usize,
        #[case] expected: usize,
    ) {
        let collector =
            ParallelCollector::new(Utf8Path::new("."), collection_settings(), requested);
        assert_eq!(collector.walker_threads(available), expected);
    }

    #[test]
    fn scheduling_collection_discards_module_context() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = temp_path(&temp_dir);
        let test_path = root.join("test_sample.py");
        std::fs::write(
            &test_path,
            indoc! {r#"
                """Example.

                >>> 1 + 1
                2
                """
                value = 1
                def test_sample(): assert value == 1
            "#},
        )
        .expect("write test file");
        let mut settings = collection_settings();
        settings.collect_doctests = true;

        let module = collect_file_for_scheduling(&test_path, root, &settings, &[], |_| {})
            .expect("collect file")
            .expect("module should collect");

        assert_eq!(module.test_function_defs[0].name.as_str(), "test_sample");
        assert_eq!(module.doctests[0].name, "doctest:@module");
        assert_eq!(module.source_text, "");
        assert!(module.module_body.is_empty());
    }

    #[test]
    fn selectors_for_one_file_are_collected_in_a_single_pass() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = temp_path(&temp_dir);
        let test_path = root.join("test_sample.py");
        std::fs::write(
            &test_path,
            "def test_a(): pass\ndef test_b(): pass\ndef test_c(): pass\n",
        )
        .expect("write test file");
        let select = |name: &str| {
            TestPath::Function(TestPathFunction {
                path: test_path.clone(),
                function_name: name.to_string(),
                parametrize_index: None,
            })
        };

        let package = ParallelCollector::new(root, collection_settings(), 1)
            .collect_all(
                vec![
                    select("test_c"),
                    select("test_missing"),
                    select("test_a"),
                    select("test_c"),
                ],
                Printer::default(),
            )
            .expect("collect selectors");

        // One pass yields source order; a pass per selector would yield selector order.
        let names = package.modules[&test_path]
            .test_function_defs
            .iter()
            .map(|function| function.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["test_a", "test_c"]);
    }

    #[cfg(unix)]
    #[test]
    fn collect_directory_reports_walker_errors() {
        use std::os::unix::fs::symlink;

        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = temp_path(&temp_dir);
        let test_path = root.join("test_sample.py");
        std::fs::write(&test_path, "def test_sample(): pass\n").expect("write test file");
        symlink(root, root.join("loop")).expect("create symlink loop");

        let collector = ParallelCollector::new(root, collection_settings(), 1);

        let error = collector
            .collect_directory(&root.to_path_buf())
            .expect_err("walker loop should fail collection");

        let error = error.to_string();
        assert!(
            error.contains("failed to walk test directory"),
            "unexpected error: {error}"
        );
    }
}
