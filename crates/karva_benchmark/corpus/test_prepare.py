"""Verify the static corpus loader never trusts paths or executes package code."""

import csv
import hashlib
import io
import json
import re
import tarfile
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import prepare
import pytest


def test_source_selection():
    """Treat traversal names as metadata and ignore links and unrelated files."""
    archive = io.BytesIO()
    body = b"raise AssertionError('must never execute')"
    with tarfile.open(mode="w:gz", fileobj=archive) as tar:
        for name in (
            "pkg/../../test_a.py",
            "/conftest.py",
            "pkg/z_test.py",
            "setup.py",
        ):
            member = tarfile.TarInfo(name)
            member.size = len(body)
            tar.addfile(member, io.BytesIO(body))
        link = tarfile.TarInfo("test_link.py")
        link.type = tarfile.SYMTYPE
        link.linkname = "/etc/passwd"
        tar.addfile(link)

    raw = archive.getvalue()
    project = {
        "project": "demo",
        "url": "https://files.pythonhosted.org/demo.tar.gz",
        "sha256": hashlib.sha256(raw).hexdigest(),
    }
    with TemporaryDirectory() as tmp:
        destination = Path(tmp)
        with patch.object(prepare, "urlopen", return_value=io.BytesIO(raw)):
            assert prepare.prepare(project, destination) == 3
        folder = destination / "demo"
        assert json.loads((folder / "paths.json").read_text()) == {
            "test_0.py": "pkg/../../test_a.py",
            "test_1.py": "/conftest.py",
            "test_2.py": "pkg/z_test.py",
        }
        assert (folder / "test_0.py").read_bytes() == body

        project["project"] = "bad"
        with (
            patch.object(prepare, "urlopen", return_value=io.BytesIO(raw + b"x")),
            pytest.raises(ValueError, match="SHA-256"),
        ):
            prepare.prepare(project, destination)
        assert not (destination / "bad").exists()


def test_extended_inventory():
    """Only the opt-in survey adds qualifying releases to the original pins."""
    original = prepare.inventory()
    extended = prepare.inventory(extended=True)
    assert len(original) == 382
    assert len(extended) == 1000
    assert all(extended[name] == pin for name, pin in original.items())
    assert "python-socketio" not in original
    assert extended["python-socketio"]["rank"] == "703"
    assert "selenium" not in extended
    assert "nvidia-nvshmem-cu13" not in extended


def test_extended_selection():
    """Keep a contiguous ranking with unique names and replayable archive pins."""
    with Path(__file__).with_name("extended.csv").open(newline="") as stream:
        rows = list(csv.DictReader(stream))
    names = [*prepare.inventory(), *(row["project"] for row in rows)]
    assert len({re.sub(r"[-_.]+", "-", name.lower()) for name in names}) == len(names)
    for rank, row in enumerate(rows, 701):
        assert int(row["rank"]) == rank
        assert row["version"]
        if row["result"] == "no-sdist":
            assert not row["bytes"]
            assert not row["url"]
            assert not row["sha256"]
            continue
        assert row["result"] in {"included", "no-import"}
        assert 0 < int(row["bytes"]) <= 4_000_000
        assert re.fullmatch(r"[0-9a-f]{64}", row["sha256"])
        assert row["url"].startswith("https://files.pythonhosted.org/")
        assert row["url"].endswith(".tar.gz")


def test_download_size():
    """Read at most one extra byte to detect oversized responses."""
    project = {
        "project": "demo",
        "url": "https://files.pythonhosted.org/demo.tar.gz",
        "sha256": hashlib.sha256(b"abc").hexdigest(),
        "bytes": "3",
    }
    with patch.object(prepare, "urlopen", return_value=io.BytesIO(b"abc")):
        assert prepare.download(project) == b"abc"
    with (
        patch.object(prepare, "urlopen", return_value=io.BytesIO(b"abcdef")),
        pytest.raises(ValueError, match="Expected 3 bytes for demo, received 4"),
    ):
        prepare.download(project)


if __name__ == "__main__":
    test_source_selection()
    test_extended_inventory()
    test_extended_selection()
    test_download_size()
