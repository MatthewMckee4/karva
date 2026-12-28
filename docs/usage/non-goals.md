# Project Non-Goals

Karva does not plan to support the features below.
Other pytest features may also be unsupported; absence from this list does
not mean support is planned.

## Class-Based Tests

Karva runs [pytest-style test methods](writing-tests/tests.md#test-classes).
It does not implement `unittest.TestCase` or class-lifetime xUnit hooks such as
`setup_class` and `teardown_class`. Per-test `setup_method` and
`teardown_method` are supported. Use fixtures for shared setup and cleanup.

## Pytest Plugin Compatibility

Karva does not support pytest plugins or hooks. Common plugin features may
be built into Karva directly. The [request fixture](fixtures/fixtures.md#the-request-fixture)
supports fixture identity, scope, active fixture names, parametrization
through `request.param`, runtime lookup through
`request.getfixturevalue(name)`, and cleanup callbacks through
`request.addfinalizer`, and read-only node identity and closest-marker lookup
through `request.node`.
Pytest's marker mutation APIs, `config`, and `session` remain unsupported. Use
explicit fixture dependencies, generator fixtures, and parametrization for
those cases.
