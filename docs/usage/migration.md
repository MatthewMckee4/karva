# Migrate from pytest

Karva's migration command makes a small set of mechanical changes after you
have reviewed the compatibility report. It never imports the project or
rewrites a directory in this first version.

## Preview changes

Pass one or more Python files. The default mode prints a unified diff and leaves
the files unchanged:

```sh
uv run karva migrate tests/test_checkout.py
```

Use `--diff` to make that intent explicit:

```sh
uv run karva migrate --diff tests/test_checkout.py
```

The first safe migration converts a direct
`@pytest.mark.parametrize(...)` decorator to
`@karva.tags.parametrize(...)`. It adds `import karva` when needed and keeps
the pytest import because the file may use other pytest APIs.

For safety, the transform only handles a statically imported pytest binding
with two positional arguments. The argument names must be strings and the
values must be a literal list or tuple of scalar values. It does not rewrite
`pytest.param`, indirect parameters, keyword arguments, generated values, or
shadowed bindings.

## Apply reviewed changes

After reviewing the diff, apply it to the selected files with:

```sh
uv run karva migrate --fix tests/test_checkout.py
```

Writes use a temporary file and replacement, so a successful command replaces
each file completely. Run the command on a clean branch and review the result
before committing.

Multiline decorators, indirect parametrization, directories, symlinks,
non-Python files, and transformations that Karva cannot prove safe are left
untouched or rejected with a diagnostic. Skipped decorators include a reason on
stderr. Migration is optional. You can continue running the same suite with
pytest while adopting Karva incrementally.
