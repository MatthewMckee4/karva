"""Regression tests for the local corpus runner and dashboard."""

import io
import json
import tarfile

import pytest
import replay
import report


def archive(name):
    """Create a source archive containing a link and a regular file."""
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as source:
        source.addfile(tarfile.TarInfo(name))
        link = tarfile.TarInfo("dist/link")
        link.type = tarfile.SYMTYPE
        link.linkname = "/"
        source.addfile(link)
    return stream.getvalue()


def test_unpack(tmp_path):
    """Ignore links when staging the source tree."""
    project = replay.unpack(archive("dist/test.py"), tmp_path / "source")
    assert [p.name for p in project.iterdir()] == ["test.py"]


def test_traversal(tmp_path):
    """Reject paths that escape the work directory."""
    with pytest.raises(tarfile.OutsideDestinationError):
        replay.unpack(archive("../outside"), tmp_path / "source")
    assert not (tmp_path / "outside").exists()


PROJECT = {"project": "example", "sha256": "abc"}
MATCH = {
    "project": "example",
    "revision": "abc",
    "selection": "full",
    "verdict": "matched",
    "pytest_cases": 1,
    "karva_cases": 1,
    "pytest_exit": 0,
    "karva_exit": 0,
    "pytest_outcomes": {"passed": 1},
}


@pytest.mark.parametrize(
    "change",
    [
        {"revision": "xyz"},
        {"project": "other"},
        {"selection": "sample"},
        {"pytest_exit": 1},
        {"karva_cases": 2},
        {"counts": {"missing": 1}},
        {"run_diagnostics": ["error"]},
    ],
)
def test_reject_invalid_match(tmp_path, change):
    """Reject stale receipts and inconsistent successful comparisons."""
    (tmp_path / "example.json").write_text(json.dumps(MATCH | change))
    with pytest.raises(ValueError, match=r"mismatch|full-suite|Inconsistent"):
        list(report.read_results(tmp_path, [PROJECT]))


def test_missing(tmp_path):
    """Keep a row for each unattempted release."""
    assert list(report.read_results(tmp_path, [PROJECT])) == [
        {"project": "example", "verdict": "unattempted"}
    ]


def test_outcomes():
    """Reserve green matches for suites that actually passed tests."""
    assert report.label(MATCH) == "green match"
    assert (
        report.label(MATCH | {"pytest_exit": 1, "karva_exit": 1})
        == "matched with failures"
    )
    assert (
        report.label(MATCH | {"pytest_outcomes": {"skipped": 1}})
        == "matched without passes"
    )


def test_render():
    """Escape external text and surface changes since the previous run."""
    result = MATCH | {"verdict": "pytest blocked", "reason": "<script>bad()</script>"}
    page = report.render([result], {"example": MATCH}, "<title>")
    assert "was green match" in page
    assert "&lt;script&gt;bad()" in page
    assert "&lt;title&gt;" in page
