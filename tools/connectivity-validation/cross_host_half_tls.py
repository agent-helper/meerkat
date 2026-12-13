#!/usr/bin/env python3
"""Opt-in real SDK incomplete TLS isolation acceptance; private Mac→Linux relay only."""
from report_privacy import public_report

import argparse
import base64
import hashlib
import json
import os
import pathlib
import shutil
import time
import socket

import cross_host as common
import cross_host_faults as faults
import cross_host_wrong_peer as shared_wrong

ROOT = common.ROOT
CLIENT = 'crates/meerkat-host/examples/peer-cross-host-client.rs'
OWNED = [CLIENT, 'tools/connectivity-validation/cross_host_half_tls.py',
         'tools/connectivity-validation/tests/test_cross_host_half_tls.py']


PARTIAL_RECORD = b'\x16\x03\x01\x00\x80\x01\x00\x00'
COUNT = 8


def verify_pending(sockets, target):
    if len(sockets) != COUNT: raise ValueError('all eight sockets required')
    for stream in sockets:
        if stream.getpeername() != target: raise ValueError('different listener')
        stream.setblocking(False)
        try:
            data = stream.recv(1, socket.MSG_PEEK)
        except BlockingIOError:
            continue
        raise ValueError('incomplete TLS socket received data or EOF')


def validate_result(value):
    common.validate_result(value['client'], 'relay')
    if value.get('heldBeforeResume') != COUNT or value.get('heldAfterBusiness') != COUNT:
        raise ValueError('missing live socket window')
    if value.get('partialRecordHex') != PARTIAL_RECORD.hex(): raise ValueError('wrong incomplete TLS record')
    if value.get('freshProbe') != {'outcome':'accepted','tlsVerified':True}: raise ValueError('fresh relay probe failed')



class Case(shared_wrong.Case):
    def __init__(self, args, repeat):
        super().__init__(args, repeat)
        self.value.update(scope='eight incomplete TLS handshakes during product business',
                          siblingRoute=None, relaySiblingSharesInfrastructure=None)

    def run(self):
        self.remote_case = common.ssh(self.args.ssh_host, ['mktemp', '-d', '/tmp/meerkat-half-tls-XXXXXX']).stdout.decode().strip()
        self.remote_root = common.ssh(self.args.ssh_host, ['pwd']).stdout.decode().strip() + '/meerkat'
        common.private_write(self.tmp/'key.pem', b'')
        common.call(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', str(self.tmp/'key.pem'), '-out', str(self.tmp/'cert.pem'), '-days', '1', '-subj', '/CN=meerkat-half-tls', '-addext', 'subjectAltName=IP:'+self.args.mac_ip, '-addext', 'basicConstraints=critical,CA:FALSE'])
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
        probe_key = self.transfer(os.urandom(32), 'probe.key', False)
        probe_id = json.loads(common.call([binary, 'key-id', probe_key]).stdout)['endpointID']
        (self.tmp/'admission.toml').write_text('endpoint_ids = '+json.dumps([host_id, client_id, probe_id])+'\n')
        time.sleep(.2)
        client_fixture = self.transfer(data, 'client-fixture.json', False)
        client = self.start([binary, '--capacity-checkpoint', '--fixture', client_fixture, '--path', 'relay', '--key', key, '--bind', '127.0.0.1:0', '--ca', str(self.tmp/'cert.der')], 'client')
        checkpoint = json.loads(client.line(40))
        if checkpoint.get('checkpoint') != 'authenticated-capacity' or not checkpoint.get('actualPath', '').startswith('Relay('):
            raise ValueError('missing real authenticated Relay checkpoint')
        sockets = []
        target = (self.args.mac_ip, 19055)
        try:
            for _ in range(COUNT):
                stream = socket.create_connection(target, timeout=3)
                sockets.append(stream)
                stream.sendall(PARTIAL_RECORD)
            verify_pending(sockets, target)
            self.value.update(heldBeforeResume=len(sockets), partialRecordHex=PARTIAL_RECORD.hex(), listener=list(target))
            client.send('resume')
            evidence = json.loads(client.line(150))
            if client.proc.wait(timeout=10) != 0: raise RuntimeError('client failed after evidence')
            verify_pending(sockets, target)
            self.value['heldAfterBusiness'] = len(sockets)
        finally:
            for stream in sockets: stream.close()
            self.value['rawSocketsClosed'] = all(stream.fileno() == -1 for stream in sockets)
        self.value['freshProbe'] = json.loads(common.call([binary, 'relay-admission', self.relay_url, str(self.tmp/'cert.der'), probe_key]).stdout)
        self.value['client'] = evidence
        validate_result(self.value)
        self.value.update(client=evidence, hostDirectCandidates=fixture['pairing']['addresses'], phaseComplete=True)


def provenance(args):
    value = shared_wrong.provenance(args)
    value['ownedSourceSHA256'] = {p: hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in OWNED}
    value['note'] = 'Existing compiled Mac checkpoint client and unchanged Linux Host; eight incomplete TLS records held across real product work. No timeout/limit/RSS claim.'
    return value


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
