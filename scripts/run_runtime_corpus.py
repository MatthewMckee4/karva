"""Run a curated pytest corpus through an explicit network sandbox.

Preparation and dependency installation happen outside this runner. The
runner only reads pinned checkout metadata, then executes the existing
compatibility comparison script inside the caller-provided sandbox. It refuses
to run without that explicit boundary so a scheduled job cannot accidentally
execute third-party tests on the host network.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import tempfile
import tomllib
from pathlib import Path
from typing import TypedDict


class RuntimeProject(TypedDict):
    """Pinned source and test selection for one trusted runtime suite."""

    name: str
    repository: str
    revision: str
    paths: list[str]
    fixtures: str


class SuiteReport(TypedDict):
    """One compatibility payload plus its isolated process envelope."""

    project: str
    revision: str
    sandbox: str
    status: str
    exit_code: int
    report: dict[str, object]
    stdout: str
    stderr: str


COMPATIBILITY_SCRIPT = (
    Path(__file__).parents[1] / "crates/karva_benchmark/scripts/compatibility.py"
)


def load_projects(path: Path, inventory_path: Path) -> list[RuntimeProject]:
    """Resolve trusted project names against the benchmark CLI inventory."""
    with path.open("rb") as stream:
        raw = tomllib.load(stream)
    selected = [entry["name"] for entry in raw.get("project", [])]
    if not selected:
        raise ValueError(f"manifest contains no projects: {path}")
    inventory = json.loads(inventory_path.read_text())
    by_name = {entry["name"]: entry for entry in inventory}
    unknown = set(selected) - by_name.keys()
    if unknown:
        raise ValueError(
            f"projects missing from benchmark inventory: {sorted(unknown)}"
        )
    projects: list[RuntimeProject] = []
    for name in selected:
        entry = by_name[name]
        project = RuntimeProject(
            name=entry["name"],
            repository=entry["repository"],
            revision=entry["revision"],
            paths=list(entry["paths"]),
            fixtures=entry["fixtures"],
        )
        if project["fixtures"] not in {"default", "import"}:
            raise ValueError(f"invalid fixture mode for {project['name']}")
        if not project["paths"]:
            raise ValueError(f"empty test selection for {project['name']}")
        projects.append(project)
    return projects


def project_root(root: Path, project: RuntimeProject) -> Path:
    """Resolve one manifest project beneath the caller-owned checkout root."""
    resolved_root = root.resolve()
    checkout = (resolved_root / project["name"]).resolve()
    if not checkout.is_relative_to(resolved_root):
        raise ValueError(f"project escapes checkout root: {project['name']}")
    if not checkout.is_dir():
        raise FileNotFoundError(f"prepared checkout is missing: {checkout}")
    return checkout


def verify_revision(checkout: Path, project: RuntimeProject) -> None:
    """Confirm the prepared checkout is exactly the manifest revision."""
    result = subprocess.run(
        ["git", "-C", str(checkout), "rev-parse", "HEAD"],
        capture_output=True,
        text=True,
        check=False,
    )
    actual = result.stdout.strip()
    if result.returncode != 0 or actual != project["revision"]:
        raise ValueError(
            f"{project['name']} is not at pinned revision {project['revision']} "
            f"(found {actual or result.stderr.strip() or 'unknown'})"
        )


def python_path(checkout: Path) -> Path:
    """Find the already-prepared project virtualenv without creating one."""
    candidates = [checkout / ".venv/bin/python", checkout / ".venv/Scripts/python.exe"]
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(f"prepared virtualenv is missing: {checkout / '.venv'}")


def clean_environment() -> dict[str, str]:
    """Pass only benign process configuration into third-party execution."""
    source = os.environ
    allowed = {
        name: source[name] for name in ("LANG", "LC_ALL", "PATH") if name in source
    }
    allowed.update(
        {
            "HOME": tempfile.mkdtemp(prefix="karva-runtime-home-"),
            "PYTHONNOUSERSITE": "1",
            "PYTHONHASHSEED": "0",
        }
    )
    return allowed


def run_project(
    project: RuntimeProject,
    checkout: Path,
    sandbox: Path,
    output_dir: Path,
) -> SuiteReport:
    """Run the existing comparison script inside the explicit sandbox."""
    verify_revision(checkout, project)
    python = python_path(checkout)
    output = output_dir / f"{project['name']}.json"
    command = [
        str(sandbox),
        str(python),
        "-",
        project["name"],
        project["revision"],
        str(output),
        project["fixtures"],
        *project["paths"],
    ]
    environment = clean_environment()
    environment["PATH"] = f"{python.parent}{os.pathsep}{environment['PATH']}"
    result = subprocess.run(
        command,
        cwd=checkout,
        capture_output=True,
        text=True,
        input=COMPATIBILITY_SCRIPT.read_text(),
        env=environment,
        check=False,
    )
    report: dict[str, object] = {}
    if output.is_file():
        report = json.loads(output.read_text())
    status = (
        "matched"
        if result.returncode == 0 and report.get("verdict") == "matched"
        else "different"
    )
    if result.returncode != 0 or not report:
        status = "failed"
    return {
        "project": project["name"],
        "revision": project["revision"],
        "sandbox": str(sandbox),
        "status": status,
        "exit_code": result.returncode,
        "report": report,
        "stdout": result.stdout,
        "stderr": result.stderr,
    }


def render_markdown(reports: list[SuiteReport]) -> str:
    """Render one row per suite while retaining the full JSON artifact."""
    lines = [
        "# Trusted pytest runtime corpus",
        "",
        "Third-party suites ran only inside the caller-provided network sandbox.",
        "",
        "| Suite | Revision | Status | Pytest cases | Karva cases | Verdict |",
        "| --- | --- | --- | ---: | ---: | --- |",
    ]
    for suite in reports:
        report = suite["report"]
        lines.append(
            "| `{}` | `{}` | {} | {} | {} | {} |".format(
                suite["project"],
                suite["revision"][:12],
                suite["status"],
                report.get("pytest_cases", "n/a"),
                report.get("karva_cases", "n/a"),
                report.get("verdict", "n/a"),
            )
        )
    return "\n".join(lines) + "\n"


def main() -> None:
    """Run selected trusted suites and fail after writing both reports."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout_root", type=Path)
    parser.add_argument("output_dir", type=Path)
    parser.add_argument(
        "--manifest",
        type=Path,
        default=Path("crates/karva_benchmark/corpus/runtime_projects.toml"),
    )
    parser.add_argument("--inventory", type=Path, required=True)
    parser.add_argument("--sandbox", type=Path, required=True)
    parser.add_argument("--project", action="append", dest="selected")
    args = parser.parse_args()
    if not args.sandbox.is_file() or not os.access(args.sandbox, os.X_OK):
        parser.error(f"sandbox executable is not available: {args.sandbox}")
    if not COMPATIBILITY_SCRIPT.is_file():
        parser.error(f"compatibility script is missing: {COMPATIBILITY_SCRIPT}")

    projects = load_projects(args.manifest, args.inventory)
    if args.selected:
        projects = [project for project in projects if project["name"] in args.selected]
        unknown = set(args.selected) - {project["name"] for project in projects}
        if unknown:
            parser.error(f"unknown trusted projects: {sorted(unknown)}")
    args.output_dir.mkdir(parents=True, exist_ok=True)
    reports = []
    for project in projects:
        try:
            reports.append(
                run_project(
                    project,
                    project_root(args.checkout_root, project),
                    args.sandbox.resolve(),
                    args.output_dir.resolve(),
                )
            )
        except (FileNotFoundError, OSError, ValueError, json.JSONDecodeError) as error:
            reports.append(
                {
                    "project": project["name"],
                    "revision": project["revision"],
                    "sandbox": str(args.sandbox),
                    "status": "failed",
                    "exit_code": 1,
                    "report": {"error": str(error)},
                    "stdout": "",
                    "stderr": str(error),
                }
            )
    report_path = args.output_dir / "runtime-corpus.json"
    markdown_path = args.output_dir / "runtime-corpus.md"
    report_path.write_text(
        json.dumps(
            {"sandbox": str(args.sandbox), "suites": reports},
            indent=2,
            sort_keys=True,
        )
        + "\n"
    )
    markdown_path.write_text(render_markdown(reports))
    print(markdown_path.read_text(), end="")
    if any(report["status"] != "matched" for report in reports):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
