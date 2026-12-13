import importlib.util
import pathlib
import unittest
import tempfile
import sys
import json
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('validation_runner', ROOT / 'run.py')
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)

class ProductRunnerTests(unittest.TestCase):
    def test_root_target_and_real_handlers(self):
        command, env = runner.product_command()
        self.assertEqual(pathlib.Path(env['CARGO_TARGET_DIR']), ROOT.parents[1] / 'target')
        self.assertIn('meerkat-host', command)
        self.assertIn('test-support', command)
        for name in ['peer_auth', 'peer_session', 'peer_mobile', 'peer_streams', 'peer_management', 'peer_lifecycle']:
            self.assertIn(name, command)
        self.assertIn('--offline', command)
        self.assertIn('--locked', command)

    def test_legacy_probe_also_uses_root_target(self):
        self.assertEqual(runner.BIN, ROOT.parents[1] / 'target/debug/peer-probe')

    def test_timeout_reaps_process_and_records_failure(self):
        command, env = runner.product_command()
        processes = []
        original = runner.subprocess.Popen
        def start(*args, **kwargs):
            self.assertTrue(kwargs['start_new_session'])
            process = original(*args, **kwargs)
            processes.append(process)
            return process
        with tempfile.TemporaryDirectory() as directory, mock.patch.object(runner, 'product_command', return_value=([sys.executable, '-c', 'import time; time.sleep(30)'], env)), mock.patch.object(runner.subprocess, 'Popen', side_effect=start):
            self.assertEqual(runner.product_local(pathlib.Path(directory), timeout=0.05), 1)
            self.assertIsNotNone(processes[0].poll())
            result = json.loads((pathlib.Path(directory)/'product-local.json').read_text())
            self.assertEqual(result['status'], 'FAIL')
            self.assertIn('deadline', result['reason'])

if __name__ == '__main__': unittest.main()
