#!/usr/bin/env python3
"""Opt-in real SDK wrong business identity acceptance; private Mac→Linux relay only."""
from report_privacy import public_report

import argparse
import base64
import hashlib
import json
import os
import pathlib
import shutil
import time

import cross_host as common
import cross_host_faults as faults

ROOT = common.ROOT
CLIENT = 'crates/meerkat-host/examples/peer-cross-host-client.rs'
OWNED = [CLIENT, 'tools/connectivity-validation/cross_host_wrong_peer.py',
         'tools/connectivity-validation/tests/test_cross_host_wrong_peer.py']


def validate_result(value):
    common.validate_result(value, 'relay')
    wrong = value.get('wrongPeer', {})
    if wrong.get('error') != 'Unauthorized' or wrong.get('message') != 'peer identity proof rejected':
        raise ValueError('missing exact SDK identity refusal')
    if not wrong.get('actualPath', '').startswith('Relay('):
        raise ValueError('wrong-peer attempt did not use relay')
    for name in ('bindingSignatureValid', 'sameEndpointID', 'differentBusinessKey',
                 'differentHostID', 'sameInvitationPositiveControl'):
        if wrong.get(name) is not True:
            raise ValueError('missing independently signed binding/positive control')
    if not wrong.get('beforePairProof', '').startswith('source-traced:'):
        raise ValueError('missing explicit proof boundary')
    if 'invalidInvitationRejected' in value or 'reusedInvitationRejected' in value:
        raise ValueError('wrong-peer mode must not claim skipped replay')


class Case(faults.Case):
    def __init__(self, args, repeat):
        super().__init__(args, 'mac-client-linux-relay', repeat)
        self.value.update(scope='wrong business identity at same actual network endpoint',
                          siblingRoute=None, relaySiblingSharesInfrastructure=None)

    def run(self):
        self.remote_case = common.ssh(self.args.ssh_host, ['mktemp', '-d', '/tmp/meerkat-wrong-peer-XXXXXX']).stdout.decode().strip()
        self.remote_root = common.ssh(self.args.ssh_host, ['pwd']).stdout.decode().strip() + '/meerkat'
        common.private_write(self.tmp/'key.pem', b'')
        common.call(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', str(self.tmp/'key.pem'), '-out', str(self.tmp/'cert.pem'), '-days', '1', '-subj', '/CN=meerkat-wrong-peer', '-addext', 'subjectAltName=IP:'+self.args.mac_ip, '-addext', 'basicConstraints=critical,CA:FALSE'])
        os.chmod(self.tmp/'key.pem', 0o600)
        common.call(['openssl', 'x509', '-in', str(self.tmp/'cert.pem'), '-outform', 'DER', '-out', str(self.tmp/'cert.der')])
        self.transfer((self.tmp/'cert.der').read_bytes(), 'cert.der', True)
        self.relay_url = 'https://'+self.args.mac_ip+':19055/'
        (self.tmp/'admission.toml').write_text('endpoint_ids = []\n')
        (self.tmp/'relay.toml').write_text(f'https_bind_addr = "{self.args.mac_ip}:19055"\ncertificate = "cert.pem"\nprivate_key = "key.pem"\nadmission_file = "admission.toml"\nmax_connections = 32\nreload_interval_ms = 50\nclient_rx_bytes_per_second = 8388608\nmetrics_addr = "127.0.0.1:19056"\n')
        self.start_relay()
        output = self.remote_case+'/host.json'
        host = self.start([self.remote_root+'/target/debug/examples/peer-mobile-harness', '--private-output', output, '--profile', 'desktop', '--bind', '127.0.0.1:0', '--relay', self.relay_url, '--relay-ca-der', self.remote_case+'/cert.der', '--lifetime-seconds', '240'], 'host', True, 'host')
        host.line()
        data = self.read(output, True)
        fixture = json.loads(data)
        if any(a['host'] not in ('127.0.0.1', '::1') for a in fixture['pairing']['addresses']):
            raise ValueError('Host direct candidates must be loopback')
        key = self.transfer(os.urandom(32), 'client.key', False)
        binary = str(ROOT/'target/debug/examples/peer-cross-host-client')
        client_id = json.loads(common.call([binary, 'key-id', key]).stdout)['endpointID']
        host_id = base64.urlsafe_b64decode(fixture['pairing']['binding']['endpointId']+'=').hex()
        (self.tmp/'admission.toml').write_text('endpoint_ids = '+json.dumps([host_id, client_id])+'\n')
        time.sleep(.2)
        client_fixture = self.transfer(data, 'client-fixture.json', False)
        client = self.start([binary, '--wrong-peer', '--fixture', client_fixture, '--path', 'relay', '--key', key, '--bind', '127.0.0.1:0', '--ca', str(self.tmp/'cert.der')], 'client')
        evidence = json.loads(client.line(150))
        if client.proc.wait(timeout=10) != 0:
            raise RuntimeError('client failed after evidence')
        validate_result(evidence)
        self.value.update(client=evidence, hostDirectCandidates=fixture['pairing']['addresses'], phaseComplete=True)

    def cleanup(self):
        # Strict Process snapshots PID/startTime families before graceful stop.
        for proc in reversed(self.children):
            try:
                self.value['cleanup'].append(proc.stop())
            except Exception as error:
                self.value['cleanup'].append({'absent': False, 'error': type(error).__name__})
        for log in self.logs:
            log.close()
        self.value['logSHA256'] = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in self.tmp.glob('*.log')}
        passed = faults.case_passed(self.value)
        self.value['retainedCase'] = not passed
        if passed:
            if self.remote_case:
                common.remove_remote_tree(self.args.ssh_host, self.remote_case)
            shutil.rmtree(self.tmp)
            self.value.update(localCaseRemoved=not self.tmp.exists(), remoteCaseRemoved=True, status='PASS')
        else:
            self.value.update(retainedLocalCase=str(self.tmp), retainedRemoteCase=self.remote_case)


def provenance(args):
    files = common.source_paths()
    local = {p: hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in files if p != CLIENT}
    source = 'import sys,pathlib,json,hashlib;r=pathlib.Path.home()/"meerkat";print(json.dumps({p:hashlib.sha256((r/p).read_bytes()).hexdigest() for p in json.load(sys.stdin)}))'
    remote = json.loads(common.ssh(args.ssh_host, ['python3', '-c', source], input=json.dumps(list(local)).encode()).stdout)
    if local != remote:
        raise ValueError('unchanged Linux Host source inputs differ; no automatic overlay')
    remote_root = common.ssh(args.ssh_host, ['pwd']).stdout.decode().strip()+'/meerkat'
    host_binary = 'target/debug/examples/peer-mobile-harness'
    return {'sourceRevision': common.call(['git', 'rev-parse', 'HEAD'], cwd=ROOT).stdout.decode().strip(),
            'ownedSourceSHA256': {p: hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in OWNED},
            'unchangedCrossMachineSourceSHA256': local,
            'linuxHostBinarySHA256': common.ssh(args.ssh_host, ['sha256sum', remote_root+'/'+host_binary]).stdout.decode().split()[0],
            'macBinarySHA256': {p: hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in ['target/debug/examples/peer-cross-host-client', 'target/debug/meerkat-connectivity-server']},
            'note': 'Client example changed only on Mac; Linux Host unchanged, not rebuilt. Pre-PairProof statement is SDK source trace, not wire counters.'}


def main(args):
    result = {'status': 'FAIL', 'gate': 'G3_BLOCKED', 'provenance': provenance(args), 'cases': []}
    for repeat in range(1, args.repeats+1):
        case = Case(args, repeat)
        try:
            with common.WorkDeadline(args.case_deadline):
                case.run()
        except Exception as error:
            case.value['reason'] = type(error).__name__  # private stderr/fixture never exported
        finally:
            try:
                case.cleanup()
            except Exception as error:
                case.value.update(status='FAIL', cleanupError=type(error).__name__, retainedLocalCase=str(case.tmp), retainedRemoteCase=case.remote_case)
        result['cases'].append(case.value)
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(public_report(result, args), indent=2)+'\n')
        print(json.dumps({k: case.value.get(k) for k in ('repeat', 'status', 'reason')}), flush=True)
        if case.value['status'] != 'PASS':
            return 2
    result['status'] = 'PASS'
    args.output.write_text(json.dumps(public_report(result, args), indent=2)+'\n')
    return 0


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--ssh-host', required=True)
    parser.add_argument('--mac-ip', required=True)
    parser.add_argument('--repeats', type=int, choices=range(1, 4), default=3)
    parser.add_argument('--case-deadline', type=int, default=240)
    parser.add_argument('--output', type=pathlib.Path, required=True)
    raise SystemExit(main(parser.parse_args()))
