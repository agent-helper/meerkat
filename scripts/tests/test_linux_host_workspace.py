"""Exercise the normal sync entry point with SSH redirected to a private test home."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class LinuxWorkspaceTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        base = Path(temporary.name)
        self.repo = base / "repo"
        self.home = base / "remote"
        self.home.mkdir()
        self.scripts = self.repo / "scripts"
        self.scripts.mkdir(parents=True)
        for name in ("linux_host.sh", "linux_host_workspace.py"):
            shutil.copy2(Path(__file__).resolve().parents[1] / name, self.scripts)
        subprocess.run(["git", "init", "-q", self.repo], check=True)
        subprocess.run(["git", "-C", self.repo, "add", "."], check=True)
        subprocess.run(["git", "-C", self.repo, "-c", "user.name=Fixture", "-c",
                        "user.email=fixture@example.invalid", "commit", "-qm", "fixture"], check=True)
        shim = base / "ssh"
        shim.write_text('#!/bin/sh\nfor arg do command=$arg; done\nexec sh -c "$command"\n')
        shim.chmod(0o700)
        self.env = dict(os.environ, HOME=str(self.home), PATH=f"{base}:{os.environ['PATH']}",
                        MEERKAT_LINUX_HOST="fixture", MEERKAT_LINUX_DIR="validation")

    def sync(self, **overrides):
        return subprocess.run([self.scripts / "linux_host.sh", "sync"],
                              env=dict(self.env, **overrides), capture_output=True)

    def test_only_the_private_managed_directory_is_reused(self):
        dest = self.home / "validation"
        for key in ("MEERKAT_LINUX_HOST", "MEERKAT_LINUX_DIR"):
            self.assertNotEqual(self.sync(**{key: ""}).returncode, 0)
        self.assertFalse(dest.exists())
        first = self.sync()
        self.assertEqual(first.returncode, 0, first.stderr)
        (dest / "target").mkdir()
        (dest / "target/cache").touch()
        (dest / "stale").touch()
        self.assertEqual(self.sync().returncode, 0)
        self.assertTrue((dest / "target/cache").exists())
        self.assertFalse((dest / "stale").exists())
        self.assertTrue((dest / "scripts/linux_host.sh").is_file())
        shutil.copytree(dest, self.home / "copied")
        self.assertNotEqual(self.sync(MEERKAT_LINUX_DIR="copied").returncode, 0)
        (dest / "target").rename(dest / "real-cache")
        (dest / "target").symlink_to(dest / "real-cache")
        self.assertNotEqual(self.sync().returncode, 0)
        self.assertTrue((dest / "real-cache/cache").is_file())
        (dest / "target").unlink()
        (dest / ".meerkat-linux-validation").write_text("wrong workspace")
        (dest / "sentinel").touch()
        self.assertNotEqual(self.sync().returncode, 0)
        self.assertTrue((dest / "sentinel").exists())

    def test_foreign_directory_and_links_survive(self):
        foreign = self.home / "other"
        foreign.mkdir(mode=0o700)
        (foreign / "sentinel").touch()
        (self.home / "validation").symlink_to(foreign)
        for name in ("other", "validation", "../other", ".", "/"):
            self.assertNotEqual(self.sync(MEERKAT_LINUX_DIR=name).returncode, 0)
        self.assertEqual(list(foreign.iterdir()), [foreign / "sentinel"])
