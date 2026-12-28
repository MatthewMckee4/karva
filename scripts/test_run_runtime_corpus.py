"""Tests for the trusted runtime corpus wrapper without executing third-party code."""

import json
from pathlib import Path
from unittest.mock import patch

import pytest
from run_runtime_corpus import (
    COMPATIBILITY_SCRIPT,
    CORPUS,
    RuntimeProject,
    load_projects,
    load_releases,
    main,
    prepare_release,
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


def test_runtime_releases_require_reviewed_source(tmp_path: Path):
    """A static refresh cannot silently authorize a new release."""
    manifest = (CORPUS / "runtime_releases.csv").read_text()
    (tmp_path / "runtime_releases.csv").write_text(manifest)
    sources = (CORPUS / "projects.csv").read_text()
    first = load_releases(CORPUS)[0]
    (tmp_path / "projects.csv").write_text(sources.replace(first["revision"], "0" * 64))
    with pytest.raises(ValueError, match="changed runtime release"):
        load_releases(tmp_path)


def test_release_install_uses_only_pinned_wheels(tmp_path: Path):
    """Keep package sources and build hooks out of the comparison directory."""
    pin = load_releases(CORPUS)[0]["release"]
    checkout = tmp_path / "suite"
    wheel = tmp_path / "karva.whl"
    wheel.touch()
    files = [("pkg/tests/test_one.py", b"pass"), ("pkg/pkg/test_cases.py", b"raise")]
    with (
        patch("run_runtime_corpus.download", return_value=b"") as download,
        patch("run_runtime_corpus.test_sources", return_value=files),
        patch(
            "run_runtime_corpus.python_path", return_value=checkout / ".venv/bin/python"
        ),
        patch("run_runtime_corpus.subprocess.run") as run,
    ):
        prepare_release(pin, checkout, wheel)
    download.assert_called_once_with(pin)
    assert (checkout / "pyproject.toml").read_text() == "[tool.pytest.ini_options]\n"
    assert list((checkout / "tests").iterdir()) == [checkout / "tests/test_one.py"]
    install = run.call_args
    command = install.args[0]
    assert command[command.index("--only-binary") + 1] == ":all:"
    assert "--require-hashes" in command
    assert (
        f"{pin['project']}=={pin['version']} --hash=sha256:{pin['wheel_sha256']}"
        in install.kwargs["input"]
    )
    assert wheel.as_uri() in install.kwargs["input"]


def test_release_preparation_failure_is_reported(tmp_path: Path):
    """Never run a stale checkout after a failed archive verification."""
    release = load_releases(CORPUS)[0]
    output = tmp_path / "report"
    with (
        patch(
            "sys.argv",
            [
                "runner",
                str(tmp_path),
                str(output),
                "--inventory",
                "inventory.json",
                "--release-wheel",
                "karva.whl",
                "--sandbox",
                "/bin/sh",
                "--project",
                release["name"],
            ],
        ),
        patch("run_runtime_corpus.load_projects", return_value=[]),
        patch(
            "run_runtime_corpus.download", side_effect=ValueError("Unexpected SHA-256")
        ),
        patch("run_runtime_corpus.run_project") as run,
        pytest.raises(SystemExit, match="1"),
    ):
        main()
    run.assert_not_called()
    (suite,) = json.loads((output / "runtime-corpus.json").read_text())["suites"]
    assert suite["status"] == "failed"
    assert suite["report"]["error"] == "Unexpected SHA-256"
    assert json.loads((output / f"{release['name']}.json").read_text()) == suite
    assert release["name"] in (output / "runtime-corpus.md").read_text()
