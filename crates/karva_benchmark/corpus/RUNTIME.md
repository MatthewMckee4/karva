# Local full-suite replay

Use a disposable macOS machine with uv, sandbox-exec and a compatible Karva
wheel. Review the releases and dependency sources first. This executes third-party
code. The sandbox restricts test writes and network access, but dependency
installation and archive extraction happen outside it.

From this directory, choose a fresh output directory and a timeout in seconds
based on a pilot run on your machine.

```sh
uv run --no-project replay.py "$WHEEL" results --timeout "$SECONDS_PER_SUITE" iniconfig
uv run --no-project report.py results
```

Open `results/index.html`. Use `all` in place of the project name to attempt
every pinned release. Use `--jobs` to run several releases concurrently.
To add reviewed test dependencies, pass `--requirements DIR` with a
`DIR/<project>.txt` file per release. Use trusted wheel requirements only.
Pass `--previous OLD_DIR` to the report command to compare two runs.

The runner verifies each source distribution, installs wheels in a fresh
environment and runs Karva then pytest in the same disposable source tree.
The timeout covers both test commands together. Both runners select their
own tests. The comparison clears pytest addopts and runs a single Karva
worker. Projects needing native builds, services or additional plugins may
be blocked. Inspect the individual JSON reports before attributing differences
to Karva. Keep logs local because test output can contain sensitive data.
