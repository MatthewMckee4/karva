"""Exercise case matching against a real pytest collection."""

from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace

import pytest
from compatibility import (
    PytestCases,
    compare,
    compare_module_skips,
    is_complete,
    module_skips,
)


def test_collection():
    """Model silent class omission and passing a raw indirect argument."""
    with TemporaryDirectory() as tmp:
        path = Path(tmp) / "test_example.py"
        path.write_text("""
import pytest

class TestGroup:
    def test_method(self):
        pass

@pytest.fixture
def client(request):
    return "built"

@pytest.mark.parametrize("client", ["raw"], indirect=True)
def test_client(client):
    assert client == "built"

@pytest.mark.parametrize("x", [1, 2], ids=["one", "two"])
def test_id(x):
    pass
""")
        cases = PytestCases()
        status = pytest.main([f"--rootdir={tmp}", str(path)], plugins=[cases])
    assert status == 0
    tests = [
        {"full_name": "test_example::test_id(two)", "status": "passed"},
        {
            "full_name": "test_example::test_client(client='raw')",
            "status": "failed",
        },
        {"full_name": "test_example::test_id(one)", "status": "passed"},
        {"full_name": "test_example::test_extra", "status": "passed"},
    ]
    differences = compare(cases, tests)
    assert {key: value["kind"] for key, value in differences.items()} == {
        "test_example.py::TestGroup::test_method": "missing",
        "test_example.py::test_client[raw]": "mismatch",
        "test_example::test_extra": "extra",
    }
    tests.append(
        {
            "full_name": "test_example::TestGroup::test_method(client=<object>)",
            "status": "passed",
        }
    )
    assert "test_example.py::TestGroup::test_method" not in compare(cases, tests)
    tests.append(tests[0])
    duplicate = compare(cases, tests)["test_example.py::test_id[two]"]
    assert duplicate["kind"] == "ambiguous"


def test_module_skips_are_matched_outside_the_item_denominator():
    """Match synthetic Karva module results to pytest collection skips."""
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        skipped = root / "test_skipped.py"
        skipped.write_text(
            "import pytest\n"
            "pytest.skip('not for this environment', allow_module_level=True)\n"
        )
        passing = root / "test_passing.py"
        passing.write_text("def test_ok():\n    pass\n")
        cases = PytestCases()
        status = pytest.main(
            ["-p", "no:terminal", f"--rootdir={root}", str(skipped), str(passing)],
            plugins=[cases],
        )

    assert status == 0
    assert cases.module_skips == {"test_skipped"}
    karva_tests = [
        {"full_name": "test_skipped::<module>", "status": "skipped"},
        {"full_name": "test_passing::test_ok", "status": "passed"},
    ]
    assert module_skips(karva_tests) == {"test_skipped"}
    assert compare_module_skips(cases, karva_tests) == {}
    assert compare(cases, karva_tests) == {}


def test_module_skip_mismatches_remain_separate_from_item_differences():
    """Keep one-sided module skips visible without counting them as test items."""
    with TemporaryDirectory() as tmp:
        path = Path(tmp) / "test_skipped.py"
        path.write_text(
            "import pytest\n"
            "pytest.skip('not for this environment', allow_module_level=True)\n"
        )
        cases = PytestCases()
        status = pytest.main(
            ["-p", "no:terminal", f"--rootdir={tmp}", str(path)], plugins=[cases]
        )
    assert status == 5
    assert compare_module_skips(cases, []) == {
        "test_skipped::<module>": {"kind": "missing", "pytest": "skipped"}
    }
    assert compare_module_skips(
        PytestCases(), [{"full_name": "test_extra::<module>", "status": "skipped"}]
    ) == {"test_extra::<module>": {"kind": "extra", "karva": "skipped"}}


def test_non_skip_module_results_are_reported_as_errors():
    """Do not silently discard synthetic Karva module errors."""
    cases = PytestCases()
    tests = [{"full_name": "test_broken::<module>", "status": "error"}]
    assert compare_module_skips(cases, tests) == {
        "test_broken::<module>": {"kind": "module-error", "karva": "error"}
    }


def test_module_skip_and_karva_error_are_a_mismatch():
    """A pytest skip cannot be satisfied by a Karva module error."""
    cases = PytestCases()
    cases.module_skips.add("test_broken")
    assert compare_module_skips(
        cases, [{"full_name": "test_broken::<module>", "status": "error"}]
    ) == {
        "test_broken::<module>": {
            "kind": "mismatch",
            "pytest": "skipped",
            "karva": "error",
        }
    }


def test_collection_errors_are_not_module_skips():
    """Keep import failures distinct from module skips."""
    with TemporaryDirectory() as tmp:
        path = Path(tmp) / "test_broken.py"
        path.write_text("raise RuntimeError('broken import')\n")
        cases = PytestCases()
        status = pytest.main(
            ["-p", "no:terminal", f"--rootdir={tmp}", str(path)], plugins=[cases]
        )
    assert status == 2
    assert cases.module_skips == set()
    assert cases.collection_errors == {"test_broken"}


def test_non_module_collection_errors_are_recorded():
    """A failed package/session collector must prevent a compatibility match."""
    cases = PytestCases()
    cases.pytest_collectreport(
        SimpleNamespace(nodeid="tests", skipped=False, failed=True)
    )
    cases.pytest_collectreport(SimpleNamespace(nodeid="", skipped=False, failed=True))
    assert cases.collection_errors == {"tests", "<session>"}
    cases.names["test_ok.py::test_ok"] = [["test_ok::test_ok"]]
    cases.results["test_ok.py::test_ok"] = "passed"
    assert not is_complete(cases, 0, 0, {"tests": []})


def test_item_skips_are_not_module_skips():
    """A skipped test body remains an item outcome, not a collection skip."""
    with TemporaryDirectory() as tmp:
        path = Path(tmp) / "test_item.py"
        path.write_text("import pytest\n\ndef test_skip():\n    pytest.skip('later')\n")
        cases = PytestCases()
        status = pytest.main(
            ["-p", "no:terminal", f"--rootdir={tmp}", str(path)], plugins=[cases]
        )
    assert status == 0
    assert cases.module_skips == set()
    assert cases.results == {"test_item.py::test_skip": "skipped"}


def test_phase_outcomes():
    """Keep setup errors and failed calls visible when finalizers skip."""
    with TemporaryDirectory() as tmp:
        path = Path(tmp) / "test_phases.py"
        path.write_text("""
import pytest

@pytest.fixture(autouse=True)
def cleanup():
    yield
    pytest.skip("teardown")

@pytest.fixture
def broken():
    raise ValueError("setup")

@pytest.mark.xfail
def test_expected():
    assert False

def test_setup(broken):
    pass

def test_body():
    assert False
""")
        cases = PytestCases()
        status = pytest.main(
            ["-p", "no:terminal", f"--rootdir={tmp}", str(path)], plugins=[cases]
        )
    assert status == 1
    assert cases.results == {
        "test_phases.py::test_expected": "xfailed",
        "test_phases.py::test_setup": "error",
        "test_phases.py::test_body": "failed",
    }

    assert "test_phases.py::test_expected" not in compare(
        cases,
        [
            {"full_name": "test_phases::test_expected", "status": "expected_failure"},
        ],
    )


def test_source_positions():
    """Match duplicate displays across reordered fixture products."""
    with TemporaryDirectory() as tmp:
        path = Path(tmp) / "test_positions.py"
        path.write_text("""
import pytest

@pytest.fixture(params=[object(), object()], ids=["first", "second"])
def client(request):
    return request.param

class TestGroup:
    @pytest.mark.parametrize("x,y", [(1, 2), (1, 2)], ids=["a", "b"])
    def test_same(self, client, x, y):
        pass
""")
        cases = PytestCases()
        status = pytest.main([f"--rootdir={tmp}", str(path)], plugins=[cases])
    assert status == 0
    tests = [
        {
            "full_name": "test_positions::TestGroup::test_same(truncated...)",
            "parameter_indices": {"x": row, "y": row, "client": client},
            "status": "passed",
        }
        for row in (1, 0)
        for client in (1, 0)
    ]
    assert compare(cases, tests) == {}
    tests[0]["status"] = "failed"
    assert compare(cases, tests) == {
        "test_positions.py::TestGroup::test_same[second-b]": {
            "kind": "mismatch",
            "pytest": "passed",
            "karva": "failed",
        }
    }
    tests[0]["parameter_indices"] = tests[1]["parameter_indices"]
    differences = compare(cases, tests)
    assert (
        differences["test_positions.py::TestGroup::test_same[second-b]"]["kind"]
        == "missing"
    )
    assert (
        differences["test_positions.py::TestGroup::test_same[first-b]"]["kind"]
        == "ambiguous"
    )


if __name__ == "__main__":
    test_source_positions()
    test_collection()
    test_phase_outcomes()
