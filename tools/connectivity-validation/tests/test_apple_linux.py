import importlib.util
import json
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).parents[1]))
SPEC = importlib.util.spec_from_file_location('apple_linux', pathlib.Path(__file__).parents[1] / 'apple_linux.py')
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)


class Evidence(unittest.TestCase):
    def valid(self):
        return {'status': 'PASS', 'actualPath': 'Direct', 'serviceProfile': 'mobile',
                'phases': [{'phase': phase, 'actualPath': 'Direct(192.168.50.20:47616)'} for phase in module.PHASES],
                'payloadBytes': {'download': 270388, 'upload': 270388}, 'sha256': 'a' * 64}

    def test_rejects_nonmobile_missing_phase_wrong_route_and_photo(self):
        module.validate(self.valid())
        mutations = [lambda v: v.update(serviceProfile='desktop'),
                     lambda v: v['phases'].pop(),
                     lambda v: v['phases'][2].update(actualPath='Relay(local)'),
                     lambda v: v['payloadBytes'].update(upload=10)]
        for mutate in mutations:
            value = self.valid(); mutate(value)
            with self.assertRaises(ValueError): module.validate(value)


class Ownership(unittest.TestCase):
    def test_timeout_cleanup_stops_actual_owner_and_child(self):
        import os, subprocess
        with tempfile.TemporaryDirectory() as root:
            tmp = pathlib.Path(root)
            child_file = tmp / 'child.pid'
            program = "import subprocess,sys,pathlib,time;p=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)']);pathlib.Path(sys.argv[1]).write_text(str(p.pid));print('ready',flush=True);time.sleep(60)"
            with (tmp / 'log').open('wb') as log:
                process = module.Process([sys.executable, '-u', '-c', program, str(child_file)], log, tmp, kind='host')
                try:
                    process.launch(); process.line()
                    with self.assertRaises(subprocess.TimeoutExpired): process.proc.wait(timeout=.02)
                finally:
                    result = process.stop()
                self.assertTrue(result['absent'], result)
                self.assertEqual(module.shared.live_processes([int(child_file.read_text())]), [])

    def test_failed_startup_census_retains_failure_but_reaps_child(self):
        from unittest.mock import patch
        import cross_host_faults
        with tempfile.TemporaryDirectory() as root:
            tmp = pathlib.Path(root)
            with (tmp / 'log').open('wb') as log:
                process = module.Process([sys.executable, '-u', '-c', 'import time;time.sleep(60)'], log, tmp, kind='host')
                with patch.object(cross_host_faults, 'ps_rows', side_effect=RuntimeError('census failure')):
                    with self.assertRaises(RuntimeError): process.launch()
                result = process.stop()
                self.assertFalse(result['absent'])
                self.assertIsNotNone(process.proc.returncode)

class BuildIdentity(unittest.TestCase):
    def test_stale_source_or_executable_is_rejected(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as root:
            tmp = pathlib.Path(root)
            executable = tmp / 'ios/MeerkatKit/.build/debug/MeerkatKitTests.xctest/Contents/MacOS/MeerkatKitTests'
            executable.parent.mkdir(parents=True); executable.write_bytes(b'reviewed executable')
            frozen = {'inputs': {'source': 'reviewed'}, 'executable': str(executable.resolve()), 'executableSHA256': module.digest(executable)}
            manifest = tmp / 'build.json'; manifest.write_text(json.dumps(frozen))
            with patch.object(module, 'ROOT', tmp), patch.object(module, 'build_inputs', return_value={'source': 'reviewed'}):
                self.assertEqual(module.verify_build(manifest), frozen)
                executable.write_bytes(b'stale executable')
                with self.assertRaisesRegex(ValueError, 'stale XCTest'): module.verify_build(manifest)
            with patch.object(module, 'ROOT', tmp), patch.object(module, 'build_inputs', return_value={'source': 'edited'}):
                with self.assertRaisesRegex(ValueError, 'stale Swift'): module.verify_build(manifest)


class ExitedOwner(unittest.TestCase):
    def test_pinned_child_is_reaped_after_actual_parent_exit(self):
        with tempfile.TemporaryDirectory() as root:
            tmp = pathlib.Path(root); child = tmp / 'child.pid'
            program = "import subprocess,sys,pathlib;p=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL);pathlib.Path(sys.argv[1]).write_text(str(p.pid));print('ready',flush=True);sys.stdin.readline()"
            with (tmp / 'log').open('wb') as log:
                process = module.SwiftProcess([sys.executable, '-u', '-c', program, str(child)], log, tmp, kind='host')
                try:
                    process.launch(); process.line(); process.snapshot()
                    process.send('exit'); process.wait_owned(3)
                    self.assertIsNotNone(process.proc.returncode)
                    self.assertTrue(module.shared.live_processes([int(child.read_text())]))
                finally:
                    result = process.stop()
                self.assertTrue(result['absent'], result)
                self.assertEqual(module.shared.live_processes([int(child.read_text())]), [])


class FinalCleanup(unittest.TestCase):
    def test_removal_failure_still_writes_structured_private_failure(self):
        from unittest.mock import patch
        from argparse import Namespace
        with tempfile.TemporaryDirectory() as root:
            tmp = pathlib.Path(root); local = tmp / 'owned'; local.mkdir(); output = tmp / 'result.json'
            report = {'status': 'PASS'}
            with patch.object(module.shared, 'remove_remote_tree', side_effect=RuntimeError('SSH removal failed')):
                module.finish(report, local, '/tmp/owned-remote', Namespace(ssh_host='unused', output=output))
            value = json.loads(output.read_text())
            self.assertEqual(value['status'], 'FAIL')
            self.assertEqual(value['retainedRemoteArtifacts'], '/tmp/owned-remote')
            self.assertEqual(value['privateArtifacts'], str(local))
            self.assertEqual(output.stat().st_mode & 0o777, 0o600)

class BuildLifecycle(unittest.TestCase):
    def test_noisy_build_parent_child_timeout_is_reaped(self):
        import subprocess
        with tempfile.TemporaryDirectory() as root:
            tmp = pathlib.Path(root); child = tmp / 'compiler.pid'
            # More than a pipe buffer proves managed build drains stdout while
            # retaining a live compiler descendant until the bounded timeout.
            program = "import subprocess,sys,pathlib,time;p=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)']);pathlib.Path(sys.argv[1]).write_text(str(p.pid));sys.stdout.write('x'*1048576);sys.stdout.flush();print('output-drained',flush=True);time.sleep(60)"
            with self.assertRaises(subprocess.TimeoutExpired):
                module.run_build([sys.executable, '-u', '-c', program, str(child)], tmp, timeout=1)
            self.assertIn(b'output-drained', (tmp / 'build.log').read_bytes())
            self.assertTrue(json.loads((tmp / 'cleanup.json').read_text())['absent'])
            self.assertEqual(module.shared.live_processes([int(child.read_text())]), [])

class RemoteSourceCopy(unittest.TestCase):
    def test_missing_remote_git_does_not_bypass_required_input_identity(self):
        from unittest.mock import patch
        import subprocess
        with patch.object(module.shared, 'ssh', side_effect=subprocess.CalledProcessError(128, ['git'])):
            self.assertEqual(module.remote_head('host', '/owned/source'), 'unavailable-source-copy')
        with patch.object(module.shared, 'ssh', side_effect=subprocess.CalledProcessError(255, ['ssh'])):
            with self.assertRaises(subprocess.CalledProcessError): module.remote_head('host', '/owned/source')
        # The fallback supplies only an optional provenance label. Existing
        # verify_build still rejects changed inputs before remote setup.
        with tempfile.TemporaryDirectory() as root:
            manifest = pathlib.Path(root) / 'build.json'
            manifest.write_text(json.dumps({'inputs': {'source': 'reviewed'}}))
            with patch.object(module, 'build_inputs', return_value={'source': 'changed'}):
                with self.assertRaisesRegex(ValueError, 'stale Swift'): module.verify_build(manifest)
