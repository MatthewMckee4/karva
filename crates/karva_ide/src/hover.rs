use ruff_python_ast::{Expr, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::fixture::FixtureDefinition;
use crate::{FixtureId, FixtureResolution, FixtureScope, SourceAnalysis};

/// Source-only hover information for one fixture reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixtureHover {
    /// Fixture name under the cursor.
    pub name: String,

    /// UTF-8 byte range of the reference.
    pub range: TextRange,

    /// Source provider, or `None` for a built-in fixture.
    pub provider: Option<FixtureId>,

    /// Statically known fixture scope.
    pub scope: Option<FixtureScope>,

    /// Statically known autouse setting.
    pub auto_use: Option<bool>,

    /// Provider function signature, or built-in signature.
    pub source_signature: String,

    /// Explicit annotation for the injected fixture value, when available.
    pub value_type: Option<String>,

    /// Provider docstring, when statically available.
    pub docstring: Option<String>,

    /// Direct fixture dependencies by public name.
    pub dependencies: Vec<String>,
}

/// Resolves a fixture reference at a UTF-8 byte offset.
///
/// Only statically resolved references produce hover information. Rejected,
/// missing, and dynamic providers remain silent rather than showing a target
/// that runtime lookup cannot guarantee.
pub fn hover_fixture(analysis: &SourceAnalysis, offset: TextSize) -> Option<FixtureHover> {
    if let Some(reference) = analysis.fixture_model.local().iter().find_map(|fixture| {
        fixture
            .dependencies
            .iter()
            .find(|reference| reference.range.contains_inclusive(offset))
            .cloned()
    }) {
        return hover_from_resolution(
            analysis,
            reference.name.clone(),
            reference.range,
            &reference.resolution,
        );
    }

    for function in analysis
        .module
        .test_function_defs
        .iter()
        .chain(&analysis.module.fixture_function_defs)
    {
        if let Some(reference) = test_parameter_reference(analysis, function, offset) {
            return hover_from_name(analysis, reference.0, reference.1);
        }
    }

    for function in &analysis.module.test_function_defs {
        if let Some((name, range)) = use_fixtures_reference(analysis, function, offset) {
            return hover_from_name(analysis, name, range);
        }
    }

    None
}

/// Returns semantic context for statically resolved injection sites in source order.
///
/// Includes test parameters, fixture dependencies, and literal `usefixtures`
/// names. Ordinary Python parameters and unresolved or dynamic providers are
/// excluded. Uses the same resolution rules as hover, including built-ins and
/// ancestor overrides, without importing user code.
pub fn fixture_reference_hovers(analysis: &SourceAnalysis) -> Vec<FixtureHover> {
    let mut hovers = analysis
        .fixture_model
        .local()
        .iter()
        .flat_map(|definition| {
            definition.dependencies.iter().filter_map(|reference| {
                hover_from_resolution(
                    analysis,
                    reference.name.clone(),
                    reference.range,
                    &reference.resolution,
                )
            })
        })
        .collect::<Vec<_>>();
    for function in &analysis.module.test_function_defs {
        for parameter in function.parameters.iter_non_variadic_params() {
            if let Some((name, range)) =
                test_parameter_reference(analysis, function, parameter.parameter.name.range.start())
                && let Some(hover) = hover_from_name(analysis, name, range)
            {
                hovers.push(hover);
            }
        }
        for decorator in &function.decorator_list {
            let Expr::Call(call) = &decorator.expression else {
                continue;
            };
            if !analysis
                .fixture_model
                .is_use_fixtures_reference(function, &call.func)
            {
                continue;
            }
            for argument in &call.arguments.args {
                if let Expr::StringLiteral(literal) = argument
                    && let Some(range) = crate::fixture::single_string_content_range(literal)
                    && let Some((name, _)) =
                        use_fixtures_reference(analysis, function, range.start())
                    && let Some(hover) = hover_from_name(analysis, name, literal.range())
                {
                    hovers.push(hover);
                }
            }
        }
    }
    hovers.sort_by_key(|hover| hover.range.start());
    hovers
}

fn hover_from_name(
    analysis: &SourceAnalysis,
    name: String,
    range: TextRange,
) -> Option<FixtureHover> {
    if let Some(definition) = analysis.fixture_model.resolve(&name) {
        return Some(hover_from_definition(name, range, definition));
    }
    if !analysis.fixture_model.builtins_visible() {
        return None;
    }
    if let Some(definition) = analysis.fixture_model.builtin_definition(&name) {
        return Some(hover_from_builtin_definition(name, range, definition));
    }
    let builtin = crate::fixture::builtin_info(&name)?;
    Some(FixtureHover {
        name,
        range,
        provider: None,
        scope: Some(builtin.scope),
        auto_use: Some(false),
        source_signature: builtin.signature.to_owned(),
        value_type: None,
        docstring: Some(builtin.docstring.to_owned()),
        dependencies: Vec::new(),
    })
}

fn hover_from_resolution(
    analysis: &SourceAnalysis,
    name: String,
    range: TextRange,
    resolution: &FixtureResolution,
) -> Option<FixtureHover> {
    match resolution {
        FixtureResolution::Resolved(id) => {
            let definition = analysis.fixture_model.definition(id)?;
            if analysis
                .fixture_model
                .builtin_definition(&name)
                .is_some_and(|builtin| builtin.id == *id)
            {
                Some(hover_from_builtin_definition(name, range, definition))
            } else {
                Some(hover_from_definition(name, range, definition))
            }
        }
        FixtureResolution::Builtin => hover_from_name(analysis, name, range),
        FixtureResolution::Rejected(_)
        | FixtureResolution::Missing
        | FixtureResolution::Unknown => None,
    }
}

fn hover_from_builtin_definition(
    name: String,
    range: TextRange,
    definition: &FixtureDefinition,
) -> FixtureHover {
    FixtureHover {
        name,
        range,
        provider: None,
        scope: definition.scope,
        auto_use: definition.auto_use,
        source_signature: definition.signature.clone(),
        value_type: definition.value_type.clone(),
        docstring: definition.docstring.clone(),
        dependencies: definition
            .dependencies
            .iter()
            .map(|dependency| dependency.name.clone())
            .collect(),
    }
}

fn hover_from_definition(
    name: String,
    range: TextRange,
    definition: &FixtureDefinition,
) -> FixtureHover {
    FixtureHover {
        name,
        range,
        provider: Some(definition.id.clone()),
        scope: definition.scope,
        auto_use: definition.auto_use,
        source_signature: definition.signature.clone(),
        value_type: definition.value_type.clone(),
        docstring: definition.docstring.clone(),
        dependencies: definition
            .dependencies
            .iter()
            .map(|dependency| dependency.name.clone())
            .collect(),
    }
}

fn test_parameter_reference(
    analysis: &SourceAnalysis,
    function: &StmtFunctionDef,
    offset: TextSize,
) -> Option<(String, TextRange)> {
    let parameter = function
        .parameters
        .iter_non_variadic_params()
        .find(|parameter| parameter.parameter.name.range.contains_inclusive(offset))?;
    if !analysis
        .fixture_model
        .parameter_is_fixture(function, parameter.parameter.name.as_str())
    {
        return None;
    }
    let name = parameter.parameter.name.to_string();
    if analysis.fixture_model.blocked_names().contains(&name) {
        return None;
    }
    Some((name, parameter.parameter.name.range))
}

fn use_fixtures_reference(
    analysis: &SourceAnalysis,
    function: &StmtFunctionDef,
    offset: TextSize,
) -> Option<(String, TextRange)> {
    for decorator in &function.decorator_list {
        if !decorator.range().contains_inclusive(offset) {
            continue;
        }
        let Expr::Call(call) = &decorator.expression else {
            continue;
        };
        if !analysis
            .fixture_model
            .is_use_fixtures_reference(function, &call.func)
        {
            continue;
        }
        for argument in &call.arguments.args {
            let Expr::StringLiteral(literal) = argument else {
                return None;
            };
            let interior = crate::fixture::single_string_content_range(literal)?;
            if !interior.contains_inclusive(offset) {
                continue;
            }
            return Some((literal.value.to_str().to_owned(), interior));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use camino::{Utf8Path, Utf8PathBuf};
    use rstest::rstest;
    use ruff_python_ast::PythonVersion;

    use super::*;
    use crate::{
        SourceAnalysisSettings, SourceDocument, WorkspaceSourceIndex, analyze_source,
        analyze_source_with_parents,
    };

    fn settings() -> SourceAnalysisSettings {
        SourceAnalysisSettings {
            python_version: PythonVersion::PY312,
            python_classes: None,
            test_function_prefix: "test".to_owned(),
            try_import_fixtures: false,
        }
    }

    fn analysis(source: &str) -> crate::SourceAnalysis {
        analyze_source(
            &Utf8PathBuf::from("/project/test_example.py"),
            Utf8Path::new("/project"),
            source.to_owned(),
            &settings(),
        )
        .expect("source should analyze")
    }

    fn at(source: &str, marker: &str) -> TextSize {
        TextSize::try_from(source.find(marker).expect("marker exists")).expect("source fits")
    }

    #[test]
    fn hovers_local_fixture_with_signature_docstring_and_dependencies() {
        let source = indoc! {r#"
            from karva import fixture

            @fixture(scope="module")
            def database():
                """Open test database."""

            @fixture
            def wrapper(database): pass

            def test_example(wrapper): pass
        "#};
        let result = hover_fixture(
            &analysis(source),
            at(source, "wrapper):") + TextSize::from(2),
        )
        .expect("local fixture hover");
        assert_eq!(result.name, "wrapper");
        assert_eq!(result.scope, Some(FixtureScope::Function));
        assert_eq!(result.auto_use, Some(false));
        assert_eq!(result.dependencies, ["database"]);
        assert_eq!(result.docstring, None);
        assert!(
            result
                .source_signature
                .starts_with("def wrapper(database):")
        );

        let dependency = hover_fixture(
            &analysis(source),
            at(source, "database):") + TextSize::from(4),
        )
        .expect("dependency hover");
        assert_eq!(dependency.name, "database");
        assert_eq!(dependency.docstring.as_deref(), Some("Open test database."));
    }

    #[test]
    fn hovers_parent_override_provider() {
        let parent = SourceDocument::new(
            Utf8PathBuf::from("/project/conftest.py"),
            indoc! {r"
                from karva import fixture
                @fixture
                def database(): pass
            "}
            .to_owned(),
        );
        let source = indoc! {r"
            from karva import fixture
            @fixture
            def database(): pass

            def test_example(database): pass
        "};
        let current = SourceDocument::new(
            Utf8PathBuf::from("/project/test_example.py"),
            source.to_owned(),
        );
        let result = hover_fixture(
            &analyze_source_with_parents(current, [parent], Utf8Path::new("/project"), &settings())
                .expect("source should analyze"),
            at(source, "database):") + TextSize::from(2),
        )
        .expect("override hover");
        assert_eq!(
            result.provider.expect("provider").path,
            "/project/test_example.py"
        );
    }

    #[test]
    fn hovers_inherited_fixture_value_type() {
        let parent = SourceDocument::new(
            Utf8PathBuf::from("/project/conftest.py"),
            indoc! {r"
                from typing import Iterator
                from karva import fixture
                @fixture
                def client() -> Iterator[Client]:
                    yield Client()
            "}
            .to_owned(),
        );
        let source = "def test_example(client): pass\n";
        let current = SourceDocument::new(
            Utf8PathBuf::from("/project/test_example.py"),
            source.to_owned(),
        );
        let result = hover_fixture(
            &analyze_source_with_parents(current, [parent], Utf8Path::new("/project"), &settings())
                .expect("source should analyze"),
            at(source, "client):") + TextSize::from(2),
        )
        .expect("inherited fixture hover");
        assert_eq!(result.value_type.as_deref(), Some("Client"));
    }

    #[test]
    fn hovers_imported_fixture_value_type() {
        let source = indoc! {r"
            from support import client
            def test_example(client): pass
        "};
        let index = WorkspaceSourceIndex::from_documents(
            Utf8PathBuf::from("/project"),
            [
                SourceDocument::new(
                    Utf8PathBuf::from("/project/support.py"),
                    indoc! {r"
                        from collections.abc import Generator
                        from karva import fixture
                        @fixture
                        def client() -> Generator[Client, None, None]:
                            yield Client()
                    "}
                    .to_owned(),
                ),
                SourceDocument::new(
                    Utf8PathBuf::from("/project/test_example.py"),
                    source.to_owned(),
                ),
            ],
            SourceAnalysisSettings {
                try_import_fixtures: true,
                ..settings()
            },
        )
        .expect("sources should analyze");
        let analysis = index
            .analyze(Utf8Path::new("/project/test_example.py"))
            .expect("source analysis");
        let result = hover_fixture(&analysis, at(source, "client):") + TextSize::from(2))
            .expect("imported fixture hover");
        assert_eq!(result.value_type.as_deref(), Some("Client"));
    }

    #[test]
    fn hovers_builtin_and_suppresses_unknown_fixture() {
        let source = indoc! {r"
            def test_example(tmp_path): pass

            def test_unknown(missing): pass
        "};
        let result = hover_fixture(
            &analysis(source),
            at(source, "tmp_path):") + TextSize::from(2),
        )
        .expect("builtin hover");
        assert_eq!(result.name, "tmp_path");
        assert_eq!(result.provider, None);
        assert!(
            hover_fixture(
                &analysis(source),
                at(source, "missing):") + TextSize::from(4)
            )
            .is_none()
        );
    }

    #[test]
    fn hovers_use_fixtures_string() {
        let source = indoc! {r#"
            import pytest
            from karva import fixture
            @fixture
            def database(): pass
            @pytest.mark.usefixtures("database")
            def test_example(): pass
        "#};
        let result = hover_fixture(
            &analysis(source),
            at(source, "database\"") + TextSize::from(2),
        )
        .expect("usefixtures hover");
        assert_eq!(result.name, "database");
        assert_eq!(
            result.range,
            TextRange::new(
                at(source, "database\""),
                at(source, "database\"") + TextSize::from(8)
            )
        );
    }

    #[test]
    fn hovers_escaped_use_fixtures_string() {
        let source = indoc! {r#"
            import pytest
            from karva import fixture
            @fixture
            def database(): pass
            @pytest.mark.usefixtures("data\x62ase")
            def test_example(): pass
        "#};
        let result =
            hover_fixture(&analysis(source), at(source, "x62")).expect("escaped usefixtures hover");

        assert_eq!(result.name, "database");
        assert_eq!(
            result.range,
            TextRange::new(
                at(source, "data\\x62ase"),
                at(source, "data\\x62ase") + TextSize::from(11),
            )
        );
    }

    #[test]
    fn hovers_unicode_fixture_name_by_utf8_offset() {
        let source = indoc! {r"
            from karva import fixture
            @fixture
            def δεδομενα(): pass
            def test_example(δεδομενα): pass
        "};
        let offset =
            at(source, "δεδομενα):") + TextSize::try_from("δεδομενα".len()).expect("source fits");
        let result = hover_fixture(&analysis(source), offset).expect("unicode hover");
        assert_eq!(result.name, "δεδομενα");
    }

    #[test]
    fn shadowed_pytest_name_does_not_create_framework_hover() {
        let source = indoc! {r#"
            import other as pytest
            from karva import fixture
            @fixture
            def database(): pass
            @pytest.mark.usefixtures("database")
            def test_example(): pass
        "#};
        let offset = at(source, "\"database\"") + TextSize::from(3);

        assert!(hover_fixture(&analysis(source), offset).is_none());
    }

    #[rstest]
    fn reports_explicit_fixture_value_types(
        #[values(
        ("direct):", Some("Client")),
        ("yielded):", Some("Client")),
        ("generated):", Some("Client")),
        ("async_yielded):", Some("Client")),
        ("async_iterated):", Some("Client")),
        ("malformed_iterator):", None),
        ("malformed_generator):", None),
        ("unknown):", None),
        )]
        case: (&str, Option<&str>),
    ) {
        let (marker, expected) = case;
        let source = indoc! {r"
            from collections.abc import Iterator as Iter
            from collections.abc import AsyncIterator as AsyncIter
            from typing import AsyncGenerator, Generator

            from karva import fixture
            @fixture
            def direct() -> Client: pass

            @fixture
            def yielded() -> Iter[Client]:
                yield Client()

            @fixture
            def generated() -> Generator[Client, None, None]:
                yield Client()

            @fixture
            async def async_yielded() -> AsyncGenerator[Client, None]:
                yield Client()

            @fixture
            async def async_iterated() -> AsyncIter[Client]:
                yield Client()

            @fixture
            def malformed_iterator() -> Iter[Client, None]:
                yield Client()

            @fixture
            def malformed_generator() -> Generator[Client, None]:
                yield Client()

            @fixture
            def unknown(): pass

            def test_example(direct): pass
            def test_yielded(yielded): pass
            def test_generated(generated): pass
            def test_async(async_yielded): pass
            def test_async_iterated(async_iterated): pass
            def test_malformed_iterator(malformed_iterator): pass
            def test_malformed_generator(malformed_generator): pass
            def test_unknown(unknown): pass
        "};

        let analyzed = analysis(source);
        let hover = hover_fixture(&analyzed, at(source, marker) + TextSize::from(2))
            .expect("fixture hover");
        assert_eq!(hover.value_type.as_deref(), expected);
    }

    #[test]
    fn does_not_unwrap_rebound_generator_aliases() {
        let source = indoc! {r"
            from typing import Iterator
            from karva import fixture

            class Iterator: pass
            @fixture
            def yielded() -> Iterator[Client]:
                yield Client()

            def test_example(yielded): pass
        "};
        let analysis = analysis(source);
        let hover = hover_fixture(&analysis, at(source, "yielded):") + TextSize::from(2))
            .expect("yielded fixture hover");
        assert_eq!(hover.value_type, None);
    }
}
