import importlib.util
import pathlib
import sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import tempfile
import unittest
SPEC=importlib.util.spec_from_file_location('cross_host',pathlib.Path(__file__).parents[1]/'cross_host.py')
module=importlib.util.module_from_spec(SPEC);SPEC.loader.exec_module(module)
class Boundaries(unittest.TestCase):
    def test_preflight_includes_current_relay_and_patched_transport(self):
        paths = module.source_paths()
        self.assertIn('connectivity-server/Cargo.toml', paths)
        self.assertIn('vendor/iroh/src/lib.rs', paths)
        self.assertIn('Cargo.lock', paths)
        self.assertTrue(all((module.ROOT / path).is_file() for path in paths))


    def test_refuses_wrong_route_and_missing_traffic_phases(self):
        valid={'status':'PASS','actualPath':'Direct','phases':[{'phase':p,'actualPath':'Direct(192.168.50.20:1234)'} for p in module.PHASES],'payloadBytes':{'download':270388,'range':65537,'upload':270388}}
        module.validate_result(valid,'direct')
        with self.assertRaises(ValueError):module.validate_result(valid,'relay')
        valid['phases'].pop()
        with self.assertRaises(ValueError):module.validate_result(valid,'direct')
    def test_secret_artifacts_are_owner_only_and_existing_files_are_not_replaced(self):
        with tempfile.TemporaryDirectory() as root:
            path=pathlib.Path(root)/'secret'
            module.private_write(path,b'private')
            self.assertEqual(path.stat().st_mode&0o777,0o600)
            with self.assertRaises(FileExistsError):module.private_write(path,b'replaced')

class Cleanup(unittest.TestCase):
    def test_failure_cleanup_stops_remote_style_owner_and_child_and_removes_config(self):
        import subprocess,sys,time
        with tempfile.TemporaryDirectory() as root:
            config=pathlib.Path(root)/'config';config.mkdir()
            child=pathlib.Path(root)/'child.pid'
            program="import subprocess,sys,pathlib; p=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)']);pathlib.Path(sys.argv[1]).write_text(str(p.pid));print('ready',flush=True);sys.stdin.readline();p.terminate();p.wait();pathlib.Path(sys.argv[2]).rmdir()"
            proc=subprocess.Popen([sys.executable,'-u','-c',program,str(child),str(config)],stdin=subprocess.PIPE,stdout=subprocess.PIPE)
            self.assertEqual(proc.stdout.readline(),b'ready\n')
            self.assertEqual(module.stop(proc),0)
            self.assertFalse(config.exists())
            with self.assertRaises(ProcessLookupError):__import__('os').kill(int(child.read_text()),0)
    def test_timeout_cleanup_kills_unresponsive_remote_style_process(self):
        import subprocess,sys,time
        proc=subprocess.Popen([sys.executable,'-u','-c',"import signal,time;signal.signal(signal.SIGTERM,signal.SIG_IGN);print('ready',flush=True);time.sleep(60)"],stdout=subprocess.PIPE)
        self.assertEqual(proc.stdout.readline(),b'ready\n')
        before=time.monotonic()
        self.assertIsNotNone(module.stop(proc,timeout=.1))
        self.assertLess(time.monotonic()-before,2)

class CleanupFailures(unittest.TestCase):
    def test_cleanup_continues_after_first_failure(self):
        from unittest.mock import patch
        first,second=object(),object()
        with patch.object(module,'stop',side_effect=[RuntimeError('first cleanup failed'),0]) as stopped:
            report=module.cleanup_children([second,first])
        self.assertEqual(stopped.call_count,2)
        self.assertFalse(report[0]['ok'])
        self.assertTrue(report[1]['ok'])
    def test_owned_remote_fallback_kills_child_but_never_an_unmatched_pid(self):
        import subprocess,sys,os
        with tempfile.TemporaryDirectory() as root:
            tmp=pathlib.Path(root);token=str(tmp/'host.json')
            proc=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)',token])
            try:
                pid=tmp/'host.pid';pid.write_text(str(proc.pid));entry=tmp/str(proc.pid);entry.mkdir();(entry/'cmdline').write_bytes(b'fixture\0'+token.encode()+b'\0')
                refused=module.terminate_owned_process(str(pid),'unrelated',root,timeout=.1)
                self.assertFalse(refused['absent']);self.assertIsNone(proc.poll())
                accepted=module.terminate_owned_process(str(pid),token,root,timeout=.1)
                proc.wait(timeout=2)
                self.assertTrue(accepted['absent'])
            finally:
                if proc.poll() is None:proc.kill();proc.wait()

class Deadlines(unittest.TestCase):
    def test_deadline_raises_into_cleanup_instead_of_leaving_a_child(self):
        import subprocess,sys,time
        proc=subprocess.Popen([sys.executable,'-u','-c',"import time;print('ready',flush=True);time.sleep(60)"],stdout=subprocess.PIPE)
        self.assertEqual(proc.stdout.readline(),b'ready\n')
        caught=False
        try:
            with module.WorkDeadline(.05):time.sleep(.2)
        except TimeoutError:caught=True
        finally:module.stop(proc,timeout=.1)
        self.assertTrue(caught)
        self.assertIsNotNone(proc.poll())

class SetupFailures(unittest.TestCase):
    def test_relay_setup_and_ca_copy_failures_still_report_and_cleanup(self):
        import argparse,subprocess
        from unittest.mock import patch
        for failure in ['openssl','ca-copy']:
            with self.subTest(failure=failure),tempfile.TemporaryDirectory() as root:
                output=pathlib.Path(root)/'result.json'
                args=argparse.Namespace(repeats=1,directions=['mac-client-linux-host'],paths=['relay'],deadline_seconds=30,ssh_host='test',mac_ip='192.168.50.10',linux_ip='192.168.50.20',linux_host_port=47616,output=output)
                def fake_ssh(_host,command,**_):
                    value=b'/tmp/meerkat-cross-host-fake\n' if command[0]=='mktemp' else b'/home/test\n' if command[0]=='pwd' else b''
                    return subprocess.CompletedProcess(command,0,stdout=value,stderr=b'')
                def fake_call(command,**_):
                    if command[0]=='openssl':
                        if failure=='openssl':raise subprocess.CalledProcessError(1,command,stderr=b'fixture openssl failed')
                        pathlib.Path(command[command.index('-out')+1]).write_bytes(b'certificate')
                        if '-keyout' in command:pathlib.Path(command[command.index('-keyout')+1]).write_bytes(b'private')
                    return subprocess.CompletedProcess(command,0,stdout=b'{"endpointID":"public"}' if 'key-id' in command else b'version',stderr=b'')
                with patch.object(module,'ssh',side_effect=fake_ssh),patch.object(module,'call',side_effect=fake_call),patch.object(module,'metrics',return_value=[]),patch.object(module,'remote_write',side_effect=RuntimeError('CA copy failed')),patch.object(module,'remove_remote_tree',return_value=True),patch.object(module,'remote_fixture_cleanup',return_value={'absent':True}),patch.object(module.subprocess,'Popen') as popen:
                    popen.return_value.poll.return_value=0
                    self.assertEqual(module.run(args),2)
                result=__import__('json').loads(output.read_text())
                self.assertEqual(len(result['cases']),1)
                self.assertTrue(result['cases'][0]['cleanupComplete'])
                self.assertTrue(result['remoteTemporaryRootRemoved'])
    def test_forced_kill_before_export_stops_child_and_keeps_config_under_owned_case(self):
        import subprocess,sys,os,json
        with tempfile.TemporaryDirectory() as root:
            case=pathlib.Path(root)/'case';case.mkdir();log=(pathlib.Path(root)/'log').open('wb')
            program="import tempfile,pathlib,subprocess,sys,time,json;p=pathlib.Path(tempfile.mkdtemp(prefix='fixture-'));(p/'secret').write_text('private');child=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)'],start_new_session=True);print(json.dumps(dict(config=str(p),child=child.pid)),flush=True);time.sleep(60)"
            proc=module.start_process([sys.executable,'-u','-c',program],log,case,True)
            try:
                value=json.loads(proc.stdout.readline());self.assertTrue(pathlib.Path(value['config']).is_relative_to(case));self.assertFalse((case/'host.json').exists())
                module.stop(proc,timeout=.1)
                self.assertFalse(module.live_processes([value['child']]))
            finally:
                if proc.poll() is None:proc.kill();proc.wait()
                log.close()
            __import__('shutil').rmtree(case)
            self.assertFalse(pathlib.Path(value['config']).exists())
