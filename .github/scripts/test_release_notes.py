import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from min_version import render
from release_notes import assets, changes


class ReleaseNotesTest(unittest.TestCase):
    def test_tag_section_wins_and_does_not_include_other_releases(self):
        log = "## Unreleased\nFuture\n## 1.2.0 (2026-12-14)\nNew\n### Fixes\nBug\n## 1.1.0\nOld"
        self.assertEqual(changes("v1.2.0", log, ""), "New\n### Fixes\nBug")

    def test_missing_or_repeated_unreleased_notes_fail(self):
        for body in ["", "## Unreleased\nAlready published", "## 1.2.0\n\n## 1.1.0\nOld"]:
            with self.subTest(body=body), self.assertRaises(ValueError):
                changes("v1.2.0", body, body)

    def test_incomplete_downloads_fail(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(ValueError):
                assets(Path(tmp), "v1.0.0", "https://example.invalid")

    def test_tag_to_release_and_policy_sync(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = dict(os.environ, GITHUB_REPOSITORY="example/app", MIN_VERSION="0.1.0")

            def git(*args):
                subprocess.run(["git", *args], cwd=root, check=True, capture_output=True)

            git("init")
            git("config", "user.name", "Release test")
            git("config", "user.email", "test@example.invalid")
            log = root / "CHANGELOG.md"
            for tag, note in [("v0.1.0", "old entry"), ("v0.1.1", "new entry")]:
                log.write_text(f"## Unreleased\n{note}\n", encoding="utf8")
                git("add", "CHANGELOG.md")
                git("commit", "--no-gpg-sign", "-m", f"commit for {tag}")
                git("tag", "--no-sign", tag)

            dist = root / "dist"
            dist.mkdir()
            names = ["oxitune-v0.1.1-windows-x64-setup.exe", "oxitune-v0.1.1-windows-x64.zip",
                     "oxitune-v0.1.1-linux-x64.tar.gz", "oxitune-windows-x64.exe", "oxitune-linux-x64"]
            for name in names:
                (dist / name).write_bytes(name.encode())
            script = Path(__file__).with_name("release_notes.py").resolve()
            subprocess.run([sys.executable, "-B", script, "v0.1.1"], cwd=root, env=env, check=True)
            body = (dist / "notes.md").read_text(encoding="utf8")
            self.assertIn("new entry", body)
            self.assertIn("commit for v0.1.1", body)
            self.assertNotIn("commit for v0.1.0", body)
            self.assertIn("/compare/v0.1.0...v0.1.1", body)
            sums = (dist / "SHA256SUMS").read_text().splitlines()
            self.assertEqual(len(sums), len(names))
            for name in names:
                self.assertIn(f"/releases/download/v0.1.1/{name}", body)
                self.assertIn(f"{hashlib.sha256(name.encode()).hexdigest()}  {name}", sums)
            synced = render(body, "0.1.1", "v0.1.1")
            self.assertIn("<!-- oxitune-min-version: 0.1.1 -->", synced)
            self.assertIn("**Phiên bản tối thiểu** `0.1.1`", synced)
            self.assertEqual(synced.split("## ", 1)[1], body.split("## ", 1)[1])
