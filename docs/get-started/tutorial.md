# Run your first test

From a project with a `pyproject.toml`, add Karva as a development dependency.
If you're starting in an empty directory, run `uv init` first.

```bash
uv add --dev karva
```

Create a `tests` directory and save this file inside it.

```python title="tests/test_add.py"
def test_addition():
    assert 1 + 2 == 3
```

Run the suite from the project root.

```bash
uv run karva test
```

Karva finds `test_addition` and reports one passing test in a new project.

## Try a failure

Change the expected value from `3` to `4` and run just this file.

```bash
uv run karva test tests/test_add.py
```

Karva reports the failed assertion. Change the value back to `3` and rerun the test.

## Where to next

- [Writing Tests](../usage/writing-tests/tests.md) — learn collection rules and async support.
- [Filtering Tests](../usage/running-tests/filtering.md) — pick which tests run with the `-E` filter DSL.
- [Fixtures](../usage/fixtures/fixtures.md) — share setup and teardown between tests.
- [Snapshots](../usage/writing-tests/snapshots.md) — pin large outputs to a file.
- [Coverage](../usage/writing-tests/coverage.md) — measure line coverage with `--cov`.
- [Watch Mode](../usage/running-tests/watch.md) — re-run tests on save.
