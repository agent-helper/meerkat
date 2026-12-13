import pathlib
import shutil
import sys
import types
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).parents[1]))
import cross_host_wrong_peer as module


def valid():
    return {'status': 'PASS', 'actualPath': 'Relay',
            'phases': [{'phase': p, 'actualPath': 'Relay(https://192.168.50.10:19055/)'} for p in module.common.PHASES],
            'payloadBytes': {'download': 270388, 'upload': 270388, 'range': 65537},
            'wrongPeer': {'error': 'Unauthorized', 'message': 'peer identity proof rejected',
                          'actualPath': 'Relay(https://192.168.50.10:19055/)',
                          'bindingSignatureValid': True, 'sameEndpointID': True,
                          'differentBusinessKey': True, 'differentHostID': True,
                          'sameInvitationPositiveControl': True,
                          'beforePairProof': 'source-traced: SDK challenge validation before proof; no counters'}}


class Evidence(unittest.TestCase):
    def test_accepts_full_evidence(self):
        module.validate_result(valid())

    def test_refuses_transport_timeout_wrong_route_or_missing_positive_control(self):
        for field, value in [('error', 'Connect'), ('message', 'peer authentication timed out'),
                             ('actualPath', 'Direct(127.0.0.1:1)'), ('bindingSignatureValid', False),
                             ('sameEndpointID', False), ('differentBusinessKey', False),
                             ('differentHostID', False), ('sameInvitationPositiveControl', False),
                             ('beforePairProof', 'wire counters prove it')]:
            case = valid()
            case['wrongPeer'][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                module.validate_result(case)

    def test_refuses_skipped_replay_claim_and_missing_resource_traffic(self):
        for field in ('invalidInvitationRejected', 'reusedInvitationRejected'):
            case = valid()
            case[field] = True
            with self.assertRaises(ValueError):
                module.validate_result(case)
        case = valid()
        case['phases'].pop()
        with self.assertRaises(ValueError):
            module.validate_result(case)


class Cleanup(unittest.TestCase):
    def test_failed_case_is_retained_after_verified_process_cleanup(self):
        case = module.Case(types.SimpleNamespace(ssh_host="unused"), 1)
        try:
            process = case.start([sys.executable, '-u', '-c', 'import sys;print("ready",flush=True);sys.stdin.readline()'], 'client')
            process.line()
            case.cleanup()
            self.assertTrue(case.value['cleanup'][0]['absent'])
            self.assertTrue(case.value['retainedCase'])
            self.assertTrue(case.tmp.exists())
            self.assertEqual(case.value['status'], 'FAIL')
        finally:
            for process in case.children:
                if process.proc is not None and process.proc.poll() is None:
                    process.proc.terminate()
                    process.proc.wait(timeout=5)
            for log in case.logs:
                log.close()
            shutil.rmtree(case.tmp)

    def test_success_requires_verified_cleanup_and_removes_case(self):
        case = module.Case(types.SimpleNamespace(ssh_host="unused"), 1)
        try:
            process = case.start([sys.executable, '-u', '-c', 'import sys;print("ready",flush=True);sys.stdin.readline()'], 'client')
            process.line()
            case.value['phaseComplete'] = True
            case.cleanup()
            self.assertEqual(case.value['status'], 'PASS')
            self.assertFalse(case.tmp.exists())
        finally:
            for process in case.children:
                if process.proc is not None and process.proc.poll() is None:
                    process.proc.terminate()
                    process.proc.wait(timeout=5)
            for log in case.logs:
                log.close()
            if case.tmp.exists():
                shutil.rmtree(case.tmp)


if __name__ == '__main__':
    unittest.main()
