"""Summarize full-suite compatibility reports against the pinned release inventory."""

import argparse
import csv
import html
import json
from collections import Counter
from pathlib import Path

MANIFEST = Path(__file__).with_name("projects.csv")


def read_results(directory, projects):
    """Keep missing releases in the denominator and reject stale reports."""
    for project in projects:
        name = project["project"]
        path = directory / f"{name}.json"
        if not path.exists():
            yield {"project": name, "verdict": "unattempted"}
            continue
        data = json.loads(path.read_text(encoding="utf-8"))
        if (data["project"], data["revision"]) != (name, project["sha256"]):
            raise ValueError(f"Release mismatch in {path}")
        if data.get("selection") != "full":
            raise ValueError(f"Expected a full-suite report in {path}")
        if data["verdict"] == "matched" and (
            not data["pytest_cases"]
            or data["pytest_cases"] != data["karva_cases"]
            or data.get("counts")
            or data.get("pytest_collection_errors")
            or data.get("module_skip_differences")
            or data.get("karva_module_errors")
            or data.get("run_diagnostics")
            or data["pytest_exit"] != data["karva_exit"]
            or data["pytest_exit"] not in (0, 1)
        ):
            raise ValueError(f"Inconsistent match in {path}")
        yield data


def label(result):
    """Separate shared failures and skip-only suites from successful adoption."""
    if result["verdict"] != "matched":
        return result["verdict"]
    if result["pytest_exit"]:
        return "matched with failures"
    if not result["pytest_outcomes"].get("passed"):
        return "matched without passes"
    return "green match"


def case_gap(result):
    """Count comparable case differences only for suites with a passing baseline."""
    counts = result.get("counts", {})
    if (
        result["verdict"] != "different"
        or result.get("pytest_exit") != 0
        or not result.get("pytest_outcomes", {}).get("passed")
        or result.get("pytest_collection_errors")
        or result.get("module_skip_differences")
        or result.get("karva_module_errors")
        or result.get("run_diagnostics")
        or counts.keys() - {"missing", "extra", "mismatch"}
    ):
        return None
    return sum(counts.values()) or None


def render(results, previous, title):
    """Build a portable report without embedding executable project data."""
    counts = Counter(map(label, results))
    rows = []
    for result in results:
        name = result["project"]
        prior = previous.get(name)
        state = label(result)
        change = ""
        if prior and prior.get("verdict") != "unattempted":
            if prior.get("dependencies") != result.get("dependencies"):
                change = "environment changed"
            if label(prior) != state:
                change = f"was {label(prior)} {change}".strip()
        differences = ", ".join(
            f"{kind} {count}"
            for kind, count in sorted(result.get("counts", {}).items())
        )
        if modules := result.get("module_skip_differences"):
            differences = ", ".join(
                filter(None, [differences, f"module differences {len(modules)}"])
            )
        fields = (
            name,
            state,
            result.get("pytest_cases", ""),
            result.get("karva_cases", ""),
            differences or result.get("reason", ""),
            change,
        )
        cells = "".join(f"<td>{html.escape(str(field))}</td>" for field in fields)
        gap = case_gap(result)
        attribute = f' data-gap="{gap}"' if gap is not None else ""
        rows.append(f"<tr{attribute}>{cells}</tr>")
    summary = " · ".join(
        f"{total} {html.escape(state)}" for state, total in sorted(counts.items())
    )
    return f"""<!doctype html>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Karva compatibility</title>
<style>
body {{font: 15px system-ui; margin: 3%; color: #192840}}
table {{border-collapse: collapse; width: 100%}}
th,td {{text-align: left; padding: .65em; border-bottom: 1px solid #dae2ef}}
th {{position:sticky; top:0; background:#edf3fc}}
input {{font:inherit; padding:.5em; margin-bottom:1em}}
</style>
<h1>{html.escape(title)}</h1>
<p>{len(results)} pinned releases · {summary}</p>
<p>A green match requires identical test identities and outcomes, successful exits
and at least one passing test. A blocked pytest baseline cannot establish parity.</p>
<label>Filter releases <input type="search" id="filter"></label>
<label><input type="checkbox" id="rank"> Show passing pytest suites with case
differences, fewest differences first</label>
<p>Ranking excludes ambiguous identities and module or run errors. Totals cover
all releases.</p>
<table>
<thead><tr><th>Release</th><th>Result</th><th>pytest</th><th>Karva</th>
<th>Differences or blocker</th><th>Previous run</th></tr></thead>
<tbody>{"".join(rows)}</tbody>
</table>
<script>
const search = document.getElementById('filter');
const rank = document.getElementById('rank');
const body = document.querySelector('tbody');
const rows = Array.from(body.rows);
function filterRows() {{
  const query = search.value.toLowerCase();
  for (const row of body.rows) {{
    row.hidden = !row.textContent.toLowerCase().includes(query);
  }}
}}
function orderRows() {{
  const ordered = rank.checked
    ? rows.filter(row => row.hasAttribute('data-gap'))
          .sort((a, b) => a.dataset.gap - b.dataset.gap)
    : rows;
  body.replaceChildren(...ordered);
  filterRows();
}}
search.addEventListener('input', filterRows);
rank.addEventListener('change', orderRows);
orderRows();
</script>
"""


def main():
    """Report on all releases, including projects without a completed run."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--title", default="Karva full-suite compatibility")
    args = parser.parse_args()
    with MANIFEST.open(newline="") as stream:
        projects = list(csv.DictReader(stream))
    results = list(read_results(args.directory, projects))
    previous = {}
    if args.previous:
        previous = {r["project"]: r for r in read_results(args.previous, projects)}
    (args.directory / "index.html").write_text(
        render(results, previous, args.title), encoding="utf-8"
    )


if __name__ == "__main__":
    main()
