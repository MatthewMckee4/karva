# Static pytest corpus

Use these pinned releases to exercise compatibility diagnostics without running
third-party code. Never run test discovery, install dependencies or execute
tests inside the prepared directory. Use the trusted Git benchmarks for
runtime comparisons.

From the repository root, choose a new directory and run:

```sh
uv run --no-project crates/karva_benchmark/corpus/prepare.py target/pytest-sources attrs packaging
```

Omit the project names to prepare all releases. Each project gets numbered
files and a `paths.json` mapping back to the archive. The loader checks the
archive SHA-256 and reads regular files matching `test*.py`, `*_test.py` and
`conftest.py`. It discards directories and links, so this sample cannot
establish import resolution, fixture scope or runtime parity.

## Selection

We sampled the first 700 entries of the [December 2026 PyPI download ranking](https://hugovk.github.io/top-pypi-packages/top-pypi-packages-30-days.json)
on 27 December 2026. For a quick initial survey we sampled non-yanked source
tarballs up to 4 MB, keeping releases with a direct pytest import in a parsed
test file. The size filter biases the sample toward smaller libraries. It
does not apply to the loader. The manifest pins the 382 qualifying releases
and their archive digests so results remain comparable when rankings change.

To update a pin, check the source release URL and SHA-256 against PyPI, verify
that it still includes pytest tests, and record corpus changes in #1715.

## Scheduled static survey

The `Pytest Compatibility Corpus` workflow prepares every pinned release and
runs `karva check --pytest` over the extracted Python files. It never installs,
imports or executes the third-party projects. Each run publishes a Markdown
summary and a JSON artifact with the finding codes and full diagnostics.

## Trusted runtime pilot

Runtime comparisons use only the three repositories in
`runtime_projects.toml`. Their names are resolved through
`karva-benchmark list-compatibility-projects`, so the existing benchmark
configuration remains the single source of truth for revisions and test paths;
the pilot does not duplicate those pins. Each checkout must already have its
dependencies and Karva wheel installed. The
`scripts/run_runtime_corpus.py` wrapper refuses to run without an executable
network sandbox supplied by the caller, verifies every checkout revision, and
executes the existing `compatibility.py` comparison inside that sandbox. It
writes one JSON payload per suite plus `runtime-corpus.json` and
`runtime-corpus.md`; the compatibility payload is retained unchanged so case
identities and diagnostics remain comparable with the benchmark workflow. The
GitHub Actions pilot is manual-only until a separate, vetted beyond-14 runtime
set is available; the scheduled static survey remains the broad 382-release
coverage path.
