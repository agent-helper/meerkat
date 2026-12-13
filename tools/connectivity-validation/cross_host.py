#!/usr/bin/env python3
"""Real macOS/Linux product acceptance over private LAN; no OS/service changes.
Build examples and meerkat-connectivity-server in root target first. SSH is the private
fixture-export channel only: application QUIC/TLS travels directly on the LAN.
"""
from report_privacy import public_report

import argparse
import base64
import hashlib
import json
import os
import pathlib
import select
import shlex
import signal
import subprocess
import tempfile
import time
import urllib.request

ROOT=pathlib.Path(__file__).resolve().parents[2]
PHASES=['service-welcome','business-reads','download-original','download-range','upload-legal','cancel-control-survives','saved-credentials-reconnect']
def validate_result(value,path):
    expected=path.title()
    if value.get('status')!='PASS' or value.get('actualPath')!=expected:raise ValueError('wrong actual route')
    phases=value.get('phases',[])
    if [p.get('phase') for p in phases]!=PHASES or any(not p.get('actualPath','').startswith(expected+'(') for p in phases):raise ValueError('missing or wrong traffic phase route')
    sizes=value.get('payloadBytes',{})
    if not (65538<=sizes.get('download',0)<=512000 and sizes.get('upload')==sizes['download'] and sizes.get('range')==65537):raise ValueError('invalid legal photo traffic sizes')
def private_write(path,data):
    fd=os.open(path,os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600)
    with os.fdopen(fd,'wb') as file:file.write(data)
class WorkDeadline:
    def __init__(self,seconds):self.seconds=seconds
    def __enter__(self):
        self.previous=signal.signal(signal.SIGALRM,self.expired)
        self.timer=signal.getitimer(signal.ITIMER_REAL)
        self.started=time.monotonic()
        signal.setitimer(signal.ITIMER_REAL,self.seconds)
        return self
    def expired(self,*_):raise TimeoutError('overall work deadline exceeded')
    def __exit__(self,*_):
        signal.setitimer(signal.ITIMER_REAL,0)
        signal.signal(signal.SIGALRM,self.previous)
        left=max(.000001,self.timer[0]-(time.monotonic()-self.started)) if self.timer[0] else 0
        signal.setitimer(signal.ITIMER_REAL,left,self.timer[1])

def call(args,**kwargs):
    return subprocess.run(args,check=True,capture_output=True,timeout=kwargs.pop('timeout',30),**kwargs)

def source_paths():
    """Rust inputs shared by the cross-host runners and Apple preflight."""
    paths = call([
        'rg', '--files', 'crates', 'desktop', 'host', 'connectivity-server',
        'vendor/iroh', '-g', '*.rs', '-g', 'Cargo.toml',
    ], cwd=ROOT).stdout.decode().splitlines()
    return sorted(paths + ['Cargo.toml', 'Cargo.lock', 'crates/codex-app-server/tests/peer.py'])


def ssh(host,args,**kwargs):
    return call(['ssh','-o','BatchMode=yes',host,shlex.join(args)],**kwargs)
def remote_write(host,path,data):
    ssh(host,['python3','-c','import os,sys;p=sys.argv[1];f=os.open(p,os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600);os.write(f,sys.stdin.buffer.read());os.close(f)',str(path)],input=data)
def readiness(proc,timeout=30):
    end=time.monotonic()+timeout
    while time.monotonic()<end:
        if select.select([proc.stdout],[],[],.1)[0]:
            line=proc.stdout.readline()
            if line:return
            raise RuntimeError('fixture exited before readiness')
    raise TimeoutError('fixture readiness timeout')
def start_process(command,log,temporary_root=None,stdin=False):
    env=dict(os.environ,TMPDIR=str(temporary_root)) if temporary_root else None
    proc=subprocess.Popen(command,stdin=subprocess.PIPE if stdin else subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=log,env=env,start_new_session=True)
    proc.track_descendants=temporary_root is not None
    return proc

def descendant_processes(parent):
    rows=call(['ps','-axo','pid=,ppid='],timeout=3).stdout.decode().splitlines()
    family={parent}
    pairs=[tuple(map(int,row.split())) for row in rows if len(row.split())==2]
    while True:
        previous=len(family)
        family.update(pid for pid,ppid in pairs if ppid in family)
        if len(family)==previous:return family-{parent}

def live_processes(pids):
    if not pids:return []
    result=subprocess.run(['ps','-p',','.join(map(str,pids)),'-o','pid=,stat='],capture_output=True,timeout=3)
    if result.returncode not in (0,1):raise RuntimeError('cannot verify owned child teardown')
    return [int(row.split()[0]) for row in result.stdout.decode().splitlines() if len(row.split())==2 and not row.split()[1].startswith('Z')]

def stop(proc,timeout=20):
    descendants=descendant_processes(proc.pid) if getattr(proc,"track_descendants",False) else set()
    if proc.poll() is None:
        if proc.stdin:
            try:proc.stdin.write(b'stop\n');proc.stdin.flush()
            except (BrokenPipeError,OSError):pass
        else:proc.terminate()
        try:proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            proc.kill();proc.wait(timeout=5)
    for pid in live_processes(descendants):
        try:os.kill(pid,signal.SIGKILL)
        except ProcessLookupError:pass
    deadline=time.monotonic()+3
    while live_processes(descendants) and time.monotonic()<deadline:time.sleep(.02)
    if live_processes(descendants):raise RuntimeError('owned descendants survived fixture stop')
    for pipe in (proc.stdin,proc.stdout,proc.stderr):
        if pipe:pipe.close()
    return proc.poll()
def cleanup_children(children):
    report=[]
    for proc in reversed(children):
        try:report.append({'ok':True,'exit':stop(proc)})
        except Exception as error:report.append({'ok':False,'error':type(error).__name__})
    return report

def terminate_owned_process(pid_file,token,proc_root='/proc',timeout=3):
    # This exact function is shipped over trusted SSH; no default Host/PID lookup.
    import os,pathlib,signal,time
    root=pathlib.Path(proc_root)
    try:pid=int(pathlib.Path(pid_file).read_text())
    except FileNotFoundError:return {'absent':True,'pidFileMissing':True}
    if pid<=1:raise ValueError('unsafe fixture PID')
    try:command=(root/str(pid)/'cmdline').read_bytes().split(b'\0')
    except FileNotFoundError:return {'absent':True}
    if token.encode() not in command:return {'absent':False,'ownershipMismatch':True}
    family={pid}
    for _ in range(8):
        previous=len(family)
        for entry in root.iterdir():
            if entry.name.isdigit():
                try:
                    fields=(entry/'stat').read_text().rsplit(')',1)[1].split()
                    if int(fields[1]) in family:family.add(int(entry.name))
                except (OSError,ValueError,IndexError):pass
        if len(family)==previous:break
    def running(process):
        try:
            try:
                reaped,_=os.waitpid(process,os.WNOHANG)
                if reaped:return False
            except ChildProcessError:pass
            fields=(root/str(process)/'stat').read_text().rsplit(')',1)[1].split()
            if fields[0]=='Z':return False
        except FileNotFoundError:
            if proc_root=='/proc':return False
        try:os.kill(process,0);return True
        except ProcessLookupError:return False
    for number in (signal.SIGTERM,signal.SIGKILL):
        for process in sorted(family,reverse=True):
            try:os.kill(process,number)
            except ProcessLookupError:pass
        deadline=time.monotonic()+timeout
        while time.monotonic()<deadline and any(running(p) for p in family):time.sleep(.02)
        if not any(running(p) for p in family):return {'absent':True,'terminated':len(family)}
    return {'absent':False,'remaining':sum(running(p) for p in family)}

def remote_fixture_cleanup(host,case):
    import inspect
    source=inspect.getsource(terminate_owned_process)+'\nimport json,sys;print(json.dumps(terminate_owned_process(sys.argv[1],sys.argv[2])))'
    value=json.loads(ssh(host,['python3','-c',source,case+'/host.pid',case+'/host.json']).stdout)
    return value

def remove_remote_tree(host,path):
    ssh(host,['rm','-rf','--',path])
    ssh(host,['test','!','-e',path])
    return True

def metrics():
    with urllib.request.urlopen('http://127.0.0.1:19056/metrics',timeout=5) as response:
        lines=response.read().decode().splitlines()
    return [line for line in lines if not line.startswith('#') and any(key in line for key in ['accepts','disconnects','http_connections','bytes_sent','bytes_recv','bytes_rx','bytes_tx'])]
def run(args):
    result={'scope':'macOS Linux private LAN product handlers; no WAN/NAT claim','status':'FAIL','repeats':args.repeats,'cases':[],'limitations':['Physical network blackout not exercised; injected QUIC close exercises real SDK automatic reconnect.','Windows, Safari and iPhone gates unchanged; G3 remains BLOCKED.','Payload byte counts and selected-path observations only; no transport byte-ratio or energy/RSS claim.']}
    remote=None
    started=time.monotonic()
    try:
        remote=ssh(args.ssh_host,['mktemp','-d','/tmp/meerkat-cross-host-XXXXXX']).stdout.decode().strip()
        remote_root=ssh(args.ssh_host,['pwd']).stdout.decode().strip()+'/meerkat'
        result['versions']={'macOS':call(['sw_vers']).stdout.decode().strip(),'linux':ssh(args.ssh_host,['uname','-srm']).stdout.decode().strip(),'rust':call(['rustc','--version']).stdout.decode().strip(),'linuxRust':ssh(args.ssh_host,['sh','-c','. ~/.cargo/env; rustc --version']).stdout.decode().strip()}
        for repeat in range(args.repeats):
            for direction in args.directions:
                for path in args.paths:
                    remaining=args.deadline_seconds-(time.monotonic()-started)
                    if remaining<=0:raise TimeoutError('overall work deadline exceeded')
                    value={'direction':direction,'path':path,'repeat':repeat+1,'status':'FAIL'}
                    children=[];logs=[]
                    relayed=path=='relay';linux_host=direction=='mac-client-linux-host';relay=None;fixture=None
                    with tempfile.TemporaryDirectory(prefix='meerkat-cross-host-') as root:
                        tmp=pathlib.Path(root);remote_case=remote+'/'+tmp.name
                        ssh(args.ssh_host,['mkdir','-m','700',remote_case])
                        work=WorkDeadline(remaining);work.__enter__()
                        try:
                            def start(command,name,stdin=False):
                                log=(tmp/(name+'.log')).open('wb');logs.append(log)
                                proc=start_process(command,log,tmp if name=='host' else None,stdin)
                                children.append(proc);return proc
                            private_write(tmp/'client.key',os.urandom(32))
                            client_binary=ROOT/'target/debug/examples/peer-cross-host-client'
                            client_id=json.loads(call([str(client_binary),'key-id',str(tmp/'client.key')]).stdout)['endpointID']
                            relayed=path=='relay'
                            relay_url='https://'+args.mac_ip+':19055/'
                            if relayed:
                                call(['openssl','req','-x509','-newkey','rsa:2048','-nodes','-keyout',str(tmp/'key.pem'),'-out',str(tmp/'cert.pem'),'-days','1','-subj','/CN=meerkat-cross-host-fixture','-addext','subjectAltName=IP:'+args.mac_ip,'-addext','basicConstraints=critical,CA:FALSE'])
                                call(['openssl','x509','-in',str(tmp/'cert.pem'),'-outform','DER','-out',str(tmp/'cert.der')])
                                os.chmod(tmp/'key.pem',0o600)
                                (tmp/'admission.toml').write_text('endpoint_ids = []\n')
                                (tmp/'relay.toml').write_text(f'https_bind_addr = "{args.mac_ip}:19055"\ncertificate = "cert.pem"\nprivate_key = "key.pem"\nadmission_file = "admission.toml"\nmax_connections = 32\nreload_interval_ms = 50\nclient_rx_bytes_per_second = 8388608\nmetrics_addr = "127.0.0.1:19056"\n')
                                relay=start([str(ROOT/'target/debug/meerkat-connectivity-server'),'--config',str(tmp/'relay.toml')],'relay')
                                deadline=time.monotonic()+10
                                while True:
                                    try:metrics();break
                                    except OSError:
                                        if time.monotonic()>deadline:raise RuntimeError('private relay readiness')
                                        time.sleep(.1)
                                remote_write(args.ssh_host,remote_case+'/cert.der',(tmp/'cert.der').read_bytes())
                            linux_host=direction=='mac-client-linux-host'
                            host_bin=remote_root+'/target/debug/examples/peer-mobile-harness' if linux_host else str(ROOT/'target/debug/examples/peer-mobile-harness')
                            host_output=remote_case+'/host.json' if linux_host else str(tmp/'host.json')
                            host_ip=args.linux_ip if linux_host else args.mac_ip
                            command=[host_bin,'--private-output',host_output,'--profile','desktop','--bind','127.0.0.1:0' if relayed else host_ip+':'+str(args.linux_host_port if linux_host else 0),'--lifetime-seconds','180']
                            if relayed:command+=['--relay',relay_url,'--relay-ca-der',remote_case+'/cert.der' if linux_host else str(tmp/'cert.der')]
                            if linux_host:
                                wrapper='import os,sys;f=os.open(sys.argv[1],os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600);os.write(f,str(os.getpid()).encode());os.close(f);os.environ["TMPDIR"]=os.path.dirname(sys.argv[1]);os.execv(sys.argv[2],sys.argv[2:])'
                                command=['ssh','-o','BatchMode=yes',args.ssh_host,shlex.join(['python3','-c',wrapper,remote_case+'/host.pid']+command)]
                            host=start(command,'host',True);readiness(host)
                            fixture_bytes=ssh(args.ssh_host,['cat',host_output]).stdout if linux_host else (tmp/'host.json').read_bytes()
                            fixture=json.loads(fixture_bytes)
                            value['hostDirectCandidates']=fixture['pairing'].get('addresses',[])
                            value['hostRelays']=fixture['pairing'].get('relays',[])
                            host_id=base64.urlsafe_b64decode(fixture['pairing']['binding']['endpointId']+'=').hex()
                            if relayed:
                                value['admissionNegatives']=[]
                                for state,content in [('empty','endpoint_ids = []\n'),('invalid','endpoint_ids = [invalid\n')]:
                                    (tmp/'admission.toml').write_text(content)
                                    probe=call([str(client_binary),'relay-admission',relay_url,str(tmp/'cert.der'),str(tmp/'client.key')],timeout=10)
                                    status=json.loads(probe.stdout)
                                    if status!={'outcome':'server-denied-auth','tlsVerified':True}:raise ValueError('relay failed to deny invalid/empty admission')
                                    counters=metrics()
                                    if 'relayserver_accepts_total 0' not in counters:raise ValueError('unadmitted infrastructure connection accepted')
                                    value['admissionNegatives'].append({'state':state,**status,'serverReason':'private relay admission denied','metrics':counters})
                                (tmp/'admission.toml').write_text('endpoint_ids = '+json.dumps([host_id,client_id])+'\n')
                                time.sleep(.5)
                                value['relayAdmissionBeforePair']={'hostEndpointID':host_id,'clientEndpointID':client_id}
                            client_command=[str(client_binary),'--fixture',str(tmp/'import.json'),'--key',str(tmp/'client.key'),'--path',path,'--bind','127.0.0.1:0' if relayed else args.mac_ip+':0']
                            if linux_host:
                                private_write(tmp/'import.json',fixture_bytes)
                                if relayed:client_command+=['--ca',str(tmp/'cert.der')]
                                completed=call(client_command,timeout=140)
                            else:
                                remote_write(args.ssh_host,remote_case+'/import.json',fixture_bytes)
                                remote_write(args.ssh_host,remote_case+'/client.key',(tmp/'client.key').read_bytes())
                                client_command=[remote_root+'/target/debug/examples/peer-cross-host-client','--fixture',remote_case+'/import.json','--key',remote_case+'/client.key','--path',path,'--bind','127.0.0.1:0' if relayed else args.linux_ip+':0']
                                if relayed:client_command+=['--ca',remote_case+'/cert.der']
                                completed=ssh(args.ssh_host,['timeout','135']+client_command,timeout=140)
                            evidence=json.loads(completed.stdout);validate_result(evidence,path)
                            value.update(status='PASS',product=evidence)
                            if relayed:value['relayMetricsBeforeCleanup']=metrics()
                        except subprocess.CalledProcessError as error:
                            # Product errors are fixed protocol/operational strings. Never store command args/fixture.
                            value['reason']='process exit '+str(error.returncode)+': '+error.stderr.decode(errors='replace')[:500]
                        except Exception as error:value['reason']=type(error).__name__+': '+str(error)[:500]
                        finally:
                            work.__exit__()
                            if relayed and relay is not None and relay.poll() is None:
                                try:value['relayMetricsFinal']=metrics()
                                except OSError:pass
                            value['childrenCleanup']=cleanup_children(children)
                            for log in logs:log.close()
                            cleanup_errors=[]
                            if linux_host:
                                try:
                                    value['remoteFixtureCleanup']=remote_fixture_cleanup(args.ssh_host,remote_case)
                                    if not value['remoteFixtureCleanup'].get('absent'):cleanup_errors.append('remote fixture still present or ownership mismatch')
                                except Exception as error:cleanup_errors.append('remote fixture cleanup: '+type(error).__name__)
                            if fixture is not None:
                                config=fixture.get('configDir','')
                                try:
                                    removed=ssh(args.ssh_host,['test','!','-e',config]).returncode==0 if linux_host else not pathlib.Path(config).exists()
                                    value['hostConfigRemoved']=removed
                                    if not removed:cleanup_errors.append('Host config remains')
                                except Exception as error:cleanup_errors.append('Host config check: '+type(error).__name__)
                                fixture=None
                            try:value['remoteCaseRemoved']=remove_remote_tree(args.ssh_host,remote_case)
                            except Exception as error:cleanup_errors.append('remote case removal: '+type(error).__name__)
                            value['cleanupComplete']=not cleanup_errors and all(c['ok'] for c in value['childrenCleanup'])
                            value['cleanupErrors']=cleanup_errors
                            if not value['cleanupComplete']:value['status']='FAIL'
                    value['localCaseRemoved']=not tmp.exists()
                    if not value['localCaseRemoved']:value['cleanupComplete']=False;value['status']='FAIL'
                    result['cases'].append(value)
                    print(json.dumps({k:value[k] for k in ['direction','path','repeat','status']}),flush=True)
                    args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(public_report(result, args), indent=2)+'\n')
                    if value['status']!='PASS':print('case failed; continuing isolated combinations',flush=True)
        result['status']='PASS' if all(c['status']=='PASS' for c in result['cases']) else 'FAIL'
    except Exception as error:result['reason']=type(error).__name__+': '+str(error)[:500]
    finally:
        result['remoteTemporaryRootRemoved']=False
        if remote:
            try:result['remoteTemporaryRootRemoved']=remove_remote_tree(args.ssh_host,remote)
            except Exception as error:result['cleanupError']=type(error).__name__;result['status']='FAIL'
        args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(public_report(result, args), indent=2)+'\n')
    return 0 if result['status']=='PASS' else 2
if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('--directions',nargs='+',choices=['mac-client-linux-host','linux-client-mac-host'],default=['mac-client-linux-host','linux-client-mac-host']);parser.add_argument('--paths',nargs='+',choices=['direct','relay'],default=['direct','relay']);parser.add_argument('--deadline-seconds',type=int,default=900);parser.add_argument('--linux-host-port',type=int,default=47616);parser.add_argument('--ssh-host',required=True);parser.add_argument('--mac-ip',required=True);parser.add_argument('--linux-ip',required=True);parser.add_argument('--repeats',type=int,choices=range(1,4),default=3);parser.add_argument('--output',type=pathlib.Path,required=True)
    raise SystemExit(run(parser.parse_args()))
