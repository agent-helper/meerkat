#!/usr/bin/env python3
"""Opt-in macOS Apple SDK -> isolated Linux MOBILE Host, private LAN direct.
No firewall/trust/service changes. Build Swift tests first; no Rust rebuild here.
"""
from report_privacy import public_report

import argparse
import hashlib
import json
import os
import pathlib
import select
import shlex
import signal
import shutil
import subprocess
import tempfile
import time

import cross_host as shared
from cross_host_faults import Process, local_reap

ROOT = shared.ROOT
PHASES = ['authenticated-mobile-control', 'download-png-sha256', 'upload-png-and-create',
          'successful-approval', 'successful-input', 'saved-credentials-new-controller']


def validate(value):
    if value.get('status') != 'PASS' or value.get('actualPath') != 'Direct' or value.get('serviceProfile') != 'mobile':
        raise ValueError('missing actual Direct MOBILE evidence')
    phases = value.get('phases', [])
    if [p.get('phase') for p in phases] != PHASES or any(not p.get('actualPath', '').startswith('Direct(') for p in phases):
        raise ValueError('missing phase route evidence')
    size = value.get('payloadBytes', {})
    if not 65538 <= size.get('download', 0) <= 512000 or size.get('upload') != size.get('download'):
        raise ValueError('illegal photo evidence')
    if len(value.get('sha256', '')) != 64:
        raise ValueError('missing hash')


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def build_inputs():
    paths = list((ROOT / 'ios/MeerkatKit/Sources').rglob('*.swift')) + list((ROOT / 'ios/MeerkatKit/Tests').rglob('*.swift'))
    paths += [ROOT / p for p in ['ios/MeerkatKit/Package.swift', 'ios/MeerkatKit/Package.resolved', 'tools/apple-iroh/Package.swift', 'tools/apple-iroh/versions.json', 'tools/apple-iroh/Artifacts/build-manifest.json', 'tools/apple-iroh/Artifacts/Swift/MeerkatIroh/iroh_ffi.swift', 'tools/apple-iroh/Artifacts/Iroh.xcframework/macos-arm64/libiroh_ffi.a']]
    return {str(p.relative_to(ROOT)): digest(p) for p in sorted(paths)}


def prepare_build(manifest):
    before = build_inputs()
    root = pathlib.Path(tempfile.mkdtemp(prefix='meerkat-apple-build-'))
    os.chmod(root, 0o700)
    command = ['env', 'CLANG_MODULE_CACHE_PATH=/private/tmp/meerkat-apple-module-cache', 'SWIFTPM_MODULECACHE_OVERRIDE=/private/tmp/meerkat-apple-module-cache', 'swift', 'build', '--build-tests', '--disable-sandbox', '--package-path', str(ROOT / 'ios/MeerkatKit')]
    try:
        run_build(command, root, timeout=180)
    except BaseException:
        # Private logs and cleanup proof survive failed/interrupted preparation.
        raise
    else:
        shutil.rmtree(root)
    if build_inputs() != before: raise ValueError('inputs changed during build')
    executable = (ROOT / 'ios/MeerkatKit/.build/debug/MeerkatKitTests.xctest/Contents/MacOS/MeerkatKitTests').resolve(strict=True)
    shared.private_write(manifest, json.dumps({'inputs': before, 'executable': str(executable), 'executableSHA256': digest(executable)}, indent=2).encode())


def verify_build(manifest):
    frozen = json.loads(manifest.read_text())
    if frozen['inputs'] != build_inputs(): raise ValueError('stale Swift/FFI build inputs')
    executable = pathlib.Path(frozen['executable'])
    expected = (ROOT / 'ios/MeerkatKit/.build/debug/MeerkatKitTests.xctest/Contents/MacOS/MeerkatKitTests').resolve(strict=True)
    if executable != expected or digest(executable) != frozen['executableSHA256']:
        raise ValueError('stale XCTest executable')
    return frozen


class SwiftProcess(Process):
    """Pin individual members of our new process group even after owner exit.

    Popen starts a new session. Group census uses that exact owned group ID;
    reused leader PIDs fail closed, and signals still target pinned individuals.
    """
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.pinned = {}

    def snapshot(self):
        if self.proc is None or not self.startup_verified: return
        output = shared.call(['ps', '-axo', 'pid=,ppid=,pgid=,lstart=,stat='], timeout=3).stdout.decode()
        rows = {}
        for line in output.splitlines():
            fields = line.split()
            if len(fields) != 9: raise ValueError('invalid group process census')
            pid, parent, group = map(int, fields[:3])
            rows[pid] = {'pid': pid, 'parent': parent, 'group': group, 'startTime': ' '.join(fields[3:8]), 'state': fields[8]}
        leader = rows.get(self.proc.pid)
        if leader and leader['startTime'] != self.started: raise ValueError('owned group leader PID reused')
        for pid, row in rows.items():
            if row['group'] == self.proc.pid:
                previous = self.pinned.get(pid)
                if previous and previous['startTime'] != row['startTime']: raise ValueError('owned member PID reused')
                self.pinned[pid] = row

    def launch(self):
        super().launch()
        self.snapshot()

    def wait_owned(self, timeout, drain=False):
        deadline = time.monotonic() + timeout
        while True:
            if drain:
                # Bound each drain so a noisy compiler cannot starve census/deadline.
                for _ in range(16):
                    if not select.select([self.proc.stdout], [], [], 0)[0]: break
                    chunk = os.read(self.proc.stdout.fileno(), 65536)
                    if not chunk: break
                    self.log.write(chunk)
            self.snapshot()
            if self.proc.poll() is not None:
                self.snapshot()
                return self.proc.returncode
            if time.monotonic() >= deadline: raise subprocess.TimeoutExpired(self.command, timeout)
            time.sleep(.02)

    def stop(self):
        errors = []
        try: self.snapshot()
        except Exception as error: errors.append(type(error).__name__)
        base = super().stop()
        try: pinned = local_reap({'members': list(self.pinned.values())})
        except Exception as error: pinned = {'absent': False}; errors.append(type(error).__name__)
        return {**base, 'pinnedFamily': pinned, 'absent': base.get('absent') is True and pinned.get('absent') is True and not errors, 'trackingErrors': errors}


def run_build(command, root, timeout):
    log_path = root / 'build.log'
    shared.private_write(log_path, b'')
    with log_path.open('ab', buffering=0) as log:
        process = SwiftProcess(command, log, root, kind='host')
        try:
            process.launch()
            if process.wait_owned(timeout, drain=True):
                raise RuntimeError('build failed; private evidence: ' + str(root))
        finally:
            cleanup = process.stop()
            shared.private_write(root / 'cleanup.json', json.dumps(cleanup, indent=2).encode())
            if cleanup.get('absent') is not True:
                raise RuntimeError('build cleanup unverified; private evidence: ' + str(root))


def finish(report, local, remote, args):
    try:
        if remote and report['status'] == 'PASS': report['remoteRootRemoved'] = shared.remove_remote_tree(args.ssh_host, remote)
        if report['status'] == 'PASS':
            local.rmdir(); report['localRootRemoved'] = not local.exists(); report.pop('privateArtifacts', None)
    except Exception as error:
        report['status'] = 'FAIL'; report['finalCleanupError'] = type(error).__name__
    if report['status'] != 'PASS':
        if remote: report['retainedRemoteArtifacts'] = remote
        if local.exists(): report['privateArtifacts'] = str(local)
    shared.private_write(args.output, (json.dumps(public_report(report, args), indent=2) + '\n').encode())


def remote_head(host, remote_root):
    # The authorized Linux fixture tree is a hash-verified source copy, not
    # necessarily a Git checkout. Input/binary equality is still mandatory.
    try:
        return shared.ssh(host, ['git', '-C', remote_root, 'rev-parse', 'HEAD']).stdout.decode().strip()
    except subprocess.CalledProcessError as error:
        if error.returncode == 128: return 'unavailable-source-copy'
        raise


def run(args):
    # Keep unsuccessful evidence in its owner-only directory; never expose invitation in result.
    local = pathlib.Path(tempfile.mkdtemp(prefix='meerkat-apple-linux-'))
    os.chmod(local, 0o700)
    report = {'status': 'FAIL', 'scope': 'Apple SDK on macOS -> Linux MOBILE LAN direct; relay unavailable through existing FFI', 'cases': [], 'privateArtifacts': str(local)}
    remote = None
    try:
        frozen = verify_build(args.build_manifest)
        report['executedBuild'] = frozen
        report['buildManifestSHA256'] = digest(args.build_manifest)
        remote = shared.ssh(args.ssh_host, ['mktemp', '-d', '/tmp/meerkat-apple-linux-XXXXXX']).stdout.decode().strip()
        remote_root = shared.ssh(args.ssh_host, ['pwd']).stdout.decode().strip() + '/meerkat'
        binary = remote_root + '/target/debug/examples/peer-mobile-harness'
        report['provenance'] = {
            'localHEAD': shared.call(['git', 'rev-parse', 'HEAD']).stdout.decode().strip(),
            'remoteHEAD': remote_head(args.ssh_host, remote_root),
            'remoteHarnessSHA256': shared.ssh(args.ssh_host, ['sha256sum', binary]).stdout.decode().split()[0],
            'swift': shared.call(['swift', '--version']).stdout.decode().strip(),
            'ffiVersionsSHA256': digest(ROOT / 'tools/apple-iroh/versions.json'),
            'swiftTestSHA256': digest(ROOT / 'ios/MeerkatKit/Tests/MeerkatKitTests/PeerLinuxInteropTests.swift'),
            'runnerSHA256': digest(pathlib.Path(__file__)),
        }
        preflight_path = ROOT / 'tools/connectivity-validation/results/apple-linux-preflight.json'
        preflight = json.loads(preflight_path.read_text())
        if report['provenance']['remoteHarnessSHA256'] != preflight['linuxMobileHarnessSHA256']:
            raise ValueError('remote fixture differs from reviewed preflight')
        for path, expected in preflight['sourceFiles'].items():
            if digest(ROOT / path) != expected:
                raise ValueError('Rust source changed after preflight')
        report['provenance']['preflightSHA256'] = digest(preflight_path)
        report['provenance']['swiftSourceHashes'] = {str(p.relative_to(ROOT)): digest(p) for p in sorted((ROOT / 'ios/MeerkatKit/Sources').rglob('*.swift'))}
        for path in ['ios/MeerkatKit/Package.swift', 'ios/MeerkatKit/Package.resolved', 'tools/apple-iroh/Artifacts/build-manifest.json', 'tools/apple-iroh/Artifacts/Swift/MeerkatIroh/iroh_ffi.swift', 'tools/apple-iroh/Artifacts/Iroh.xcframework/macos-arm64/libiroh_ffi.a']:
            report['provenance'][path] = digest(ROOT / path)
        for repeat in range(1, args.repeats + 1):
            case = remote + '/case-' + str(repeat)
            shared.ssh(args.ssh_host, ['mkdir', '-m', '700', case])
            local_case = local / ('case-' + str(repeat)); local_case.mkdir(mode=0o700)
            value = {'repeat': repeat, 'status': 'FAIL'}; children = []; logs = []
            try:
                with shared.WorkDeadline(args.deadline_seconds):
                    command = [binary, '--private-output', case + '/host.json', '--profile', 'mobile', '--bind', args.linux_ip + ':' + str(args.port), '--lifetime-seconds', '240']
                    log_path = local_case / 'host.log'; shared.private_write(log_path, b''); log = log_path.open('ab'); logs.append(log)
                    process = Process(command, log, case, remote=True, ssh_host=args.ssh_host, pid_file=case + '/host.pid', kind='host')
                    children.append(process)
                    process.launch()
                    process.line()
                    fixture = shared.ssh(args.ssh_host, ['cat', case + '/host.json']).stdout
                    shared.private_write(local_case / 'fixture.json', fixture)
                    env = dict(os.environ, MEERKAT_APPLE_LINUX_FIXTURE=str(local_case / 'fixture.json'), MEERKAT_APPLE_LINUX_RESULT=str(local_case / 'product.json'), MEERKAT_APPLE_LINUX_BIND=args.mac_ip + ':0', CLANG_MODULE_CACHE_PATH='/private/tmp/meerkat-apple-module-cache', SWIFTPM_MODULECACHE_OVERRIDE='/private/tmp/meerkat-apple-module-cache')
                    swift_log = local_case / 'swift-stderr.log'; shared.private_write(swift_log, b''); log = swift_log.open('ab'); logs.append(log)
                    verify_build(args.build_manifest)
                    command = ['env'] + [key + '=' + env[key] for key in ['MEERKAT_APPLE_LINUX_FIXTURE', 'MEERKAT_APPLE_LINUX_RESULT', 'MEERKAT_APPLE_LINUX_BIND', 'CLANG_MODULE_CACHE_PATH', 'SWIFTPM_MODULECACHE_OVERRIDE']] + ['xcrun', 'xctest', '-XCTest', 'MeerkatKitTests.PeerLinuxInteropTests/testExternalLinuxMobileDirectResourcesMutationsAndSavedCredentials', str(pathlib.Path(frozen['executable']).parents[2])]
                    swift = SwiftProcess(command, log, local_case, kind='host')
                    children.append(swift)
                    swift.launch()
                    swift.wait_owned(timeout=190)
                    shared.private_write(local_case / 'swift.log', swift.proc.stdout.read())
                    if swift.proc.returncode:
                        raise RuntimeError('Swift acceptance failed; private log retained')
                    evidence = json.loads((local_case / 'product.json').read_text()); validate(evidence)
                    value.update(status='PASS', product=evidence)
            except Exception as error:
                value['reason'] = type(error).__name__ + ': ' + str(error)[:160]
            finally:
                # WorkDeadline has been disarmed before any cleanup begins.
                value['cleanup'] = []
                for child in reversed(children):
                    try: value['cleanup'].append(child.stop())
                    except Exception as error: value['cleanup'].append({'absent': False, 'error': type(error).__name__})
                for log in logs: log.close()
                value['cleanupComplete'] = bool(children) and all(item.get('absent') is True for item in value['cleanup'])
                if not value['cleanupComplete']: value['status'] = 'FAIL'
                if value['status'] == 'PASS':
                    value['remoteCaseRemoved'] = shared.remove_remote_tree(args.ssh_host, case)
                    shutil.rmtree(local_case)
                    value['localCaseRemoved'] = not local_case.exists()
            report['cases'].append(value)
            if value['status'] != 'PASS': break
        report['status'] = 'PASS' if len(report['cases']) == args.repeats and all(v['status'] == 'PASS' for v in report['cases']) else 'FAIL'
    except Exception as error:
        report['reason'] = type(error).__name__ + ': ' + str(error)[:160]
    finally:
        finish(report, local, remote, args)
    return 0 if report['status'] == 'PASS' else 2


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ssh-host')
    parser.add_argument('--mac-ip')
    parser.add_argument('--linux-ip')
    parser.add_argument('--port', type=int, default=47616)
    parser.add_argument('--repeats', type=int, choices=range(1, 4), default=3)
    parser.add_argument('--deadline-seconds', type=int, default=220)
    parser.add_argument('--output', type=pathlib.Path)
    parser.add_argument('--build-manifest', type=pathlib.Path, required=True)
    parser.add_argument('--prepare-build', action='store_true')
    args = parser.parse_args()
    if args.prepare_build:
        prepare_build(args.build_manifest)
    else:
        if not all((args.ssh_host, args.mac_ip, args.linux_ip, args.output)):
            parser.error('--ssh-host, --mac-ip, --linux-ip and --output are required for acceptance')
        raise SystemExit(run(args))
