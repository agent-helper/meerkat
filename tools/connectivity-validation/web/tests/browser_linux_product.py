#!/usr/bin/env python3
"""Chrome/Firefox Wasm Client → isolated Linux Host, production LAN TLS relay.
SSH exports fixtures and manages exact temporary children, never carries app data.
No remote source sync/build, OS trust, firewall, default Host or service changes.
"""
import argparse
import base64
import hashlib
import json
import os
import pathlib
import shlex
import subprocess
import sys
import time
import urllib.request

import browser_product as browser
sys.path.insert(0,str(browser.ROOT/'tools/connectivity-validation'))
import cross_host as remote


def snapshot_owned_family(pid_file,token):
    """Executed on Linux over trusted SSH before graceful parent shutdown."""
    import pathlib
    root=pathlib.Path('/proc')
    try:pid=int(pathlib.Path(pid_file).read_text())
    except FileNotFoundError:return {'absent':True,'pidFileMissing':True,'members':[]}
    if pid<=1:raise ValueError('unsafe fixture PID')
    try:command=(root/str(pid)/'cmdline').read_bytes().split(b'\0')
    except (FileNotFoundError,ProcessLookupError):return {'absent':True,'members':[]}
    if token.encode() not in command:raise ValueError('fixture ownership mismatch')
    family={pid}
    for _ in range(16):
        before=len(family)
        for entry in root.iterdir():
            if entry.name.isdigit():
                try:
                    fields=(entry/'stat').read_text().rsplit(')',1)[1].split()
                    if int(fields[1]) in family:family.add(int(entry.name))
                except (FileNotFoundError,ProcessLookupError):pass
        if len(family)==before:break
    else:raise RuntimeError('fixture family did not stabilize')
    members=[]
    for process in sorted(family):
        try:
            fields=(root/str(process)/'stat').read_text().rsplit(')',1)[1].split()
            members.append({'pid':process,'startTime':fields[19]})
        except (FileNotFoundError,ProcessLookupError):pass
    return {'absent':False,'members':members}


def reap_owned_family(snapshot):
    """Reap recorded descendants after parent exit; never signal a reused PID."""
    import os,pathlib,signal,time
    members=snapshot['members']
    if any(not isinstance(m['pid'],int) or m['pid']<=1 for m in members):raise ValueError('unsafe fixture member PID')
    ownership_mismatches=set()
    def alive(member):
        try:fields=(pathlib.Path('/proc')/str(member['pid'])/'stat').read_text().rsplit(')',1)[1].split()
        except (FileNotFoundError,ProcessLookupError):return False
        if fields[19]!=member['startTime']:
            ownership_mismatches.add(member['pid']);return False
        return fields[0]!='Z'
    terminated=set()
    for number in (signal.SIGTERM,signal.SIGKILL):
        for member in reversed(members):
            if alive(member):
                try:os.kill(member['pid'],number);terminated.add(member['pid'])
                except ProcessLookupError:pass
        until=time.monotonic()+3
        while any(alive(m) for m in members) and time.monotonic()<until:time.sleep(.02)
        if not any(alive(m) for m in members):
            return {'absent':not ownership_mismatches,'ownershipMismatch':bool(ownership_mismatches),'snapshotMembers':len(members),'terminated':len(terminated),'remaining':0}
    return {'absent':False,'snapshotMembers':len(members),'terminated':len(terminated),'remaining':sum(alive(m) for m in members)}


class LinuxFixture:
    def __init__(self, ssh_host, mac_ip):
        self.ssh_host=ssh_host
        self.mac_ip=mac_ip
        self.case=None
        self.host=None
        self.fixture=None
        self.ids=[]
        self.evidence={}

    def admit(self, endpoint):
        if len(endpoint)!=64 or any(c not in '0123456789abcdef' for c in endpoint):
            raise ValueError('invalid public endpoint ID')
        if endpoint not in self.ids:self.ids.append(endpoint)
        (self.tmp/'admission.toml').write_text('endpoint_ids = '+json.dumps(self.ids)+'\n')
        time.sleep(.15)

    def setup(self,tmp,start):
        self.tmp=tmp
        self.case=remote.ssh(self.ssh_host,['mktemp','-d','/tmp/meerkat-browser-linux-XXXXXX']).stdout.decode().strip()
        root=remote.ssh(self.ssh_host,['pwd']).stdout.decode().strip()+'/meerkat'
        self.remote_binary=root+'/target/debug/examples/peer-mobile-harness'
        self.evidence={'checkpoint':'11 Chrome/Firefox real Linux Host via production relay wrapper','scope':'Browser Wasm DESKTOP control and legal resources through LAN TLS relay; no SSH data tunnel','remoteCase':self.case,'sourceRevision':remote.call(['git','rev-parse','HEAD'],cwd=browser.ROOT).stdout.decode().strip(),'versions':{'macOS':remote.call(['sw_vers']).stdout.decode().strip(),'linux':remote.ssh(self.ssh_host,['uname','-srm']).stdout.decode().strip()},'binarySHA256':{'linuxHost':remote.ssh(self.ssh_host,['sha256sum',self.remote_binary]).stdout.decode().split()[0],'macRelay':hashlib.sha256((browser.ROOT/'target/debug/meerkat-connectivity-server').read_bytes()).hexdigest()},'notRerun':['128MiB raw transport oracle','oversized >1MiB model source (Task10b retained)','Safari/Windows/iPhone/WAN; G3 remains BLOCKED']}
        remote.call(['openssl','req','-x509','-newkey','rsa:2048','-nodes','-keyout',str(tmp/'key.pem'),'-out',str(tmp/'cert.pem'),'-days','1','-subj','/CN=meerkat-browser-linux-fixture','-addext','subjectAltName=DNS:localhost,IP:127.0.0.1,IP:'+self.mac_ip,'-addext','basicConstraints=critical,CA:FALSE'])
        os.chmod(tmp/'key.pem',0o600)
        remote.call(['openssl','x509','-in',str(tmp/'cert.pem'),'-outform','DER','-out',str(tmp/'cert.der')])
        self.relay_url='https://'+self.mac_ip+':19055/'
        page_url='https://localhost:19052/peer-validation.html'
        (tmp/'admission.toml').write_text('endpoint_ids = []\n')
        (tmp/'relay.toml').write_text(f'https_bind_addr = "{self.mac_ip}:19055"\ncertificate = "cert.pem"\nprivate_key = "key.pem"\nadmission_file = "admission.toml"\nbrowser_origins = ["https://localhost:19052"]\nmax_connections = 32\nreload_interval_ms = 50\nclient_rx_bytes_per_second = 8388608\nmetrics_addr = "127.0.0.1:19056"\n')
        self.relay=start([str(browser.ROOT/'target/debug/meerkat-connectivity-server'),'--config',str(tmp/'relay.toml')],'relay')
        until=time.monotonic()+10
        while True:
            try:remote.metrics();break
            except OSError:
                if time.monotonic()>until:raise RuntimeError('production relay readiness')
                time.sleep(.1)
        remote.private_write(tmp/'probe.key',os.urandom(32))
        self.evidence['relayAdmissionNegatives']=[]
        for state,content in [('empty','endpoint_ids = []\n'),('invalid','endpoint_ids = [invalid\n')]:
            (tmp/'admission.toml').write_text(content)
            response=remote.call([str(browser.ROOT/'target/debug/examples/peer-cross-host-client'),'relay-admission',self.relay_url,str(tmp/'cert.der'),str(tmp/'probe.key')],timeout=10)
            value=json.loads(response.stdout)
            if value!={'outcome':'server-denied-auth','tlsVerified':True}:raise ValueError('missing typed admission denial')
            counters=remote.metrics()
            if 'relayserver_accepts_total 0' not in counters:raise ValueError('unadmitted relay accepted a client')
            self.evidence['relayAdmissionNegatives'].append({'state':state,**value,'serverReason':'private relay admission denied','metrics':counters})
        (tmp/'admission.toml').write_text('endpoint_ids = []\n')
        start(['python3',str(browser.WEB/'peer_serve.py'),'--cert',str(tmp/'cert.pem'),'--tls-key',str(tmp/'key.pem'),'--relay',self.relay_url],'page')
        until=time.monotonic()+10
        while True:
            try:
                with urllib.request.urlopen(page_url,context=__import__('ssl')._create_unverified_context(),timeout=.5):break
            except OSError:
                if time.monotonic()>until:raise RuntimeError('page readiness')
                time.sleep(.05)
        remote.remote_write(self.ssh_host,self.case+'/cert.der',(tmp/'cert.der').read_bytes())
        command=[self.remote_binary,'--private-output',self.case+'/host.json','--profile','desktop','--bind','127.0.0.1:0','--relay',self.relay_url,'--relay-ca-der',self.case+'/cert.der','--lifetime-seconds','300']
        self.host=start(self.host_command(command),'host',True)
        browser.ready(self.host)
        self.fixture=json.loads(remote.ssh(self.ssh_host,['cat',self.case+'/host.json']).stdout)
        config=self.fixture['configDir']
        if not pathlib.PurePosixPath(config).is_relative_to(self.case):raise ValueError('Host config escaped owned case')
        permissions=remote.ssh(self.ssh_host,['stat','-c','%a',self.case+'/host.json']).stdout.decode().strip()
        if permissions!='600':raise ValueError('invitation export not owner-only')
        self.evidence.update(hostFixtureMode=permissions,hostConfigUnderOwnedCase=True,hostDirectCandidates=self.fixture['pairing'].get('addresses',[]),hostRelays=self.fixture['pairing'].get('relays',[]))
        return self.relay_url,page_url,self.host,self.fixture

    def host_command(self,command):
        wrapper='import os,sys;f=os.open(sys.argv[1],os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600);os.write(f,str(os.getpid()).encode());os.close(f);os.environ["TMPDIR"]=os.path.dirname(sys.argv[1]);os.execv(sys.argv[2],sys.argv[2:])'
        return ['ssh','-o','BatchMode=yes',self.ssh_host,shlex.join(['python3','-c',wrapper,self.case+'/host.pid']+command)]

    def denial_observation(self,endpoint):
        # No invented custom audit: production exposes counters and a generic
        # admission reason. The native typed negatives above establish the gate.
        return {'endpointID':endpoint,'browserConnectionFailed':True,'reasonNotObserved':True,'metrics':remote.metrics()}

    def before_origin_probe(self):
        self.origin_before=remote.metrics()

    def origin_observation(self,endpoint):
        after=remote.metrics()
        def accepts(rows):return next(row for row in rows if row.startswith('relayserver_accepts_total '))
        if accepts(after)!=accepts(self.origin_before):raise ValueError('wrong-Origin relay connection accepted')
        return {'endpointID':endpoint,'origin':'https://127.0.0.1:19052','browserConnectionFailed':True,'acceptsUnchanged':True,'metricsBefore':self.origin_before,'metricsAfter':after,'limitation':'No per-endpoint server reason; successful allowed-Origin product pairing below is the positive control.'}

    def cleanup(self,result):
        import inspect
        errors=[]
        snapshot=None
        if self.case:
            try:
                source=inspect.getsource(snapshot_owned_family)+'\nimport json,sys;print(json.dumps(snapshot_owned_family(sys.argv[1],sys.argv[2])))'
                snapshot=json.loads(remote.ssh(self.ssh_host,['python3','-c',source,self.case+'/host.pid',self.case+'/host.json']).stdout)
                if self.host and snapshot.get('pidFileMissing') and self.host.poll() is None:
                    raise RuntimeError('live SSH fixture has no owned PID export')
                result['remoteFamilySnapshot']=snapshot
            except Exception as error:
                snapshot=None
                errors.append('remote family snapshot '+type(error).__name__)
        if self.host:
            try:
                if self.host.poll() is None:
                    self.host.stdin.write('stop\n');self.host.stdin.flush();self.host.wait(timeout=3)
            except (OSError,subprocess.TimeoutExpired):pass
        if self.case:
            verified_absent=False
            try:
                if snapshot is not None:
                    source=inspect.getsource(reap_owned_family)+'\nimport json,sys;print(json.dumps(reap_owned_family(json.load(sys.stdin))))'
                    value=json.loads(remote.ssh(self.ssh_host,['python3','-c',source],input=json.dumps(snapshot).encode()).stdout)
                    result['remoteFixtureCleanup']=value
                    verified_absent=bool(value.get('absent'))
                else:
                    # Continue exact-owner cleanup after a census error, but
                    # unknown descendants keep cleanup failed and tree retained.
                    result['remoteFixtureCleanup']=remote.remote_fixture_cleanup(self.ssh_host,self.case)
                if not verified_absent:errors.append('remote fixture family not verified absent')
            except Exception as error:errors.append('remote fixture cleanup '+type(error).__name__)
            if self.host:
                try:self.host.wait(timeout=5)
                except subprocess.TimeoutExpired:errors.append('SSH fixture still live after remote reap')
            if self.fixture:
                try:
                    remote.ssh(self.ssh_host,['test','!','-e',self.fixture['configDir']])
                    result['hostConfigRemoved']=True
                except Exception:result['hostConfigRemoved']=False
            if verified_absent:
                try:result['remoteCaseRemoved']=remote.remove_remote_tree(self.ssh_host,self.case)
                except Exception as error:errors.append('remote case removal '+type(error).__name__)
            else:result['remoteCaseRemoved']=False
        if hasattr(self,'relay'):
            try:
                until=time.monotonic()+2
                while True:
                    rows=remote.metrics()
                    counters={row.split()[0]:int(row.split()[1]) for row in rows if len(row.split())==2 and row.split()[0] in ('relayserver_accepts_total','relayserver_disconnects_total')}
                    drained=len(counters)==2 and counters['relayserver_accepts_total']==counters['relayserver_disconnects_total']
                    if drained or time.monotonic()>until:break
                    time.sleep(.05)
                result['relayMetricsAfterHostClose']=rows
                result['relayAdmissionsDrained']=drained
                if not drained:errors.append('relay admissions not drained')
            except Exception as error:errors.append('relay metrics '+type(error).__name__)
        result['remoteCleanupComplete']=not errors
        if errors:raise RuntimeError('; '.join(errors))


def main(args):
    output=pathlib.Path(args.output)
    output.mkdir(parents=True,exist_ok=True)
    result={'scope':'Chrome/Firefox → Linux real product LAN TLS relay','status':'PASS','cases':[]}
    started=time.monotonic()
    exhausted=False
    for repeat in range(1,args.repeats+1):
        for name in args.browsers:
            remaining=args.deadline_seconds-(time.monotonic()-started)
            if remaining<=0:
                result.update(status='FAIL',reason='overall work deadline exceeded')
                exhausted=True
                break
            path=output/f'{name}-{repeat}.json'
            value=argparse.Namespace(browser=name,output=str(path),deadline_seconds=min(300,remaining))
            # Only the case watchdog controls work. It is disarmed before the
            # independently bounded browser/SSH/process cleanup, even when the
            # overall work budget expired. Never restore an expired outer timer.
            browser.run(value,adapter=LinuxFixture(args.ssh_host,args.mac_ip))
            case=json.loads(path.read_text());case['repeat']=repeat
            result['cases'].append(case)
            if case['status']!='PASS':result['status']='FAIL'
            (output/'matrix.json').write_text(json.dumps(result,indent=2)+'\n')
        if exhausted:break
    (output/'matrix.json').write_text(json.dumps(result,indent=2)+'\n')
    print(json.dumps({'status':result['status'],'cases':len(result['cases']),'output':str(output)}))
    return 0 if result['status']=='PASS' else 2

if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--ssh-host',required=True)
    parser.add_argument('--mac-ip',required=True)
    parser.add_argument('--repeats',type=int,default=3,choices=range(1,4))
    parser.add_argument('--browsers',nargs='+',choices=['chrome','firefox'],default=['chrome','firefox'])
    parser.add_argument('--deadline-seconds',type=int,default=1800)
    parser.add_argument('--output',required=True)
    raise SystemExit(main(parser.parse_args()))
