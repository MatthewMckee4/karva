"""Verify the static corpus loader never trusts paths or executes package code."""

import hashlib
import io
import json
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


if __name__ == "__main__":
    test_source_selection()
