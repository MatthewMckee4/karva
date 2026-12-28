# Project Non-Goals

Karva does not plan to support the features below.
Other pytest features may also be unsupported; absence from this list does
not mean support is planned.

## Class-Based Tests

Karva does not implement `unittest.TestCase`. It runs
[pytest-style test classes](writing-tests/tests.md#test-classes) with
`setup_class`, `teardown_class`, `setup_method` and `teardown_method`.

## Pytest Plugin Compatibility

Karva does not load pytest plugins or run pytest plugin hooks. Common plugin
features may be built into Karva directly.

The [request fixture](fixtures/fixtures.md#the-request-fixture) supports fixture
identity, scope, active fixture names and parametrization. You can look up
fixtures with `request.getfixturevalue(name)`, register cleanup callbacks with
`request.addfinalizer(callback)` and inspect test identity and markers through
`request.node`. Pytest's marker mutation APIs, `request.config` and
`request.session` remain unsupported.
