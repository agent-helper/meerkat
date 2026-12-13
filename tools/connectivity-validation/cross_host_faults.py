#!/usr/bin/env python3
"""Bounded real SDK/macOS/Linux Host fault acceptance. No OS network mutations."""
from report_privacy import public_report

import argparse
import base64
import hashlib
import inspect
import json
import os
import pathlib
import select
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import cross_host as common
sys.path.insert(0,str(common.ROOT/'tools/connectivity-validation/web/tests'))
from browser_linux_product import snapshot_owned_family,reap_owned_family

ROOT=common.ROOT
TOPOLOGIES=['mac-client-linux-relay','linux-client-mac-relay','linux-client-mac-direct','mac-client-linux-direct']
DEFAULT_TOPOLOGIES=TOPOLOGIES[:-1]

def host_bind(topology,args,remote,port):
    address='127.0.0.1' if topology.endswith('relay') else (args.linux_ip if remote else args.mac_ip)
    return f'{address}:{port}'

def client_bind(topology,args):
    if topology.endswith('relay'):return '127.0.0.1:0'
    return (args.linux_ip if topology.startswith('linux-client') else args.mac_ip)+':0'

def validate_phases(phases,relay):
    expected=['provision-victim','role-change','revoke-active-bulk']
    if relay:expected+=['stop-relay','relay-interrupted','relay-recovered']
    expected+=['restart-host','host-offline-sibling-alive','host-recovered','complete']
    if [p.get('phase') for p in phases]!=expected:raise ValueError('missing or reordered real fault phases')
    by={p['phase']:p.get('evidence',{}) for p in phases}
    if phases[-1].get('status')!='PASS':raise ValueError('client did not complete')
    if by['role-change'].get('forbiddenCode')!='forbidden' or not by['role-change'].get('savedCredentials'):raise ValueError('missing typed role denial/reconnect')
    rev=by['revoke-active-bulk']
    if rev.get('futureAuthError')!='Unauthorized' or rev.get('hostAckBytes')!=65536 or rev.get('sentFIN') is not False or not rev.get('streamFailed'):raise ValueError('missing active legal upload/revocation proof')
    host=by['host-recovered']
    if host.get('oldEpoch')==host.get('newEpoch') or host.get('staleGrantError')!='stale resource grant':raise ValueError('missing fresh epoch/stale grant rejection')
    if relay and by['relay-interrupted'].get('oldConnectionClosed') is not True:raise ValueError('relay interruption requires actual connection close, never a request timeout')
    return True

def case_passed(case):
    return bool(case.get('phaseComplete') and case.get('cleanup') and all(c.get('absent') is True for c in case['cleanup']))

def ps_rows():
    rows=common.call(['ps','-axo','pid=,ppid=,lstart=,stat='],timeout=3).stdout.decode().splitlines()
    values={}
    for row in rows:
        fields=row.split()
        if len(fields)!=8:raise ValueError('invalid process census')
        values[int(fields[0])]={'pid':int(fields[0]),'parent':int(fields[1]),'startTime':' '.join(fields[2:7]),'state':fields[7]}
    return values

def local_snapshot(pid,start,track):
    rows=ps_rows()
    if pid not in rows:return {'members':[]}
    if rows[pid]['startTime']!=start:raise ValueError('local process ownership mismatch')
    family={pid}
    if track:
        for _ in range(16):
            before=len(family);family.update(p for p,v in rows.items() if v['parent'] in family)
            if before==len(family):break
        else:raise RuntimeError('local family did not stabilize')
    return {'members':[rows[p] for p in sorted(family)]}

def local_reap(snapshot):
    mismatch=False;terminated=0
    for sig in (signal.SIGTERM,signal.SIGKILL):
        rows=ps_rows()
        for member in reversed(snapshot['members']):
            current=rows.get(member['pid'])
            if current and current['startTime']!=member['startTime']:mismatch=True;continue
            if current and not current['state'].startswith('Z'):
                try:os.kill(member['pid'],sig);terminated+=1
                except ProcessLookupError:pass
        end=time.monotonic()+3
        while time.monotonic()<end:
            rows=ps_rows()
            alive=[]
            for member in snapshot['members']:
                current=rows.get(member['pid'])
                if current and current['startTime']!=member['startTime']:mismatch=True
                elif current and not current['state'].startswith('Z'):alive.append(member)
            if not alive:return {'absent':not mismatch,'ownershipMismatch':mismatch,'snapshotMembers':len(snapshot['members']),'signals':terminated}
            time.sleep(.03)
    return {'absent':False,'ownershipMismatch':mismatch,'remaining':len(alive)}

class Process:
    def __init__(self,command,log,root,remote=False,ssh_host=None,pid_file=None,kind='other'):
        self.remote=remote;self.ssh_host=ssh_host;self.pid_file=pid_file;self.kind=kind;self.command=command;self.done=False
        self.proc=None;self.started=None;self.startup_verified=False;self.launch_attempted=False
        self.log=log;self.root=root
        if remote:
            wrapper='import os,sys;f=os.open(sys.argv[1],os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600);os.write(f,str(os.getpid()).encode());os.close(f);os.environ["TMPDIR"]=sys.argv[2];os.execv(sys.argv[3],sys.argv[3:])'
            command=['ssh','-o','BatchMode=yes',ssh_host,shlex.join(['python3','-c',wrapper,pid_file,str(root)]+command)]
        self.launch_command=command
    def launch(self):
        # Case registers this owner before Popen or its fallible process census.
        previous_mask=signal.pthread_sigmask(signal.SIG_BLOCK,{signal.SIGALRM})
        try:
            self.launch_attempted=True
            self.proc=subprocess.Popen(self.launch_command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=self.log,env={**os.environ,'TMPDIR':str(self.root)} if not self.remote else None,start_new_session=True,bufsize=0)
        finally:
            # Pending work deadlines are delivered only after the child handle
            # has been assigned; always restore this thread's original mask.
            signal.pthread_sigmask(signal.SIG_SETMASK,previous_mask)
        self.started=ps_rows().get(self.proc.pid,{}).get('startTime')
        if self.started is None:raise RuntimeError('child exited before process ownership recorded')
        self.startup_verified=True
    def send(self,line):self.proc.stdin.write((line+'\n').encode());self.proc.stdin.flush()
    def line(self,seconds=35):
        end=time.monotonic()+seconds
        while time.monotonic()<end:
            if select.select([self.proc.stdout],[],[],.1)[0]:
                line=self.proc.stdout.readline()
                if line:return line
                raise RuntimeError('child exited before phase acknowledgement')
        raise TimeoutError('child phase deadline; never a security denial')
    def stop(self):
        if self.done:return self.cleanup
        if self.proc is None:
            self.cleanup=({'absent':False,'launchUnverified':True,'errors':['launch attempted without a child handle']} if self.launch_attempted else {'absent':True,'notStarted':True})
            self.done=True;return self.cleanup
        snapshot=None;errors=[]
        if not self.startup_verified:errors.append('startup ownership verification incomplete')
        try:
            if self.remote:
                source=inspect.getsource(snapshot_owned_family)+'\nimport json,sys;print(json.dumps(snapshot_owned_family(sys.argv[1],sys.argv[2])))'
                snapshot=json.loads(common.ssh(self.ssh_host,['python3','-c',source,self.pid_file,self.command[0]]).stdout)
                if snapshot.get('pidFileMissing') and self.proc.poll() is None:raise RuntimeError('active SSH child missing ownership export')
            else:snapshot=local_snapshot(self.proc.pid,self.started,self.kind=='host')
        except Exception as error:errors.append('census '+type(error).__name__)
        try:
            if self.proc.poll() is None:
                if self.kind=='host':self.send('stop')
                elif not self.remote:self.proc.terminate()
                if not self.remote or self.kind=='host':
                    try:self.proc.wait(timeout=4)
                    except subprocess.TimeoutExpired:pass
        except OSError as error:errors.append('graceful '+type(error).__name__)
        if snapshot is not None:
            try:
                if self.remote:
                    source=inspect.getsource(reap_owned_family)+'\nimport json,sys;print(json.dumps(reap_owned_family(json.load(sys.stdin))))'
                    value=json.loads(common.ssh(self.ssh_host,['python3','-c',source],input=json.dumps(snapshot).encode()).stdout)
                else:value=local_reap(snapshot)
                if value.get('absent') is not True:errors.append('family remains or ownership mismatch')
            except Exception as error:value={'absent':False};errors.append('reap '+type(error).__name__)
        else:value={'absent':False}
        try:self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            # SSH is a direct owned child. Killing it cannot prove its remote
            # descendants absent; census failure keeps the case retained/failed.
            self.proc.kill();self.proc.wait(timeout=5);errors.append('transport child forced stop')
        for pipe in (self.proc.stdin,self.proc.stdout):pipe.close()
        self.cleanup={**value,'exit':self.proc.returncode,'errors':errors,'absent':value.get('absent') is True and not errors}
        self.done=True;return self.cleanup

class Case:
    def __init__(self,args,topology,repeat):
        self.args=args;self.topology=topology;self.relay=topology.endswith('relay');self.linux_client=topology.startswith('linux-client');self.remote_case=None
        self.tmp=pathlib.Path(tempfile.mkdtemp(prefix='meerkat-fault-case-'));self.children=[];self.logs=[];self.generation=0
        self.value={'topology':topology,'repeat':repeat,'status':'FAIL','phases':[],'cleanup':[],'sharedEndpoint':True,'route':'Relay' if self.relay else 'Direct','siblingRoute':'Direct (same client machine)', 'relaySiblingSharesInfrastructure':False}
    def start(self,command,name,remote=False,kind='other'):
        self.generation+=1;log=(self.tmp/(name+'-'+str(self.generation)+'.log')).open('wb');self.logs.append(log)
        root=self.remote_case if remote else str(self.tmp)
        p=Process(command,log,root,remote,self.args.ssh_host,(self.remote_case+'/'+name+'-'+str(self.generation)+'.pid') if remote else None,kind)
        self.children.append(p)
        p.launch()
        return p
    def transfer(self,data,name,remote):
        path=(self.remote_case+'/'+name) if remote else str(self.tmp/name)
        if remote:common.remote_write(self.args.ssh_host,path,data)
        else:common.private_write(pathlib.Path(path),data)
        return path
    def read(self,path,remote):return common.ssh(self.args.ssh_host,['cat',path]).stdout if remote else pathlib.Path(path).read_bytes()
    def client_command(self,target,sibling,victim,key):
        command=[(self.remote_root if self.linux_client else str(ROOT))+'/target/debug/examples/peer-fault-client','--target',target,'--sibling',sibling,'--victim',victim,'--key',key,'--path','relay' if self.relay else 'direct','--bind',client_bind(self.topology,self.args)]
        if self.relay:command+=['--ca',(self.remote_case if self.linux_client else str(self.tmp))+'/cert.der']
        return command
    def host(self,name,remote,restart=False):
        root=(self.remote_case if remote else str(self.tmp))+'/meerkat-fault-root-'+name
        if not restart:
            if remote:common.ssh(self.args.ssh_host,['mkdir','-m','700',root])
            else:pathlib.Path(root).mkdir(mode=0o700)
        output=(self.remote_case if remote else str(self.tmp))+'/'+name+('-restart' if restart else '')+'.json'
        host_relay=self.relay and name=='target'
        port='47651' if name=='target' else '47652'
        binary=(self.remote_root if remote else str(ROOT))+'/target/debug/examples/peer-fault-host'
        command=[binary,'--persistent-root',root,'--private-output',output,'--profile','desktop','--bind',host_bind(self.topology,self.args,remote,port),'--lifetime-seconds','300']
        if host_relay:command+=['--relay',self.relay_url,'--relay-ca-der',(self.remote_case if remote else str(self.tmp))+'/cert.der']
        proc=self.start(command,name,remote,'host');proc.line()
        fixture=self.read(output,remote)
        return proc,json.loads(fixture),fixture,root
    def run(self):
        self.remote_case=common.ssh(self.args.ssh_host,['mktemp','-d','/tmp/meerkat-fault-case-XXXXXX']).stdout.decode().strip()
        self.remote_root=common.ssh(self.args.ssh_host,['pwd']).stdout.decode().strip()+'/meerkat'
        if self.relay:
            common.call(['openssl','req','-x509','-newkey','rsa:2048','-nodes','-keyout',str(self.tmp/'key.pem'),'-out',str(self.tmp/'cert.pem'),'-days','1','-subj','/CN=meerkat-fault-fixture','-addext','subjectAltName=IP:'+self.args.mac_ip,'-addext','basicConstraints=critical,CA:FALSE'])
            os.chmod(self.tmp/'key.pem',0o600)
            common.call(['openssl','x509','-in',str(self.tmp/'cert.pem'),'-outform','DER','-out',str(self.tmp/'cert.der')])
            common.remote_write(self.args.ssh_host,self.remote_case+'/cert.der',(self.tmp/'cert.der').read_bytes())
            self.relay_url='https://'+self.args.mac_ip+':19055/'
            (self.tmp/'admission.toml').write_text('endpoint_ids = []\n')
            (self.tmp/'relay.toml').write_text(f'https_bind_addr = "{self.args.mac_ip}:19055"\ncertificate = "cert.pem"\nprivate_key = "key.pem"\nadmission_file = "admission.toml"\nmax_connections = 32\nreload_interval_ms = 50\nclient_rx_bytes_per_second = 8388608\nmetrics_addr = "127.0.0.1:19056"\n')
            self.start_relay()
        target_remote=not self.linux_client;sibling_remote=self.linux_client
        self.target,self.target_fixture,target_bytes,self.target_root=self.host('target',target_remote)
        self.sibling,self.sibling_fixture,sibling_bytes,_=self.host('sibling',sibling_remote)
        self.value['initialHostPIDs']={'target':self.target_fixture['pid'],'sibling':self.sibling_fixture['pid']}
        client_key=os.urandom(32)
        key=self.transfer(client_key,'client.key',self.linux_client)
        local_key=self.transfer(client_key,'key-id.key',False)
        client_id=json.loads(common.call([str(ROOT/'target/debug/examples/peer-cross-host-client'),'key-id',local_key]).stdout)['endpointID']
        if self.relay:
            ids=[base64.urlsafe_b64decode(f['pairing']['binding']['endpointId']+'=').hex() for f in (self.target_fixture,self.sibling_fixture)]+[client_id]
            (self.tmp/'admission.toml').write_text('endpoint_ids = '+json.dumps(ids)+'\n');time.sleep(.2)
        target=self.transfer(target_bytes,'client-target.json',self.linux_client);sibling=self.transfer(sibling_bytes,'client-sibling.json',self.linux_client)
        victim=(self.remote_case if self.linux_client else str(self.tmp))+'/client-victim.json'
        command=self.client_command(target,sibling,victim,key)
        client=self.start(command,'client',self.linux_client)
        while True:
            phase=json.loads(client.line(65));self.value['phases'].append(phase);name=phase['phase']
            print(json.dumps({'topology':self.topology,'phase':name}),flush=True)
            if name=='provision-victim':
                self.target.send('invite');self.target.line()
                data=self.read(self.target_root+'/victim.json',target_remote)
                self.transfer(data,'client-victim.json',self.linux_client)
            elif name=='stop-relay':
                self.value['relayStopped']=self.relay_process.stop()
                if not self.value['relayStopped']['absent']:raise RuntimeError('relay process stop unverified')
            elif name=='relay-interrupted':self.start_relay()
            elif name=='restart-host':
                self.value['targetStopped']=self.target.stop()
                if not self.value['targetStopped']['absent']:raise RuntimeError('Host process stop unverified')
            elif name=='host-offline-sibling-alive':
                self.target,new,_,_=self.host('target',target_remote,True)
                if new['pid']==self.target_fixture['pid']:raise ValueError('Host process was not replaced')
                before=self.target_fixture['pairing']['binding'];after=new['pairing']['binding']
                if any(before.get(k)!=after.get(k) for k in ('hostId','publicKey','endpointId','revision')):raise ValueError('persistent Host identity changed')
                self.value['persistentHostIdentityFieldsEqual']=True
                self.value['replacementHostPID']=new['pid']
            elif name=='complete':break
            else:continue
            client.send('continue')
        if client.proc.wait(timeout=10)!=0:raise RuntimeError('fault client failed after phases')
        validate_phases(self.value['phases'],self.relay);self.value['phaseComplete']=True
    def start_relay(self):
        self.relay_process=self.start([str(ROOT/'target/debug/meerkat-connectivity-server'),'--config',str(self.tmp/'relay.toml')],'relay')
        end=time.monotonic()+10
        while True:
            try:common.metrics();break
            except OSError:
                if time.monotonic()>end:raise TimeoutError('private relay readiness')
                time.sleep(.1)
        self.value.setdefault('relayPIDs',[]).append(self.relay_process.proc.pid)
    def cleanup(self):
        for proc in reversed(self.children):
            try:self.value['cleanup'].append(proc.stop())
            except Exception as error:self.value['cleanup'].append({'absent':False,'error':type(error).__name__})
        for file in self.logs:file.close()
        self.value['stderrLogs']={p.name:{'sha256':hashlib.sha256(p.read_bytes()).hexdigest(),'tail':p.read_text(errors='replace')[-1200:]} for p in self.tmp.glob('*.log')}
        verified=bool(self.value['cleanup']) and all(c.get('absent') for c in self.value['cleanup'])
        self.value['retainedCase']=not verified
        if verified:
            if self.remote_case:common.remove_remote_tree(self.args.ssh_host,self.remote_case)
            shutil.rmtree(self.tmp)
            self.value['localCaseRemoved']=not self.tmp.exists();self.value['remoteCaseRemoved']=True
        else:
            self.value['retainedLocalCase']=str(self.tmp);self.value['retainedRemoteCase']=self.remote_case
        self.value['status']='PASS' if case_passed(self.value) and self.value.get('localCaseRemoved') and self.value.get('remoteCaseRemoved') else 'FAIL'

def provenance(args):
    files = common.source_paths()
    local={p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in files}
    source='import sys,pathlib,json,hashlib;r=pathlib.Path.home()/"meerkat";print(json.dumps({p:hashlib.sha256((r/p).read_bytes()).hexdigest() for p in json.load(sys.stdin)}))'
    remote=json.loads(common.ssh(args.ssh_host,['python3','-c',source],input=json.dumps(list(local)).encode()).stdout)
    if remote!=local:raise ValueError('cross-machine source inputs differ')
    remote_root=common.ssh(args.ssh_host,['pwd']).stdout.decode().strip()+'/meerkat'
    binaries=['target/debug/examples/peer-fault-host','target/debug/examples/peer-fault-client']
    return {'sourceFilesEqual':len(local),'sourceManifestSHA256':hashlib.sha256(json.dumps(local,sort_keys=True).encode()).hexdigest(),'sourceFiles':local,'macBinarySHA256':{p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in binaries+['target/debug/meerkat-connectivity-server']},'linuxBinarySHA256':{p:common.ssh(args.ssh_host,['sha256sum',str(pathlib.PurePosixPath(remote_root)/p)]).stdout.decode().split()[0] for p in binaries},'versions':{'macOS':common.call(['sw_vers']).stdout.decode().strip(),'linux':common.ssh(args.ssh_host,['uname','-srm']).stdout.decode().strip(),'rust':common.call(['rustc','--version']).stdout.decode().strip(),'linuxRust':common.ssh(args.ssh_host,['sh','-c','. ~/.cargo/env; rustc --version']).stdout.decode().strip()}}

def main(args):
    result={'status':'FAIL','scope':'real Rust SDK + isolated macOS/Linux Host faults; G3 BLOCKED','cases':[],'limitations':['Target uses cross-machine direct/relay; sibling is a separate real Host on the client machine over direct, sharing the client Endpoint.','No WAN/NAT/physical network outage, Web, Windows, iPhone, RSS, power or transport-byte-ratio claim.']}
    result['provenance']=provenance(args)
    result['sourceRevision']=common.call(['git','rev-parse','HEAD'],cwd=ROOT).stdout.decode().strip()
    for repeat in range(1,args.repeats+1):
        for topology in args.topologies:
            case=Case(args,topology,repeat)
            try:
                with common.WorkDeadline(args.case_deadline):case.run()
            except subprocess.CalledProcessError as error:case.value['reason']='process exit '+str(error.returncode)+'; private stderr retained locally'
            except Exception as error:case.value['reason']=type(error).__name__+': '+str(error)[:200]
            finally:
                # Deadline is already disarmed before bounded family cleanup.
                try:case.cleanup()
                except Exception as error:case.value.update(status='FAIL',cleanupError=type(error).__name__)
            result['cases'].append(case.value)
            args.output.parent.mkdir(parents=True,exist_ok=True);args.output.write_text(json.dumps(public_report(result, args), indent=2)+'\n')
            print(json.dumps({k:case.value.get(k) for k in ('topology','repeat','status','reason')}),flush=True)
            if case.value['status']!='PASS':return 2
    result['status']='PASS';args.output.write_text(json.dumps(public_report(result, args), indent=2)+'\n');return 0

def build_parser():
    parser=argparse.ArgumentParser();parser.add_argument('--topologies',nargs='+',choices=TOPOLOGIES,default=DEFAULT_TOPOLOGIES);parser.add_argument('--repeats',type=int,choices=range(1,4),default=3);parser.add_argument('--case-deadline',type=int,default=270);parser.add_argument('--ssh-host',required=True);parser.add_argument('--mac-ip',required=True);parser.add_argument('--linux-ip',required=True);parser.add_argument('--output',type=pathlib.Path,required=True)
    return parser

if __name__=='__main__':
    raise SystemExit(main(build_parser().parse_args()))
