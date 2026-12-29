# Static pytest corpus

Use these pinned releases to exercise compatibility diagnostics without running
third-party code. Never run test discovery, install dependencies or execute
tests inside the prepared directory. Runtime comparisons use separate environments.

From the repository root, choose a new directory and run:

```sh
uv run --no-project crates/karva_benchmark/corpus/prepare.py target/pytest-sources attrs packaging
```

Omit the project names to prepare the 382 scheduled releases. Each project gets numbered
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

## Extended static survey

To prepare all 1,000 releases locally, run:

```sh
uv run --no-project crates/karva_benchmark/corpus/prepare.py --extended target/pytest-extended
```

Append project names to download a subset. The scheduled workflow still reads
only `projects.csv`. The extra releases are for static checks only.

`extended.csv` records every candidate from rank 701 through 2,160 in the
same December ranking, in order, stopping at the 618th additional match.
The ranking's `last_update` was `2026-12-01 06:58:41` and its JSON SHA-256 was
`aa25502d9b517d22dd49b39b37cb41be5c15c5f2094080d27d834990b9d97452`.
Use the recorded names and versions to replay selection after the ranking or
PyPI's latest releases change.

For each project we used the current release from PyPI's JSON API on 28 December 2026.
We took the first non-yanked source `.tar.gz` of at most 4,000,000 bytes
(`no-sdist` if none qualified). We verified the size and SHA-256 before reading
regular test files with the loader above. We skipped files that CPython 3.15
could not parse. An absolute `import` or `from` targeting `pytest` or one of
its submodules anywhere in the syntax tree counted as a match (`included`).
The loader skips both `no-import` and `no-sdist` rows.

## Scheduled static survey

The `Pytest Compatibility Corpus` workflow prepares every pinned release and
runs `karva check --pytest` over the extracted Python files. It never installs,
imports or executes the third-party projects. Each run publishes a Markdown
summary and a JSON artifact with the finding codes and full diagnostics.

## Trusted runtime pilot

The runtime workflow runs weekly, on manual dispatch and on changes to the
pilot. It resolves the three Git projects in `runtime_projects.toml` through
`karva-benchmark list-compatibility-projects` and prepares them with the
benchmark runner.

`runtime_releases.csv` selects four additional releases whose suites matched
in the December survey. Each version and source digest must agree with
`projects.csv`. Before adding a release, review its tests and wheel, confirm
that the suite needs only flat test modules at the archive root or under
`tests/`, and check that it runs offline with the pinned pytest environment.
Record the wheel digest alongside the reviewed source pin.

The wrapper copies regular test modules into a fresh directory and installs
only hash-checked wheels for these releases. It never builds the archives.
Bubblewrap runs `compatibility.py` without network access, with a read-only
checkout and virtual environment. The artifact contains each comparison
payload and aggregate `runtime-corpus.json` and `runtime-corpus.md` reports.
A difference or failed comparison fails the job after upload.
