import importlib.util
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("verifier", Path(__file__).resolve().parents[1] / "verify_claude_control.py")
VERIFIER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(VERIFIER)


@unittest.skipUnless(os.name == "posix", "POSIX session supervisor")
class SupervisorTests(unittest.TestCase):
    def check_cleanup(self, early_exit):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            pidfile = root / "pid"
            source = "import subprocess,sys,time; from pathlib import Path; p=subprocess.Popen([sys.executable,'-c','import time; time.sleep(60)'],process_group=0); Path(sys.argv[1]).write_text(str(p.pid)); " + ("sys.exit(0)" if early_exit else "time.sleep(60)")
            try:
                with (root / "log").open("wb") as log:
                    if early_exit:
                        self.assertEqual(VERIFIER.run_supervised([sys.executable, "-c", source, str(pidfile)], root, dict(os.environ), log, 2), 0)
                    else:
                        with self.assertRaises(subprocess.TimeoutExpired):
                            VERIFIER.run_supervised([sys.executable, "-c", source, str(pidfile)], root, dict(os.environ), log, 1)
                pid = int(pidfile.read_text())
                with self.assertRaises(ProcessLookupError):
                    os.kill(pid, 0)
            finally:
                if pidfile.exists():
                    try:
                        os.kill(int(pidfile.read_text()), signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def test_timeout_cleans_child_in_separate_process_group(self):
        self.check_cleanup(False)

    def test_normal_exit_also_cleans_surviving_child(self):
        self.check_cleanup(True)


if __name__ == "__main__":
    unittest.main()
