"""Run a curated pytest corpus through an explicit network sandbox.

Git suites arrive preinstalled. For reviewed releases, prepare a fresh
wheel-only environment from verified archives. Execute the existing
compatibility comparison script inside the caller-provided sandbox. It refuses
to run without that explicit boundary so a scheduled job cannot accidentally
execute third-party tests on the host network.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path
from typing import NotRequired, TypedDict

# Keep the standalone script usable outside the repository root.
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from crates.karva_benchmark.corpus.prepare import download, test_sources

CORPUS = Path(__file__).resolve().parents[1] / "crates/karva_benchmark/corpus"


class RuntimeProject(TypedDict):
    """Pinned source and test selection for one trusted runtime suite."""

    name: str
    repository: str
    release: NotRequired[dict[str, str]]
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


def load_releases(corpus: Path) -> list[RuntimeProject]:
    """Require explicit re-review when a static corpus pin changes."""
    with (corpus / "projects.csv").open(newline="") as stream:
        sources = {row["project"]: row for row in csv.DictReader(stream)}
    projects = []
    with (corpus / "runtime_releases.csv").open(newline="") as stream:
        for pin in csv.DictReader(stream):
            name = pin["project"]
            source = sources.pop(name, None)
            if not source or any(
                source[key] != pin[key] for key in ("version", "sha256")
            ):
                raise ValueError(
                    f"unknown, duplicate or changed runtime release: {name}"
                )
            if (
                not re.fullmatch(r"[a-z0-9-]+", name)
                or not re.fullmatch(r"[0-9.]+", pin["version"])
                or not re.fullmatch(r"[0-9a-f]{64}", pin["wheel_sha256"])
            ):
                raise ValueError(f"invalid wheel pin for {name}")
            projects.append(
                RuntimeProject(
                    name=name,
                    repository=source["url"],
                    revision=source["sha256"],
                    paths=["tests"],
                    fixtures="default",
                    release={**source, "wheel_sha256": pin["wheel_sha256"]},
                )
            )
    if not projects:
        raise ValueError("empty runtime release selection")
    return projects


def prepare_release(release: dict[str, str], checkout: Path, wheel: Path) -> None:
    """Copy flat test modules only. Never give an sdist to an installer."""
    archive = download(release)
    checkout.mkdir(parents=True)
    # Anchor discovery here even when the sandbox exposes a parent project.
    (checkout / "pyproject.toml").write_text("[tool.pytest.ini_options]\n")
    tests = checkout / "tests"
    tests.mkdir()
    for original, data in test_sources(archive):
        path = Path(original)
        if path.parent.parts[1:] not in ((), ("tests",)):
            continue
        if ".." in path.parts or path.is_absolute():
            raise ValueError(f"unexpected test path: {original}")
        with (tests / path.name).open("xb") as module:
            module.write(data)
    if not any(tests.glob("test*.py")):
        raise ValueError(f"no tests for {release['project']}")
    environment = checkout / ".venv"
    subprocess.run(
        ["uv", "--no-config", "venv", "--python", sys.executable, str(environment)],
        check=True,
    )
    requirements = (CORPUS / "runtime_requirements.txt").read_text()
    wheel_hash = hashlib.sha256(wheel.read_bytes()).hexdigest()
    requirements += (
        f"{release['project']}=={release['version']} "
        f"--hash=sha256:{release['wheel_sha256']}\n"
        f"{wheel.resolve().as_uri()} --hash=sha256:{wheel_hash}\n"
    )
    subprocess.run(
        [
            "uv",
            "--no-config",
            "pip",
            "install",
            "--python",
            str(python_path(checkout)),
            "--only-binary",
            ":all:",
            "--require-hashes",
            "-r",
            "-",
        ],
        input=requirements,
        text=True,
        check=True,
    )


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
    if "release" not in project:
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
    if output.is_file() and output.stat().st_size:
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
    parser.add_argument(
        "--release-wheel",
        type=Path,
        help="Include reviewed releases using this local Karva wheel",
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
    if args.release_wheel:
        projects.extend(load_releases(CORPUS))
    if args.selected:
        projects = [project for project in projects if project["name"] in args.selected]
        unknown = set(args.selected) - {project["name"] for project in projects}
        if unknown:
            parser.error(f"unknown trusted projects: {sorted(unknown)}")
    args.output_dir.mkdir(parents=True, exist_ok=True)
    reports = []
    for project in projects:
        try:
            if "release" in project:
                prepare_release(
                    project["release"],
                    args.checkout_root / project["name"],
                    args.release_wheel,
                )
            reports.append(
                run_project(
                    project,
                    project_root(args.checkout_root, project),
                    args.sandbox.resolve(),
                    args.output_dir.resolve(),
                )
            )
        except (OSError, ValueError, subprocess.CalledProcessError) as error:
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
        if reports[-1]["status"] == "failed":
            failure = args.output_dir / f"{project['name']}.json"
            failure.write_text(json.dumps(reports[-1], indent=2) + "\n")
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
