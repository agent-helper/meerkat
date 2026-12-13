import argparse
import json
import pathlib
import tempfile
import unittest
from browser_product import run


class EarlyFailure(unittest.TestCase):
    # Removing finally registration before setup would leak the adapter's case
    # if CA-copy/setup fails before Host exports any invitation.
    def test_adapter_setup_failure_cleans_real_case_and_writes_blocked_evidence(self):
        class Adapter:
            def setup(self, tmp, start):
                self.case=tmp/'owned-remote-style-case'
                self.case.mkdir()
                (self.case/'private').write_text('not an invitation')
                raise RuntimeError('CA-copy fixture failure')
            def cleanup(self, result):
                __import__('shutil').rmtree(self.case)
                result['remoteCaseRemoved']=not self.case.exists()
        with tempfile.TemporaryDirectory() as root:
            output=pathlib.Path(root)/'result.json'
            self.assertEqual(run(argparse.Namespace(browser='chrome',output=str(output)), adapter=Adapter()),2)
            value=json.loads(output.read_text())
            self.assertEqual(value['status'],'BLOCKED')
            self.assertTrue(value['remoteCaseRemoved'])
            self.assertIn('CA-copy fixture failure',value['reason'])


class RemoteCleanup(unittest.TestCase):
    @unittest.skipUnless(__import__('os').environ.get('MEERKAT_BROWSER_LINUX_TEST_SSH'),'explicit authorized SSH required')
    def test_pre_export_failure_removes_case_and_independent_descendant(self):
        import subprocess
        from browser_linux_product import LinuxFixture,remote
        adapter=LinuxFixture(__import__('os').environ['MEERKAT_BROWSER_LINUX_TEST_SSH'],'192.168.50.10')
        adapter.case=remote.ssh(adapter.ssh_host,['mktemp','-d','/tmp/meerkat-browser-linux-regression-XXXXXX']).stdout.decode().strip()
        program="import tempfile,pathlib,subprocess,sys,time,json;config=pathlib.Path(tempfile.mkdtemp(prefix='fixture-'));(config/'private').write_text('private');child=subprocess.Popen([sys.executable,'-c','import time;time.sleep(90)'],start_new_session=True);print(json.dumps(dict(config=str(config),child=child.pid)),flush=True);time.sleep(90)"
        proc=subprocess.Popen(adapter.host_command(['/usr/bin/python3','-u','-c',program,adapter.case+'/host.json']),stdout=subprocess.PIPE)
        try:
            value=json.loads(proc.stdout.readline())
            self.assertTrue(pathlib.PurePosixPath(value['config']).is_relative_to(adapter.case))
            remote.ssh(adapter.ssh_host,['test','!','-e',adapter.case+'/host.json'])
            adapter.fixture={'configDir':value['config']}
            evidence={};adapter.cleanup(evidence)
            proc.wait(timeout=5)
            self.assertTrue(evidence['remoteCaseRemoved'])
            self.assertTrue(evidence['remoteFixtureCleanup']['absent'])
            self.assertGreaterEqual(evidence['remoteFixtureCleanup']['terminated'],2)
            live=remote.ssh(adapter.ssh_host,['python3','-c',"import pathlib,sys;p=pathlib.Path('/proc')/sys.argv[1]/'stat';print(p.exists() and p.read_text().rsplit(')',1)[1].split()[0]!='Z')",str(value['child'])]).stdout
            self.assertEqual(live,b'False\n')
        finally:
            proc.wait(timeout=5);proc.stdout.close()

    def test_unverified_owner_never_removes_remote_case_and_reports_failure(self):
        from unittest.mock import patch
        from browser_linux_product import LinuxFixture,remote
        adapter=LinuxFixture('fixture','192.168.50.10');adapter.case='/tmp/owned-fixture'
        evidence={}
        with patch.object(remote,'ssh',side_effect=ValueError('fixture ownership mismatch')),patch.object(remote,'remote_fixture_cleanup',return_value={'absent':False,'ownershipMismatch':True}),patch.object(remote,'remove_remote_tree') as remove,patch.object(remote,'metrics',return_value=[]):
            with self.assertRaises(RuntimeError):adapter.cleanup(evidence)
            self.assertFalse(evidence['remoteCleanupComplete'])
            remove.assert_not_called()

class DefaultLocalSetup(unittest.TestCase):
    @unittest.skipUnless(__import__('os').environ.get('MEERKAT_BROWSER_LOCAL_SETUP_TEST'),'explicit local fixture test required')
    def test_default_local_fixture_still_starts_and_cleans_when_browser_unavailable(self):
        import builtins
        from unittest.mock import patch
        original=builtins.__import__
        def import_without_browser(name,*args,**kwargs):
            if name=='playwright.sync_api':raise ImportError('injected browser unavailable')
            return original(name,*args,**kwargs)
        with tempfile.TemporaryDirectory() as root:
            output=pathlib.Path(root)/'result.json'
            with patch('builtins.__import__',side_effect=import_without_browser):
                self.assertEqual(run(argparse.Namespace(browser='chrome',output=str(output))),2)
            value=json.loads(output.read_text())
            self.assertEqual(value['status'],'BLOCKED')
            self.assertIn('injected browser unavailable',value['reason'])
            self.assertFalse(value.get('cleanupErrors'))
            self.assertEqual(value['secretLogHits'],[])

class ChildPipeCleanup(unittest.TestCase):
    def test_owned_process_pipes_are_closed_after_reap(self):
        import subprocess,sys
        from browser_product import finish_run
        with tempfile.TemporaryDirectory() as root:
            tmp=pathlib.Path(root);log=(tmp/'child.log').open('w+')
            proc=subprocess.Popen([sys.executable,'-c','pass'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=log,text=True)
            proc.wait(timeout=3)
            finish_run({'status':'FAIL'},tmp,[(proc,log)],[],None,tmp/'result.json')
            self.assertTrue(proc.stdin.closed)
            self.assertTrue(proc.stdout.closed)

class RelayCleanupEvidence(unittest.TestCase):
    def test_undrained_production_relay_is_cleanup_failure(self):
        from unittest.mock import patch
        from browser_linux_product import LinuxFixture,remote
        adapter=LinuxFixture('fixture','192.168.50.10');adapter.relay=object()
        evidence={}
        with patch.object(remote,'metrics',return_value=['relayserver_accepts_total 1','relayserver_disconnects_total 0']):
            with self.assertRaises(RuntimeError):adapter.cleanup(evidence)
        self.assertFalse(evidence['remoteCleanupComplete'])

class OverallWorkDeadline(unittest.TestCase):
    def test_expired_overall_work_budget_still_cleans_case_and_persists_failure(self):
        import time,shutil
        from unittest.mock import patch
        import browser_linux_product as module
        with tempfile.TemporaryDirectory() as root:
            owned=pathlib.Path(root)/'remote-style-case'
            class SlowFixture:
                def __init__(self,*_):pass
                def setup(self,tmp,start):
                    owned.mkdir();time.sleep(.15)
                def cleanup(self,result):
                    time.sleep(.03)
                    owned.rmdir();result['remoteCaseRemoved']=True
            args=argparse.Namespace(output=str(pathlib.Path(root)/'results'),repeats=2,browsers=['chrome'],deadline_seconds=.03,ssh_host='fixture',mac_ip='192.168.50.10')
            try:
                with patch.object(module,'LinuxFixture',SlowFixture):self.assertEqual(module.main(args),2)
                matrix=json.loads((pathlib.Path(args.output)/'matrix.json').read_text())
                self.assertEqual(len(matrix['cases']),1)
                self.assertEqual(matrix['status'],'FAIL')
                self.assertTrue(matrix['cases'][0]['remoteCaseRemoved'])
                self.assertFalse(owned.exists())
            finally:
                if owned.exists():shutil.rmtree(owned)

class GracefulParentExit(unittest.TestCase):
    @unittest.skipUnless(__import__('os').environ.get('MEERKAT_BROWSER_LINUX_TEST_SSH'),'explicit authorized SSH required')
    def test_live_host_parent_exit_still_reaps_independent_session_descendant(self):
        import os,subprocess
        from browser_linux_product import LinuxFixture,remote,snapshot_owned_family,reap_owned_family
        import inspect
        adapter=LinuxFixture(os.environ['MEERKAT_BROWSER_LINUX_TEST_SSH'],'192.168.50.10')
        adapter.case=remote.ssh(adapter.ssh_host,['mktemp','-d','/tmp/meerkat-browser-linux-graceful-XXXXXX']).stdout.decode().strip()
        program="import tempfile,pathlib,subprocess,sys,json;p=pathlib.Path(tempfile.mkdtemp());child=subprocess.Popen([sys.executable,'-c','import time;time.sleep(90)'],start_new_session=True);print(json.dumps(dict(config=str(p),child=child.pid)),flush=True);sys.stdin.readline()"
        proc=subprocess.Popen(adapter.host_command(['/usr/bin/python3','-u','-c',program,adapter.case+'/host.json']),stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
        adapter.host=proc
        value=json.loads(proc.stdout.readline());adapter.fixture={'configDir':value['config']}
        source=inspect.getsource(snapshot_owned_family)+'\nimport json,sys;print(json.dumps(snapshot_owned_family(sys.argv[1],sys.argv[2])))'
        owned_snapshot=json.loads(remote.ssh(adapter.ssh_host,['python3','-c',source,adapter.case+'/host.pid',adapter.case+'/host.json']).stdout)
        try:
            evidence={};adapter.cleanup(evidence)
            self.assertEqual(proc.poll(),0)
            live=remote.ssh(adapter.ssh_host,['python3','-c',"import pathlib,sys;p=pathlib.Path('/proc')/sys.argv[1]/'stat';print(p.exists() and p.read_text().rsplit(')',1)[1].split()[0]!='Z')",str(value['child'])]).stdout
            self.assertEqual(live,b'False\n')
            self.assertTrue(evidence['remoteCaseRemoved'])
            self.assertTrue(evidence['remoteCleanupComplete'])
        finally:
            source=inspect.getsource(reap_owned_family)+'\nimport json,sys;print(json.dumps(reap_owned_family(json.load(sys.stdin))))'
            reaped=json.loads(remote.ssh(adapter.ssh_host,['python3','-c',source],input=json.dumps(owned_snapshot).encode()).stdout)
            if not reaped.get('absent'):raise RuntimeError('test fixture identity could not be verified during final cleanup')
            remote.remove_remote_tree(adapter.ssh_host,adapter.case)
            proc.wait(timeout=5);proc.stdin.close();proc.stdout.close()


class DisappearingLinuxProcess(unittest.TestCase):
    def test_proc_stat_esrch_during_exit_counts_as_gone_without_signalling(self):
        from unittest.mock import patch
        from browser_linux_product import reap_owned_family
        # Real SSH reproduced ESRCH while reading a proc file opened just before
        # exit; patch only that external read to make the race deterministic.
        with patch.object(pathlib.Path,'read_text',side_effect=ProcessLookupError(3,'No such process')):
            value=reap_owned_family({'members':[{'pid':12345,'startTime':'1'}]})
        self.assertTrue(value['absent'])
        self.assertEqual(value['terminated'],0)
        self.assertEqual(value['remaining'],0)


class RemoteProcessIdentity(unittest.TestCase):
    def test_same_pid_with_changed_start_time_is_not_signalled_or_confirmed_absent(self):
        from unittest.mock import patch
        from browser_linux_product import reap_owned_family
        stat='12345 (fixture) S '+'0 '*18+'2'
        with patch.object(pathlib.Path,'read_text',return_value=stat),patch('os.kill') as kill:
            value=reap_owned_family({'members':[{'pid':12345,'startTime':'1'}]})
        kill.assert_not_called()
        self.assertFalse(value['absent'])
        self.assertTrue(value['ownershipMismatch'])

    def test_proc_permission_error_remains_failure(self):
        from unittest.mock import patch
        from browser_linux_product import reap_owned_family
        with patch.object(pathlib.Path,'read_text',side_effect=PermissionError(13,'permission denied')):
            with self.assertRaises(PermissionError):reap_owned_family({'members':[{'pid':12345,'startTime':'1'}]})

    def test_owner_cmdline_esrch_counts_as_gone(self):
        from unittest.mock import patch
        from browser_linux_product import snapshot_owned_family
        with tempfile.TemporaryDirectory() as root:
            pid=pathlib.Path(root)/'host.pid';pid.write_text('12345')
            with patch.object(pathlib.Path,'read_bytes',side_effect=ProcessLookupError(3,'No such process')):
                value=snapshot_owned_family(str(pid),'fixture-token')
        self.assertTrue(value['absent'])
        self.assertEqual(value['members'],[])


class MissingPidOwnershipGuard(unittest.TestCase):
    def test_live_ssh_without_pid_export_fails_cleanup_and_preserves_owned_case(self):
        import subprocess,sys
        from unittest.mock import patch
        from browser_linux_product import LinuxFixture,remote
        with tempfile.TemporaryDirectory() as root:
            case=pathlib.Path(root)/'owned';case.mkdir()
            proc=subprocess.Popen([sys.executable,'-u','-c',"import sys;print('ready',flush=True);sys.stdin.readline()"],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
            self.assertEqual(proc.stdout.readline(),'ready\n')
            adapter=LinuxFixture('fixture','192.168.50.10');adapter.case=str(case);adapter.host=proc
            evidence={}
            absent={'absent':True,'pidFileMissing':True,'members':[]}
            try:
                response=subprocess.CompletedProcess([],0,stdout=json.dumps(absent).encode(),stderr=b'')
                with patch.object(remote,'ssh',return_value=response),patch.object(remote,'remote_fixture_cleanup',return_value=absent),patch.object(remote,'remove_remote_tree') as remove:
                    with self.assertRaises(RuntimeError):adapter.cleanup(evidence)
                    remove.assert_not_called()
                self.assertFalse(evidence['remoteCleanupComplete'])
                self.assertFalse(evidence['remoteCaseRemoved'])
                self.assertTrue(case.exists())
                self.assertIsNotNone(proc.poll())
            finally:
                proc.wait(timeout=3);proc.stdin.close();proc.stdout.close()

if __name__=='__main__':unittest.main()
