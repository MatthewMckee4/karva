"""Exercise case matching against a real pytest collection."""

from pathlib import Path
from tempfile import TemporaryDirectory

import pytest
from compatibility import PytestCases, compare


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
    tests.append(tests[0])
    duplicate = compare(cases, tests)["test_example.py::test_id[two]"]
    assert duplicate["kind"] == "ambiguous"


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
        "test_phases.py::test_setup": "error",
        "test_phases.py::test_body": "failed",
    }


if __name__ == "__main__":
    test_collection()
    test_phase_outcomes()
