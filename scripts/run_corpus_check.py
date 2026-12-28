"""Run Karva's static pytest checker over every pinned corpus release.

The checker reads source text only. This runner deliberately does not install
the releases or import their modules, so it is suitable for a scheduled CI
survey of third-party sources.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
from collections import Counter
from pathlib import Path
from typing import Literal, TypedDict

FINDING = re.compile(r"warning\[([^]]+)\]")
Status = Literal["clean", "findings", "failure"]


class ProjectResult(TypedDict):
    """Static-check result for one prepared release."""

    project: str
    status: Status
    exit_code: int | None
    finding_count: int
    finding_codes: dict[str, int]
    failure_reason: str
    output: str


def check_project(binary: Path, project: Path) -> ProjectResult:
    """Check one prepared project and retain all diagnostics as data."""
    try:
        result = subprocess.run(
            [str(binary), "check", "--pytest", str(project)],
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError as error:
        return {
            "project": project.name,
            "status": "failure",
            "exit_code": None,
            "finding_count": 0,
            "finding_codes": {},
            "failure_reason": f"checker invocation failed: {error}",
            "output": "",
        }

    output = result.stdout + result.stderr
    finding_codes = dict(Counter(FINDING.findall(output)))
    finding_count = sum(finding_codes.values())
    status: Status = "clean"
    failure_reason = ""
    if result.returncode == 1 and finding_count:
        status = "findings"
    elif result.returncode != 0 or finding_count:
        status = "failure"
        failure_reason = (
            f"checker exited {result.returncode} after {finding_count} findings"
        )
    return {
        "project": project.name,
        "status": status,
        "exit_code": result.returncode,
        "finding_count": finding_count,
        "finding_codes": finding_codes,
        "failure_reason": failure_reason,
        "output": output,
    }


def render_markdown(results: list[ProjectResult]) -> str:
    """Render a compact summary suitable for a workflow job summary."""
    projects = len(results)
    clean = sum(result["status"] == "clean" for result in results)
    findings_projects = sum(result["status"] == "findings" for result in results)
    failures = sum(result["status"] == "failure" for result in results)
    findings: Counter[str] = Counter()
    for result in results:
        findings.update(result["finding_codes"])
    projects_by_code: dict[str, set[str]] = {}
    for result in results:
        for code in result["finding_codes"]:
            projects_by_code.setdefault(code, set()).add(result["project"])
    lines = [
        "# Pytest compatibility corpus",
        "",
        (
            "This is a static source survey. It does not install, import or execute "
            "the pinned projects."
        ),
        "",
        f"Checked **{projects}** releases. **{clean}** had no known findings.",
        f"**{findings_projects}** had findings and **{failures}** failed to check.",
        "",
        "| Finding | Projects | Occurrences |",
        "| --- | ---: | ---: |",
    ]
    lines.extend(
        f"| `{code}` | {len(projects_by_code[code])} | {count} |"
        for code, count in findings.most_common()
    )
    if not findings:
        lines.append("| none | 0 | 0 |")
    failed_results = [result for result in results if result["status"] == "failure"]
    if failed_results:
        lines.extend(
            [
                "",
                "## Checker failures",
                "",
                "| Project | Exit code | Reason |",
                "| --- | ---: | --- |",
            ]
        )
        lines.extend(
            "| `{}` | {} | {} |".format(
                result["project"],
                result["exit_code"] if result["exit_code"] is not None else "n/a",
                result["failure_reason"].replace("|", "\\|"),
            )
            for result in failed_results
        )
    return "\n".join(lines) + "\n"


def main() -> None:
    """Parse arguments, check all prepared projects and write both reports."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source_dir", type=Path)
    parser.add_argument("output_json", type=Path)
    parser.add_argument("output_markdown", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/karva"))
    args = parser.parse_args()

    projects = sorted(path for path in args.source_dir.iterdir() if path.is_dir())
    if not projects:
        parser.error(f"no prepared projects found in {args.source_dir}")
    if not args.binary.is_file():
        parser.error(f"Karva binary does not exist: {args.binary}")

    results = [check_project(args.binary, project) for project in projects]
    args.output_json.parent.mkdir(parents=True, exist_ok=True)
    args.output_json.write_text(json.dumps(results, indent=2, sort_keys=True) + "\n")
    markdown = render_markdown(results)
    args.output_markdown.write_text(markdown)
    print(markdown, end="")
    if any(result["status"] == "failure" for result in results):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
