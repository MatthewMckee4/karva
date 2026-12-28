"""Compare one pinned project's pytest cases with Karva's structured results."""

import ast
import json
import platform
import subprocess
import sys
from collections import Counter, defaultdict
from importlib import metadata
from pathlib import Path
from tempfile import TemporaryDirectory

import pytest


class PytestCases:
    """Keep collection separate from outcomes, including setup and teardown errors."""

    def __init__(self):
        """Record all aliases so duplicate IDs cannot hide lost cases."""
        self.names = defaultdict(list)
        self.plain = set()
        self.indices = {}
        self.positions = {}
        self.results = {}
        self.plugins = {}
        self.module_skips = set()
        self.collection_errors = set()

    @pytest.hookimpl(wrapper=True, tryfirst=True)
    def pytest_generate_tests(self, metafunc):
        """Capture each axis before pytest flattens direct parameter indices."""
        result = yield
        for call in getattr(metafunc, "_calls", ()):
            self.positions[id(call)] = (call, dict(call.indices))
        return result

    def pytest_collection_finish(self, session):
        """Use exact IDs or simple scalar arguments, never collection order."""
        for _plugin, dist in session.config.pluginmanager.list_plugin_distinfo():
            self.plugins[dist.project_name] = dist.version
        for item in session.items:
            path, _, name = item.nodeid.partition("::")
            prefix = path.removesuffix(".py").replace("/", ".") + "::"
            aliases = [prefix + name]
            if hasattr(item, "callspec"):
                base = prefix + name.partition("[")[0]
                aliases = [f"{base}({item.callspec.id})"]
                if positions := self.positions.get(id(item.callspec)):
                    self.indices[item.nodeid] = positions[1]
                params = item.callspec.params
                if all(
                    type(v) in (str, bytes, int, float, bool, type(None))
                    for v in params.values()
                ):
                    args = ", ".join(f"{k}={v!r}" for k, v in params.items())
                    aliases.append(f"{base}({args})")
            else:
                self.plain.add(prefix + name)
            self.names[item.nodeid].append(aliases)
        self.positions.clear()

    def pytest_collectreport(self, report):
        """Record module-level collection outcomes separately from test items."""
        if report.skipped and report.nodeid.endswith(".py"):
            module = module_name(report.nodeid)
            self.module_skips.add(module)
        elif report.failed:
            self.collection_errors.add(
                module_name(report.nodeid) if report.nodeid else "<session>"
            )

    def pytest_runtest_logreport(self, report):
        """Preserve unexpected passes and expected failures as distinct outcomes."""
        if report.when == "call" or not report.passed:
            status = report.outcome
            if hasattr(report, "wasxfail"):
                status = "xfailed" if report.skipped else "xpassed"
            elif report.failed and report.when != "call":
                status = "error"
            # A skipped teardown must not erase a setup error or a failing body.
            if report.skipped and self.results.get(report.nodeid) in {
                "error",
                "failed",
                "xfailed",
            }:
                return
            self.results[report.nodeid] = status


def case_key(base, indices):
    """Use a deterministic key for all arguments, including indirect fixtures."""
    return f"{base}({json.dumps(indices, sort_keys=True)})"


def module_name(nodeid):
    """Convert a pytest module node ID to Karva's dotted module identity."""
    path = nodeid.split("::", 1)[0].removesuffix(".py")
    return path.replace("\\", ".").replace("/", ".")


def is_module_result(test):
    """Identify Karva's synthetic result for a module-level outcome."""
    return test["full_name"].endswith("::<module>")


def module_skips(tests):
    """Return Karva module identities whose collection result was skipped."""
    return {
        test["full_name"].removesuffix("::<module>")
        for test in tests
        if is_module_result(test) and test["status"] == "skipped"
    }


def module_results(tests):
    """Return every synthetic Karva module result, including errors."""
    return {
        test["full_name"].removesuffix("::<module>"): test["status"]
        for test in tests
        if is_module_result(test)
    }


def compare_module_skips(cases, tests):
    """Compare module outcomes without including them in test-item matching."""
    pytest_skips = cases.module_skips
    karva_modules = module_results(tests)
    karva_skips = {
        module for module, status in karva_modules.items() if status == "skipped"
    }
    differences = {}
    for module in sorted(pytest_skips - karva_skips):
        key = f"{module}::<module>"
        if module in karva_modules:
            differences[key] = {
                "kind": "mismatch",
                "pytest": "skipped",
                "karva": karva_modules[module],
            }
        else:
            differences[key] = {"kind": "missing", "pytest": "skipped"}
    for module in sorted(karva_skips - pytest_skips):
        differences[f"{module}::<module>"] = {
            "kind": "extra",
            "karva": "skipped",
        }
    for module, status in sorted(karva_modules.items()):
        if status != "skipped" and module not in pytest_skips:
            differences[f"{module}::<module>"] = {
                "kind": "module-error",
                "karva": status,
            }
    return differences


def compare(cases, tests):
    """Only compare one-to-one matches. Retain duplicate and unresolved identities."""
    # Match source positions only within the same pinned suite. Fixture scheduling
    # can change execution order and distinct objects can share a display name.
    actual = defaultdict(list)
    indexed = set()
    for test in tests:
        if is_module_result(test):
            continue
        name = test["full_name"]
        base = name.partition("(")[0]
        if indices := test.get("parameter_indices"):
            indexed.add(base)
            name = case_key(base, indices)
        elif base in cases.plain:
            # Karva displays fixture values even for tests with no parameter axes.
            # Multiple results for the same function still count as ambiguous.
            name = base
        status = test["status"]
        actual[name].append("xfailed" if status == "expected_failure" else status)
    candidates = {}
    for node, groups in cases.names.items():
        base = groups[0][0].partition("(")[0]
        if base in indexed and node in cases.indices:
            key = case_key(base, cases.indices[node])
            candidates[node] = {key} if key in actual else set()
        else:
            candidates[node] = {
                key for group in groups for key in group if key in actual
            }
    counts = Counter(key for keys in candidates.values() for key in keys)
    # A truncated display name may correspond to several pytest cases.
    # Group unresolved parameter variants by function, without guessing their order.
    unmatched = defaultdict(list)
    for key in sorted(actual.keys() - counts.keys()):
        unmatched[key.partition("(")[0]].append(key)
    differences = {}
    for node, keys in sorted(candidates.items()):
        expected = cases.results.get(node)
        if (
            len(cases.names[node]) > 1
            or len(keys) > 1
            or any(counts[k] > 1 or len(actual[k]) > 1 for k in keys)
        ):
            differences[node] = {"kind": "ambiguous", "candidates": sorted(keys)}
        elif not keys:
            base = cases.names[node][0][0].partition("(")[0]
            differences[node] = {
                "kind": "ambiguous" if base in unmatched else "missing",
                "pytest": expected,
            }
        else:
            key = next(iter(keys))
            if expected != actual[key][0]:
                differences[node] = {
                    "kind": "mismatch" if expected else "incomplete",
                    "pytest": expected,
                    "karva": actual[key][0],
                }
    unresolved = {
        cases.names[node][0][0].partition("(")[0]
        for node, keys in candidates.items()
        if not keys
    }
    for base, keys in unmatched.items():
        for key in keys:
            differences[key] = {
                "kind": "unresolved_karva" if base in unresolved else "extra",
                "karva": actual[key],
            }
    return differences


def is_complete(cases, pytest_status, karva_status, report):
    """Allow matching only when collection and both result reports completed."""
    return (
        pytest_status in (0, 1)
        and karva_status in (0, 1)
        and bool(report)
        and bool(cases.names)
        and cases.names.keys() == cases.results.keys()
        and not cases.collection_errors
    )


def features(paths):
    """Inventory possible blockers in test sources, without assuming causality."""
    found = defaultdict(set)
    for root in map(Path, paths):
        for path in sorted(root.rglob("*.py")) if root.is_dir() else [root]:
            try:
                tree = ast.parse(path.read_bytes())
            except SyntaxError:
                found["unparsed"].add(str(path))
                continue
            for node in ast.walk(tree):
                if isinstance(node, ast.ClassDef) and node.name.startswith("Test"):
                    found["test classes"].add(f"{path}:{node.lineno}")
                if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and any(
                    arg.arg == "request"
                    for arg in node.args.args + node.args.kwonlyargs
                ):
                    for expr in ast.walk(node):
                        if (
                            isinstance(expr, ast.Attribute)
                            and isinstance(expr.value, ast.Name)
                            and expr.value.id == "request"
                        ):
                            found[f"request.{expr.attr}"].add(f"{path}:{expr.lineno}")
    return {name: sorted(locations) for name, locations in found.items()}


def main(project, revision, output, fixtures, *paths):
    """Run both tools in the benchmark environment and retain inconclusive runs."""
    args = ["karva", "test", "-n", "1", "--no-ignore"]
    if fixtures == "import":
        args.append("--try-import-fixtures")
    with TemporaryDirectory() as tmp:
        result = Path(tmp) / "results.json"
        print("karva-replay: Karva", file=sys.stderr, flush=True)
        run = subprocess.run(
            [*args, f"--result-output={result}", *paths],
            capture_output=True,
            text=True,
            check=False,
        )
        report = json.loads(result.read_text()) if result.exists() else {}
    cases = PytestCases()
    pytest_args = ["-o", "addopts=", "-q", *paths]
    print("karva-replay: pytest", file=sys.stderr, flush=True)
    status = pytest.main(pytest_args, plugins=[cases])
    print("karva-replay: comparison", file=sys.stderr, flush=True)
    tests = report.get("tests", [])
    complete = is_complete(cases, status, run.returncode, report)
    item_tests = [test for test in tests if not is_module_result(test)]
    differences = compare(cases, item_tests) if complete else {}
    module_differences = compare_module_skips(cases, tests) if complete else {}
    pytest_module_skips = sorted(cases.module_skips)
    karva_module_skips = sorted(module_skips(tests))
    karva_module_errors = {
        module: status
        for module, status in module_results(tests).items()
        if status != "skipped"
    }
    verdict = "inconclusive"
    if complete:
        if (
            status != run.returncode
            or report.get("run_diagnostics")
            or module_differences
        ):
            verdict = "different"
        elif not differences:
            verdict = "matched"
        elif any(
            d["kind"] in {"missing", "extra", "mismatch"} for d in differences.values()
        ) or len(item_tests) != len(cases.names):
            verdict = "different"
    data = {
        "project": project,
        "revision": revision,
        "python": platform.python_version(),
        "platform": platform.platform(),
        "pytest": pytest.__version__,
        "karva": metadata.version("karva"),
        "plugins": cases.plugins,
        "dependencies": sorted(
            f"{d.name}=={d.version}" for d in metadata.distributions()
        ),
        "features": features(paths),
        "karva_args": args + list(paths),
        "pytest_args": pytest_args,
        "run_diagnostics": report.get("run_diagnostics", []),
        "pytest_exit": int(status),
        "karva_exit": run.returncode,
        "pytest_cases": sum(map(len, cases.names.values())),
        "karva_cases": len(item_tests),
        "pytest_module_skips": pytest_module_skips,
        "karva_module_skips": karva_module_skips,
        "pytest_module_skip_count": len(pytest_module_skips),
        "karva_module_skip_count": len(karva_module_skips),
        "karva_module_errors": karva_module_errors,
        "module_skip_differences": module_differences,
        "pytest_collection_errors": sorted(cases.collection_errors),
        "pytest_outcomes": Counter(cases.results.values()),
        "karva_outcomes": Counter(test["status"] for test in item_tests),
        "karva_errors": Counter(
            test["diagnostic"]["code"] for test in tests if "diagnostic" in test
        ),
        "verdict": verdict,
        "differences": differences,
        "counts": Counter(d["kind"] for d in differences.values()),
        "diagnostics": run.stdout + run.stderr if not complete else "",
    }
    Path(output).write_text(json.dumps(data, indent=2, sort_keys=True) + "\n")
    print(project, verdict, data["pytest_cases"], len(tests), data["counts"])


if __name__ == "__main__":
    main(*sys.argv[1:])
