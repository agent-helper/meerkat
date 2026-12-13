import json
from pathlib import Path
import subprocess
import sys
import unittest

FIXTURE = Path(__file__).resolve().parents[1] / "native_codex_fixture.py"

class NativeCodexFixture(unittest.TestCase):
    def test_lists_and_reads_history_without_executing_a_turn(self):
        methods = ["initialize", "project/list", "thread/list", "thread/items/list", "thread/read", "turn/start"]
        result = subprocess.run([sys.executable, str(FIXTURE)], input="".join(json.dumps(dict(id=i, method=m)) + "\n" for i, m in enumerate(methods)), capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        replies = [json.loads(line) for line in result.stdout.splitlines()]
        self.assertEqual(replies[2]["result"]["data"][0]["id"], "verify-codex")
        self.assertEqual(len(replies[3]["result"]["data"]), 2)
        self.assertIn("error", replies[5])

if __name__ == "__main__":
    unittest.main()
