"""Prepare pinned Python test sources for static checks without installing packages."""

import argparse
import csv
import hashlib
import io
import json
import tarfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path, PurePosixPath
from urllib.request import urlopen


def test_sources(archive):
    """Copy only regular test files, never interpreting member paths as local paths."""
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r|gz") as source:
        for member in source:
            path = PurePosixPath(member.name)
            if not member.isfile() or not (
                path.name == "conftest.py"
                or path.match("test*.py")
                or path.match("*_test.py")
            ):
                continue
            with source.extractfile(member) as stream:
                yield member.name, stream.read()


def download(project):
    """Return only verified source archive bytes."""
    name = project["project"]
    if (
        not name.isascii()
        or not name.replace("-", "").replace("_", "").replace(".", "").isalnum()
    ):
        raise ValueError(f"Invalid package name {name!r}")
    url = project["url"]
    if not url.startswith("https://files.pythonhosted.org/"):
        raise ValueError(f"Invalid archive URL for {name}")
    with urlopen(url) as response:
        if "bytes" in project:
            expected = int(project["bytes"])
            archive = response.read(expected + 1)
            if len(archive) != expected:
                raise ValueError(
                    f"Expected {expected} bytes for {name}, received {len(archive)}"
                )
        else:
            archive = response.read()
    if hashlib.sha256(archive).hexdigest() != project["sha256"]:
        raise ValueError(f"Unexpected SHA-256 for {name}")
    return archive


def prepare(project, destination):
    """Extract numbered test sources for static checks only."""
    archive = download(project)
    name = project["project"]
    root = destination / name
    root.mkdir()
    paths = {}
    for index, (original, data) in enumerate(test_sources(archive)):
        path = root / f"test_{index}.py"
        path.write_bytes(data)
        paths[path.name] = original
    (root / "paths.json").write_text(json.dumps(paths, indent=2) + "\n")
    return len(paths)


def inventory(*, extended=False):
    """Leave scheduled runs on the original sample unless explicitly extended."""
    with Path(__file__).with_name("projects.csv").open(newline="") as stream:
        projects = {row["project"]: row for row in csv.DictReader(stream)}
    if extended:
        with Path(__file__).with_name("extended.csv").open(newline="") as stream:
            for row in csv.DictReader(stream):
                if row["result"] == "included":
                    projects[row["project"]] = row
    return projects


def main():
    """Download the selected releases into a new directory."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--extended", action="store_true", help="Include the additional PyPI releases"
    )
    parser.add_argument("destination", type=Path)
    parser.add_argument("projects", nargs="*")
    args = parser.parse_args()
    projects = inventory(extended=args.extended)
    selected = args.projects or list(projects)
    if unknown := set(selected) - projects.keys():
        parser.error(f"Unknown projects: {sorted(unknown)}")
    args.destination.mkdir(parents=True)
    with ThreadPoolExecutor() as pool:
        tasks = {
            name: pool.submit(prepare, projects[name], args.destination)
            for name in selected
        }
        for name, task in tasks.items():
            print(f"{name}: {task.result()} files")


if __name__ == "__main__":
    main()
