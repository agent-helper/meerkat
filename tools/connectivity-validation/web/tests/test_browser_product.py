import base64
import io
import json
import pathlib
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from browser_product import finish_run, invitation_forms, bounded_call


class Child:
    def __init__(self, stdin=False):
        self.stdin = io.StringIO() if stdin else None
        self.signals = []
        self.waits = 0
        self.running = True
    def poll(self): return None if self.running else 0
    def send_signal(self, value): self.signals.append(value)
    def wait(self, timeout=None): self.waits += 1; self.running = False; return 0
    def kill(self): self.running = False


class BrowserRunnerCleanupTests(unittest.TestCase):
    def fixture(self):
        raw = bytes(range(16))
        token = base64.urlsafe_b64encode(raw).decode().rstrip('=')
        pairing = {'invitation':token}
        payload = base64.b32encode(bytes(64)+raw+bytes([34])+b'relay.example.com').decode().rstrip('=')
        return {'pairing':pairing,'pairingLink':'meerkat://pair#'+payload}
    def test_browser_close_failures_still_wait_every_owned_child_and_write_failure(self):
        with tempfile.TemporaryDirectory() as temporary:
            tmp = pathlib.Path(temporary)
            children = [Child(), Child(stdin=True), Child()]
            logs = [io.StringIO() for _ in children]
            calls = []
            def close(name):
                calls.append(name)
                raise RuntimeError(name+' driver disconnected')
            output = tmp/'result.json'
            finish_run({'status':'PASS'},tmp,list(zip(children,logs)),[(name,lambda name=name:close(name)) for name in ('context','browser','playwright')],self.fixture(),output)
            self.assertEqual(calls,['context','browser','playwright'])
            self.assertTrue(all(child.waits for child in children))
            self.assertTrue(all(not child.running for child in children))
            self.assertTrue(all(log.closed for log in logs))
            result = json.loads(output.read_text())
            self.assertEqual(result['status'],'FAIL')
            self.assertEqual(len(result['cleanupErrors']),3)
    def test_secret_hit_is_failed_but_every_durable_diagnostic_is_sanitized(self):
        with tempfile.TemporaryDirectory() as temporary:
            tmp = pathlib.Path(temporary)
            fixture = self.fixture()
            forms = invitation_forms(fixture)
            leaked = '\n'.join(forms)
            (tmp/'host.log').write_text(leaked)
            (tmp/'relay.log').write_text(json.dumps({'event':'diagnostic','detail':leaked})+'\n')
            output = tmp/'result.json'
            result = {'status':'PASS','reason':leaked,'pageErrors':[leaked],'requests':[leaked]}
            def close(): raise RuntimeError(leaked)
            finish_run(result,tmp,[],[('context',close)],fixture,output)
            written = output.read_text()
            result = json.loads(written)
            self.assertEqual(result['status'],'FAIL')
            self.assertEqual(result['secretLogHits'],['host.log','relay.log'])
            self.assertTrue(result['cleanupErrors'])
            for form in forms:
                self.assertNotIn(form,written)
    def test_invalid_secret_metadata_still_reaps_children_without_raw_diagnostics(self):
        with tempfile.TemporaryDirectory() as temporary:
            tmp=pathlib.Path(temporary)
            output=tmp/'result.json'
            child=Child()
            log=io.StringIO()
            finish_run({'status':'PASS','reason':'potential sensitive diagnostic'},tmp,[(child,log)],[],{'pairing':{}},output)
            self.assertGreater(child.waits,0)
            result=json.loads(output.read_text())
            self.assertEqual(result['status'],'FAIL')
            self.assertNotIn('potential sensitive diagnostic',output.read_text())

    def test_invalid_audit_does_not_suppress_the_evidence(self):
        with tempfile.TemporaryDirectory() as temporary:
            tmp=pathlib.Path(temporary)
            (tmp/'relay.log').write_text('{invalid audit\n')
            output=tmp/'result.json'
            finish_run({'status':'PASS'},tmp,[],[],self.fixture(),output)
            result=json.loads(output.read_text())
            self.assertEqual(result['status'],'FAIL')
            self.assertIn('audit',result['cleanupErrors'][-1])

    def test_deadline_runs_finally_and_reaps_a_real_owned_child(self):
        with tempfile.TemporaryDirectory() as temporary:
            tmp=pathlib.Path(temporary)
            log=open(tmp/'child.log','w+')
            child=subprocess.Popen([sys.executable,'-c','import time;time.sleep(30)'],stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=log)
            output=tmp/'result.json'
            timed_out=False
            try:
                try:
                    bounded_call(lambda:time.sleep(1),.02)
                except TimeoutError:
                    timed_out=True
            finally:
                finish_run({'status':'FAIL','reason':'runner deadline'},tmp,[(child,log)],[],self.fixture(),output)
            self.assertTrue(timed_out)
            self.assertIsNotNone(child.poll())
            self.assertTrue(log.closed)
            self.assertEqual(json.loads(output.read_text())['status'],'FAIL')
            self.assertEqual(signal.getitimer(signal.ITIMER_REAL)[0],0)

if __name__ == '__main__': unittest.main()
