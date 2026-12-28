"""Regression tests for the local corpus runner and dashboard."""

import csv
import io
import json
import re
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
        {"module_skip_differences": {"suite": {"kind": "missing"}}},
        {"karva_module_errors": {"suite": "failed"}},
        {"pytest_collection_errors": ["tests.example"]},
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


@pytest.mark.skipif(not hasattr(replay.os, "getsid"), reason="Unix sessions only")
def test_stop_session(monkeypatch):
    """Stop a detached worker after its controller exits and spare other runs."""
    killed = []

    def gone(*_args):
        raise ProcessLookupError

    monkeypatch.setattr(replay.os, "killpg", gone)
    monkeypatch.setattr(replay.subprocess, "check_output", lambda _args: b"21 22 23")
    monkeypatch.setattr(replay.os, "getsid", {21: 20, 22: 10, 23: 20}.__getitem__)
    monkeypatch.setattr(replay.os, "kill", lambda pid, _sig: killed.append(pid))
    replay.stop_session(20)
    assert killed == [21, 23]


def test_missing_imports():
    """Report import names once and ignore unrelated output."""
    lines = [
        b"E   ModuleNotFoundError: No module named 'a.b'",
        b"ModuleNotFoundError: No module named 'a.b'",
        b"Failed to import filter module 'trio': ignore",
        b"module 'unrelated'",
    ]
    assert replay.missing_imports(lines) == ["a.b", "trio"]


def test_failed_collection():
    """Partial results cannot hide a collection failure."""
    payload = MATCH | {"pytest_collection_errors": ["tests.example"]}
    replay.classify(payload, ["a.b"])
    assert payload["verdict"] == "pytest blocked"
    assert payload["reason"] == "Missing imports: a.b"


def test_optional_import():
    """A handled missing import does not invalidate a completed run."""
    payload = MATCH.copy()
    replay.classify(payload, ["optional"])
    assert payload == MATCH


def test_module_differences():
    """Surface a one-sided module skip even with equal item counts."""
    result = MATCH | {
        "verdict": "different",
        "module_skip_differences": {"suite::<module>": {"kind": "extra"}},
    }
    assert "module differences 1" in report.render([result], {}, "Example")


def test_reviewed_requirements():
    """Keep direct requirements pinned and tied to known releases."""
    with report.MANIFEST.open(newline="") as stream:
        names = {row["project"] for row in csv.DictReader(stream)}
    files = list(report.MANIFEST.with_name("requirements").glob("*.txt"))
    assert files
    for path in files:
        assert path.stem in names
        pins = path.read_text().splitlines()
        assert pins
        for pin in pins:
            assert re.fullmatch(r"[a-zA-Z0-9._-]+==[a-zA-Z0-9._+-]+", pin)


def test_missing_pytest_plugin_dependency():
    """A plugin can fail to import a differently named dependency before collection."""
    log = (
        b"Traceback (most recent call last):\n"
        b'ImportError: Error importing plugin "pytest_jupyter.jupyter_server": '
        b"No module named 'pytest_jupyter'\n"
    )
    assert replay.runner_failure(log) == {
        "verdict": "pytest blocked",
        "missing_imports": ["pytest_jupyter"],
        "reason": "Missing imports: pytest_jupyter",
    }


def test_runner_failure_preserves_unrelated_traceback():
    """Do not attribute a later failure to earlier plugin output."""
    log = (
        b"ImportError: Error importing plugin \"example\": No module named 'example'\n"
        b"ModuleNotFoundError: No module named 'karva'\n"
    )
    assert replay.runner_failure(log) == {
        "verdict": "runner blocked",
        "reason": log.decode(),
    }


@pytest.mark.parametrize(
    ("lines", "phase"),
    [
        ([], "startup"),
        ([b"karva-replay: Karva\n"], "Karva"),
        ([b"karva-replay: Karva\n", b"karva-replay: pytest\n"], "pytest"),
        ([b"karva-replay: comparison\n", b"private suite output\n"], "comparison"),
        ([b"karva-replay: arbitrary text\n", b"\xff\n"], "startup"),
    ],
)
def test_timeout_reason(lines, phase):
    """Only recognized phase markers belong in the dashboard."""
    assert (
        replay.timeout_reason(lines, 1.5)
        == f"Exceeded 1.5s suite timeout during {phase}"
    )


def test_rank_case_differences():
    """Only the differing suite gets a rank, without changing totals."""
    result = MATCH | {
        "verdict": "different",
        "karva_exit": 1,
        "counts": {"mismatch": 1, "missing": 2},
    }
    page = report.render([MATCH, result | {"project": "other"}], {}, "Example")
    assert '<tr data-gap="3"><td>other</td>' in page
    assert "<tr><td>example</td>" in page
    assert "1 green match" in page


@pytest.mark.parametrize(
    "change",
    [
        {"pytest_exit": 1},
        {"pytest_outcomes": {"skipped": 1}},
        {"verdict": "inconclusive"},
        {"counts": {}},
        {"counts": {"ambiguous": 1, "missing": 1}},
        {"counts": {"unresolved_karva": 1}},
        {"karva_module_errors": {"suite": "error"}},
        {"module_skip_differences": {"suite": {"kind": "extra"}}},
        {"run_diagnostics": ["error"]},
        {"pytest_collection_errors": ["suite"]},
    ],
)
def test_exclude_uncertain_case_gaps(change):
    """Incomplete comparisons and unclear identities must not look close to parity."""
    result = MATCH | {"verdict": "different", "counts": {"extra": 1}}
    assert report.case_gap(result | change) is None
