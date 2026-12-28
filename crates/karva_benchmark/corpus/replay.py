"""Replay reviewed source releases on macOS in disposable offline environments."""

import argparse
import contextlib
import csv
import io
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from prepare import download
from report import MANIFEST

HERE = Path(__file__).resolve().parent
SANDBOX = Path("/usr/bin/sandbox-exec")


def unpack(archive, root):
    """Extract regular files only into a fresh tree with one top-level directory."""
    root.mkdir()
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r|gz") as source:
        for member in source:
            if member.isfile():
                source.extract(member, root, filter="data")
    (project,) = root.iterdir()
    if not project.is_dir():
        raise ValueError("Expected a source release directory")
    return project


def stop_session(leader):
    """Stop workers that Karva moved into their own process groups."""
    with contextlib.suppress(ProcessLookupError):
        os.killpg(leader, signal.SIGKILL)
    # macOS has no signal-by-session operation. Check membership immediately
    # before signalling each PID so concurrent releases remain independent.
    pids = subprocess.check_output(["/bin/ps", "-axo", "pid="]).split()
    for pid in map(int, pids):
        with contextlib.suppress(ProcessLookupError):
            if os.getsid(pid) == leader:
                os.kill(pid, signal.SIGKILL)


def missing_imports(lines):
    """Extract import names from pytest output without installing inferred packages."""
    pattern = re.compile(
        rb"(?:ModuleNotFoundError: No module named|Failed to import filter module) "
        rb"'([a-zA-Z_][a-zA-Z_0-9.]*)'"
    )
    return sorted(
        {match[1].decode("ascii") for line in lines if (match := pattern.search(line))}
    )


def runner_failure(log):
    """Recognize pytest plugin import failures that precede a case report."""
    match = re.fullmatch(
        rb'ImportError: Error importing plugin "[^"]+": No module named '
        rb"'([a-zA-Z_][a-zA-Z_0-9.]*)'",
        log.rstrip().rpartition(b"\n")[2],
    )
    if match:
        module = match[1].decode("ascii")
        return {
            "verdict": "pytest blocked",
            "missing_imports": [module],
            "reason": f"Missing imports: {module}",
        }
    return {"verdict": "runner blocked", "reason": log.decode(errors="replace")}


def classify(payload, imports):
    """Keep collection failures distinct from differences in completed runs."""
    if (
        payload["pytest_exit"] not in (0, 1)
        or not payload["pytest_cases"]
        or payload.get("pytest_collection_errors")
    ):
        payload["verdict"] = "pytest blocked"
        payload["missing_imports"] = imports
        if imports:
            payload["reason"] = "Missing imports: " + ", ".join(imports)
        elif errors := payload.get("pytest_collection_errors"):
            payload["reason"] = "Collection errors: " + ", ".join(errors)
        else:
            payload["reason"] = f"pytest exited with {payload['pytest_exit']}"
    elif payload["karva_exit"] not in (0, 1) or not payload["karva_cases"]:
        payload["verdict"] = "karva blocked"
        payload["reason"] = f"Karva exited with {payload['karva_exit']}"


class ReplayTimeout(TimeoutError):
    """The shared time budget expired while running a release."""


def timeout_reason(lines, timeout):
    """Retain the last comparison phase without copying suite output into reports."""
    phase = "startup"
    for line in lines:
        if match := re.fullmatch(rb"karva-replay: (Karva|pytest|comparison)\n", line):
            phase = match[1].decode("ascii")
    return f"Exceeded {timeout}s suite timeout during {phase}"


def run_offline(command, project, work, venv, timeout):
    """Restrict writes to this release and allow only local Unix socket IPC."""
    interpreter = (venv / "bin/python").resolve()
    executable = venv / "bin/python"
    if executable.is_symlink():
        executable.unlink()
        executable.symlink_to(interpreter)
    env = {
        "HOME": str(work),
        "TMPDIR": str(work),
        "VIRTUAL_ENV": str(venv),
        "PATH": f"{venv}/bin:/usr/bin:/bin",
        "PYTHONPATH": f"{project}:{project / 'src'}",
        "PYTHONDONTWRITEBYTECODE": "1",
        "PYTHONHASHSEED": "0",
        "LANG": "en_US.UTF-8",
        "CI": "true",
    }
    args = [
        SANDBOX,
        "-D",
        f"PY={interpreter.parent.parent}",
        "-D",
        f"ENV={venv}",
        "-D",
        f"WORK={work}",
        "-f",
        HERE / "runtime.sb",
        *command,
    ]
    with tempfile.TemporaryFile() as log:
        with subprocess.Popen(
            args,
            cwd=project,
            env=env,
            start_new_session=True,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=subprocess.STDOUT,
        ) as process:
            try:
                code = process.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                code = None
            finally:
                stop_session(process.pid)
        log.seek(0)
        if code is None:
            raise ReplayTimeout(timeout_reason(log, timeout))
        if code:
            raise subprocess.CalledProcessError(code, command, stderr=log.read())
        return missing_imports(log)


def replay(project, args):
    """Use a separate wheel-only environment for each verified source archive."""
    name = project["project"]
    revision = project["sha256"]
    result = {"project": name, "revision": revision, "selection": "full"}
    stage = "setup"
    try:
        with tempfile.TemporaryDirectory(dir="/private/tmp") as tmp:
            root = Path(tmp)
            venv = root / "env"
            work = root / "work"
            work.mkdir()
            source = unpack(download(project), work / "source")
            subprocess.run(
                ["uv", "venv", "--no-config", "--python", args.python, venv],
                check=True,
                capture_output=True,
            )
            python = venv / "bin/python"
            dependencies = [
                f"{name}=={project['version']}",
                args.pytest,
                args.wheel,
            ]
            if args.requirements:
                extra = args.requirements / f"{name}.txt"
                if extra.is_file():
                    dependencies.extend(["-r", extra.resolve()])
            subprocess.run(
                [
                    "uv",
                    "pip",
                    "install",
                    "--no-config",
                    "--no-sources",
                    "--only-binary=:all:",
                    "--python",
                    python,
                    *dependencies,
                ],
                check=True,
                capture_output=True,
            )
            script = work / "compatibility.py"
            shutil.copyfile(HERE.parent / "scripts/compatibility.py", script)
            output = work / "result.json"
            stage = "runner"
            imports = run_offline(
                [python, script, name, revision, output, "default"],
                source,
                work,
                venv,
                args.timeout,
            )
            if output.is_symlink() or not output.is_file():
                raise ValueError("Missing regular report file")
            payload = json.loads(output.read_bytes())
            if payload["project"] != name or payload["revision"] != revision:
                raise ValueError("Wrong project or revision")
            classify(payload, imports)
            result.update(payload)
    except ReplayTimeout as error:
        result.update(verdict="timeout", reason=str(error))
    except subprocess.CalledProcessError as error:
        if stage == "runner":
            result.update(runner_failure(error.stderr))
        else:
            result.update(
                verdict="setup blocked", reason=error.stderr.decode(errors="replace")
            )
    except (OSError, ValueError, TypeError, KeyError, tarfile.TarError) as error:
        result.update(verdict=f"{stage} blocked", reason=str(error))
    (args.directory / f"{name}.json").write_text(json.dumps(result, indent=2))
    print(name, result["verdict"], flush=True)


def main():
    """Require an explicit selection and a fresh output directory."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("wheel", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--python", default="3.13")
    parser.add_argument("--pytest", default="pytest==9.0.2")
    parser.add_argument("--requirements", type=Path)
    parser.add_argument("--timeout", type=float, required=True)
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("projects", nargs="+")
    args = parser.parse_intermixed_args()
    if sys.platform != "darwin" or not SANDBOX.is_file():
        parser.error("macOS sandbox-exec is required")
    args.wheel = args.wheel.resolve(strict=True)
    if args.wheel.suffix != ".whl" or not args.wheel.is_file():
        parser.error("Expected a Karva wheel")
    if args.jobs < 1 or not 0 < args.timeout < float("inf"):
        parser.error("Use positive jobs and a finite positive timeout")
    with MANIFEST.open(newline="") as stream:
        projects = {row["project"]: row for row in csv.DictReader(stream)}
    names = projects if args.projects == ["all"] else dict.fromkeys(args.projects)
    if unknown := set(names) - projects.keys():
        parser.error(f"Unknown projects: {sorted(unknown)}")
    args.directory.mkdir(parents=True)
    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(lambda name: replay(projects[name], args), names))


if __name__ == "__main__":
    main()
