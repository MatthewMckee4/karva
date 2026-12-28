"""Tests for the static corpus report runner."""

import json
import subprocess
import sys
from pathlib import Path
from unittest.mock import patch

import pytest
from run_corpus_check import ProjectResult, check_project, main, render_markdown


def test_check_project_preserves_findings(tmp_path: Path):
    """Retain finding codes and invoke the checker with the expected paths."""
    binary = tmp_path / "karva"
    project = tmp_path / "demo"
    binary.touch()
    project.mkdir()
    completed = type(
        "Completed",
        (),
        {
            "returncode": 1,
            "stdout": "a.py:4: warning[pytest-hook]: hook\n",
            "stderr": "",
        },
    )()
    with patch("run_corpus_check.subprocess.run", return_value=completed) as run:
        result = check_project(binary, project)
    run.assert_called_once_with(
        [str(binary), "check", "--pytest", str(project)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result["finding_count"] == 1
    assert result["finding_codes"] == {"pytest-hook": 1}
    assert result["status"] == "findings"


def test_check_project_marks_nonzero_without_diagnostics_as_failure(tmp_path: Path):
    """Do not mistake a checker crash for a clean release."""
    binary = tmp_path / "karva"
    project = tmp_path / "demo"
    binary.touch()
    project.mkdir()
    completed = type("Completed", (), {"returncode": 2, "stdout": "", "stderr": ""})()
    with patch("run_corpus_check.subprocess.run", return_value=completed):
        result = check_project(binary, project)
    assert result["status"] == "failure"
    assert result["failure_reason"] == ("checker exited 2 after 0 findings")


def test_check_project_marks_invocation_errors_as_failure(tmp_path: Path):
    """Record an unavailable checker instead of aborting before writing reports."""
    binary = tmp_path / "karva"
    project = tmp_path / "demo"
    binary.touch()
    project.mkdir()
    with patch(
        "run_corpus_check.subprocess.run", side_effect=OSError("permission denied")
    ):
        result = check_project(binary, project)
    assert result["status"] == "failure"
    assert result["exit_code"] is None
    assert result["failure_reason"] == "checker invocation failed: permission denied"


def test_render_markdown_keeps_zero_findings_visible():
    """Include both clean projects and finding totals in the summary."""
    report = render_markdown(
        [
            {
                "project": "clean",
                "status": "clean",
                "exit_code": 0,
                "finding_count": 0,
                "finding_codes": {},
                "failure_reason": "",
                "output": "",
            },
            {
                "project": "demo",
                "status": "findings",
                "exit_code": 0,
                "finding_count": 2,
                "finding_codes": {"pytest-hook": 2},
                "failure_reason": "",
                "output": "",
            },
        ]
    )
    assert "Checked **2** releases. **1** had no known findings." in report
    assert "**1** had findings and **0** failed to check." in report
    assert "| `pytest-hook` | 1 | 2 |" in report


def test_render_markdown_lists_checker_failures():
    """Make failed checks visible separately from ordinary compatibility findings."""
    report = render_markdown(
        [
            {
                "project": "broken",
                "status": "failure",
                "exit_code": 2,
                "finding_count": 0,
                "finding_codes": {},
                "failure_reason": "checker exited 2 after 0 findings",
                "output": "",
            }
        ]
    )
    assert "**0** had findings and **1** failed to check." in report
    assert "| `broken` | 2 | checker exited 2 after 0 findings |" in report


def test_main_writes_reports_before_failing_on_checker_failure(tmp_path: Path):
    """Keep the artifact available when a project checker fails."""
    binary = tmp_path / "karva"
    source_dir = tmp_path / "sources"
    output_json = tmp_path / "report.json"
    output_markdown = tmp_path / "report.md"
    binary.touch()
    (source_dir / "broken").mkdir(parents=True)
    failure: ProjectResult = {
        "project": "broken",
        "status": "failure",
        "exit_code": 2,
        "finding_count": 0,
        "finding_codes": {},
        "failure_reason": "checker exited 2 after 0 findings",
        "output": "",
    }
    with (
        patch.object(
            sys,
            "argv",
            [
                "run_corpus_check.py",
                str(source_dir),
                str(output_json),
                str(output_markdown),
                "--binary",
                str(binary),
            ],
        ),
        patch("run_corpus_check.check_project", return_value=failure),
        pytest.raises(SystemExit) as exit_info,
    ):
        main()
    assert exit_info.value.code == 1
    assert json.loads(output_json.read_text()) == [failure]
    assert "**1** failed to check." in output_markdown.read_text()


def test_partial_output_does_not_hide_a_checker_crash(tmp_path: Path):
    """An interrupted run can still have printed warnings."""
    process = subprocess.CompletedProcess([], -9, "warning[pytest-hook]: hook", "")
    with patch("run_corpus_check.subprocess.run", return_value=process):
        result = check_project(tmp_path / "karva", tmp_path)
    assert result["status"] == "failure"
    assert result["finding_count"] == 1
