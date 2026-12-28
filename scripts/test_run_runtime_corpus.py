"""Tests for the trusted runtime corpus wrapper without executing third-party code."""

import json
from pathlib import Path
from unittest.mock import patch

import pytest
from run_runtime_corpus import (
    COMPATIBILITY_SCRIPT,
    RuntimeProject,
    load_projects,
    render_markdown,
    run_project,
)


def project() -> RuntimeProject:
    """Return a small manifest entry for wrapper tests."""
    return {
        "name": "demo",
        "repository": "https://example.invalid/demo",
        "revision": "a" * 40,
        "paths": ["tests"],
        "fixtures": "default",
    }


def test_load_projects_rejects_empty_manifest(tmp_path: Path):
    """Do not permit a scheduled run with no explicit trusted suites."""
    manifest = tmp_path / "empty.toml"
    manifest.write_text("# no projects\n")
    inventory = tmp_path / "inventory.json"
    inventory.write_text("[]\n")
    with pytest.raises(ValueError, match="contains no projects"):
        load_projects(manifest, inventory)


def test_load_projects_uses_authoritative_inventory(tmp_path: Path):
    """Resolve selection names without duplicating benchmark revision pins."""
    manifest = tmp_path / "selected.toml"
    manifest.write_text('[[project]]\nname = "demo"\n')
    inventory = tmp_path / "inventory.json"
    inventory.write_text(
        json.dumps(
            [
                {
                    "name": "demo",
                    "repository": "https://example.invalid/demo",
                    "revision": "a" * 40,
                    "paths": ["tests"],
                    "fixtures": "default",
                }
            ]
        )
    )
    assert load_projects(inventory_path=inventory, path=manifest) == [project()]


def test_run_project_requires_pinned_revision(tmp_path: Path):
    """Prevent a moving checkout from entering the runtime comparison."""
    checkout = tmp_path / "demo"
    (checkout / ".venv/bin").mkdir(parents=True)
    (checkout / ".venv/bin/python").touch()
    sandbox = tmp_path / "sandbox"
    sandbox.touch(mode=0o755)
    wrong_revision = type(
        "Result", (), {"returncode": 0, "stdout": "wrong\n", "stderr": ""}
    )()
    with (
        patch("run_runtime_corpus.subprocess.run", return_value=wrong_revision),
        pytest.raises(ValueError, match="not at pinned revision"),
    ):
        run_project(project(), checkout, sandbox, tmp_path / "output")


def test_run_project_preserves_existing_comparison_payload(tmp_path: Path):
    """Keep compatibility.py's stable case and diagnostic fields unchanged."""
    checkout = tmp_path / "demo"
    (checkout / ".venv/bin").mkdir(parents=True)
    (checkout / ".venv/bin/python").touch()
    sandbox = tmp_path / "sandbox"
    sandbox.touch(mode=0o755)
    output = tmp_path / "output"
    output.mkdir()
    payload = {
        "project": "demo",
        "revision": "a" * 40,
        "verdict": "matched",
        "pytest_cases": 2,
        "karva_cases": 2,
    }
    report_path = output / "demo.json"

    captured = {}

    def run(command, **kwargs):
        captured.update(kwargs)
        if command[:3] == ["git", "-C", str(checkout)]:
            return type(
                "Result",
                (),
                {"returncode": 0, "stdout": "a" * 40 + "\n", "stderr": ""},
            )()
        Path(command[command.index(str(report_path))]).write_text(json.dumps(payload))
        return type("Result", (), {"returncode": 0, "stdout": "", "stderr": ""})()

    with patch("run_runtime_corpus.subprocess.run", side_effect=run):
        report = run_project(project(), checkout, sandbox, output)
    assert report["status"] == "matched"
    assert report["report"] == payload
    assert report["sandbox"] == str(sandbox)
    assert captured["env"]["PATH"].startswith(str(checkout / ".venv/bin"))
    assert COMPATIBILITY_SCRIPT.is_file()


def test_render_markdown_reports_suite_counts():
    """Show one stable row for each suite in the human-readable artifact."""
    report = render_markdown(
        [
            {
                "project": "demo",
                "revision": "a" * 40,
                "sandbox": "/sandbox",
                "status": "matched",
                "exit_code": 0,
                "report": {"pytest_cases": 2, "karva_cases": 2, "verdict": "matched"},
                "stdout": "",
                "stderr": "",
            }
        ]
    )
    assert "| `demo` | `aaaaaaaaaaaa` | matched | 2 | 2 | matched |" in report
