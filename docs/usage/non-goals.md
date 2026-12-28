# Project Non-Goals

Karva does not plan to support the features below.
Other pytest features may also be unsupported; absence from this list does
not mean support is planned.

## Pytest Plugin Compatibility

Karva does not load pytest plugins or run pytest plugin hooks. Common plugin
features may be built into Karva directly.

The [request fixture](fixtures/fixtures.md#the-request-fixture) supports fixture
identity, scope, active fixture names and parametrization. You can look up
fixtures with `request.getfixturevalue(name)`, register cleanup callbacks with
`request.addfinalizer(callback)` and inspect test identity and markers through
`request.node`. Only `getoption` is available on `request.config`. Marker mutation and
`request.session` remain unsupported.
