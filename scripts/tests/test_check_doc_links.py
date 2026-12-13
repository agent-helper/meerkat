from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "check_doc_links.py"


class CheckDocLinksTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.repo = Path(self.temporary.name) / "repo"
        self.repo.mkdir()
        subprocess.run(["git", "init", "-q", str(self.repo)], check=True)

    def tearDown(self):
        self.temporary.cleanup()

    def write(self, name, text, track=True):
        path = self.repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        if track:
            subprocess.run(["git", "-C", str(self.repo), "add", name], check=True)

    def check(self):
        return subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(self.repo)],
            capture_output=True,
            text=True,
        )

    def test_valid_relative_link_passes(self):
        self.write("a.md", "[b](b.md)\n")
        self.write("b.md", "# B\n")
        self.assertEqual(self.check().returncode, 0)

    def test_missing_target_is_error(self):
        self.write("a.md", "[x](missing.md)\n")
        result = self.check()
        self.assertEqual(result.returncode, 1)
        self.assertIn("a.md:1: missing.md (missing)", result.stdout)

    def test_link_escaping_repo_is_error(self):
        (self.repo.parent / "outside.md").write_text("# outside\n", encoding="utf-8")
        self.write("a.md", "[o](../outside.md)\n")
        result = self.check()
        self.assertEqual(result.returncode, 1)
        self.assertIn("a.md:1: ../outside.md (outside repo)", result.stdout)

    def test_links_in_code_are_ignored(self):
        self.write("a.md", "`[x](nope.md)`\n\n```\n[y](nope.md)\n```\n")
        self.assertEqual(self.check().returncode, 0)

    def test_multi_backtick_code_spans_are_ignored(self):
        self.write("a.md", "`` `[x](nope.md)` `` and ```` ``` ```` then `[y](nope.md)`\n")
        self.assertEqual(self.check().returncode, 0)

    def test_urls_and_anchors_are_ignored(self):
        self.write("a.md", "[a](https://e.com/x) [m](mailto:a@b.c) [s](#section)\n")
        self.assertEqual(self.check().returncode, 0)

    def test_fragment_is_stripped(self):
        self.write("a.md", "[b](b.md#part)\n")
        self.write("b.md", "# B\n")
        self.assertEqual(self.check().returncode, 0)

    def test_non_ascii_file_names_are_checked(self):
        self.write("说明.md", "[x](missing.md)\n")
        result = self.check()
        self.assertEqual(result.returncode, 1)
        self.assertIn("说明.md:1: missing.md (missing)", result.stdout)

    def test_untracked_files_are_skipped(self):
        self.write("u.md", "[x](nope.md)\n", track=False)
        self.assertEqual(self.check().returncode, 0)


if __name__ == "__main__":
    unittest.main()
