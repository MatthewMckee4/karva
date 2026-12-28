# Project Non-Goals

Karva does not plan to support the features below.
Other pytest features may also be unsupported; absence from this list does
not mean support is planned.

## Class-Based Tests

Karva runs [pytest-style test methods](writing-tests/tests.md#test-classes).
It does not implement `unittest.TestCase` or xUnit setup and teardown hooks.
Use fixtures for setup and cleanup.

## Pytest Plugin Compatibility

Karva does not support pytest plugins or hooks. Common plugin features may
be built into Karva directly. The [request fixture](fixtures/fixtures.md#the-request-fixture)
supports fixture identity, scope, active fixture names, and parametrization
through `request.param`. It also supports read-only node identity and closest
marker lookup through `request.node`. Pytest's dynamic request APIs such as
`getfixturevalue`, `addfinalizer`, `applymarker`, `config`, and `session` are
intentionally not supported; use explicit fixture dependencies, generator
fixtures, and parametrization instead.
