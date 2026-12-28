use std::collections::HashSet;

use karva_metadata::filter::FiltersetSet;
use karva_python_semantic::TestDurations;
use rstest::rstest;

use super::super::{StaticFilter, prune_excluded_modules, select_tests};
use super::helpers::{collected_package_with_files, settings};
use crate::orchestration::LastFailedSelection;

/// Whether `filter` drops `test_a.py`, which defines the single test `test_a`.
fn drops_module<const N: usize>(files: [(&str, &str); N], filter: &str) -> bool {
    let (_directory, _paths, package) = collected_package_with_files(files);
    let filter = FiltersetSet::new(&[filter.to_owned()]).expect("parse filter");
    let mut tests = select_tests(
        &package,
        &TestDurations::default(),
        &HashSet::new(),
        LastFailedSelection::All,
        None,
        &mut StaticFilter::new(&filter, &package.path, settings()),
    );
    !prune_excluded_modules(&mut tests).is_empty()
}

const TEST: &str = "def test_a(): pass\n";
const OTHER_EXACT_NAME: &str = "test(=tests.test_b::test_b)";
const SUBSTRING: &str = "test(~value)";

/// Fixtures that source shows to be unparameterized leave names exact.
#[rstest]
#[case::no_configuration("")]
#[case::fixture("import pytest\n@pytest.fixture(scope='module', autouse=True)\ndef a(): pass\n")]
#[case::standard_library("import os\nfrom pathlib import Path\nROOT = Path(os.getcwd())\n")]
#[case::option_hook("def pytest_addoption(parser): parser.addoption('--slow')\n")]
#[case::class("class Helper(Base):\n    value = 1\n")]
fn visible_configuration_keeps_names_exact(#[case] conftest: &str) {
    let files = [("tests/conftest.py", conftest), ("tests/test_a.py", TEST)];
    assert!(drops_module(files, SUBSTRING));
}

/// An unseen fixture could add a parameter suffix, but not another base name.
#[rstest]
#[case::imported_name("from plugin import resource\n")]
#[case::relative_import("from .plugin import resource\n")]
#[case::unseen_call("import plugin\nresource = plugin.make()\n")]
#[case::unseen_alias("import plugin\nresource = plugin.resource\n")]
#[case::unknown_decorator("import plugin\n@plugin.fixture\ndef resource(): pass\n")]
#[case::called_fixture("import pytest\nresource = pytest.fixture(params=[1, 2])(print)\n")]
#[case::local_helper("def make(): return 1\nresource = make()\n")]
fn unseen_fixtures_leave_parameters_open(
    #[case] source: &str,
    #[values("conftest.py", "tests/conftest.py", "tests/test_a.py")] path: &str,
) {
    let test = format!("{source}{TEST}");
    let files = if path == "tests/test_a.py" {
        [("tests/conftest.py", ""), (path, test.as_str())]
    } else {
        [(path, source), ("tests/test_a.py", TEST)]
    };
    assert!(drops_module(files, OTHER_EXACT_NAME));
    assert!(!drops_module(files, SUBSTRING));
    assert!(!drops_module(files, "test(=tests.test_a::test_a)"));
}

/// Configuration that could add tests, or parametrize them visibly, keeps the file.
#[rstest]
#[case::fixture_params("import pytest\n@pytest.fixture(params=[1, 2])\ndef a(request): pass\n")]
#[case::fixture_options("import pytest\n@pytest.fixture(**options)\ndef a(request): pass\n")]
#[case::generate_hook("def pytest_generate_tests(metafunc): pass\n")]
#[case::imported_hook("from plugin import pytest_generate_tests\n")]
#[case::plugins("pytest_plugins = ['plugin']\n")]
#[case::star_import("from plugin import *\n")]
#[case::replaced_mark("import pytest\npytest.mark.slow = pytest.mark.parametrize('x', [1])\n")]
#[case::module_table("import sys\nsys.modules['tests.test_a'] = None\n")]
#[case::syntax_error("def broken(:\n")]
fn configuration_that_may_add_tests_keeps_the_file(
    #[case] conftest: &str,
    #[values("conftest.py", "tests/conftest.py")] path: &str,
) {
    let files = [(path, conftest), ("tests/test_a.py", TEST)];
    assert!(!drops_module(files, OTHER_EXACT_NAME));
}

#[test]
fn project_file_hiding_a_standard_module_leaves_parameters_open() {
    let files = [
        ("statistics.py", ""),
        (
            "tests/test_a.py",
            "from statistics import mean\ndef test_a(): pass\n",
        ),
    ];
    assert!(drops_module(files, OTHER_EXACT_NAME));
    assert!(!drops_module(files, SUBSTRING));
}
