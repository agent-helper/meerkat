#!/usr/bin/env python3
"""Run only as root on a disposable Linux test machine. Firewall changes stay in a fresh netns."""
from fault_oracle import validate
import json, os, pathlib, select, signal, subprocess, sys, tempfile, time, uuid
binary=str(pathlib.Path(sys.argv[1]).resolve())
case=sys.argv[2]
assert case in ('udp-recovery','udp-loss','relay-restart')
ns='mk-probe-'+uuid.uuid4().hex[:8]
children=[]
def run(*args,**kw):return subprocess.run(args,check=True,**kw)
def inside(*args,**kw):return run('ip','netns','exec',ns,*args,**kw)
def start(*args,**kw):
 p=subprocess.Popen(['ip','netns','exec',ns,*args],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,**kw);children.append(p);return p
def ready(p):
 if not select.select([p.stdout],[],[],20)[0]:raise TimeoutError('readiness')
 return json.loads(p.stdout.readline())
def block():
 inside('nft','-f','-',input='table inet fault { chain output { type filter hook output priority 0; policy accept; meta l4proto udp drop; }; }\n',text=True)
def unblock():inside('nft','delete','table','inet','fault')
records=[]
run('ip','netns','add',ns)
try:
 inside('ip','link','set','lo','up')
 relay=ready(start(binary,'relay','127.0.0.1:18943'))['relay_url']
 host=ready(start(binary,'host',relay,'127.0.0.1:0','relay-only' if case=='relay-restart' else 'auto'))
 with tempfile.TemporaryDirectory(prefix='mk-fault-') as tmp:
  ticket=pathlib.Path(tmp)/'ticket.json';ticket.write_text(json.dumps(host))
  if case=='udp-recovery':block()
  env=dict(os.environ,PROBE_INTERVAL_MS='250')
  client=start(binary,'client',str(ticket),relay,'auto','4194304',env=env)
  begin=time.monotonic();changed=False;restored=False
  while time.monotonic()-begin<65:
   elapsed=time.monotonic()-begin
   if elapsed>=4 and not changed:
    if case=='udp-recovery':unblock()
    elif case=='udp-loss':block()
    else:children[0].send_signal(signal.SIGINT);children[0].wait(timeout=5)
    records.append({'event':'fault-change','elapsed':elapsed});changed=True
   if elapsed>=(24 if case=='udp-loss' else 8) and changed and not restored:
    if case=='udp-loss':unblock()
    elif case=='relay-restart':ready(start(binary,'relay','127.0.0.1:18943'))
    records.append({'event':'restore','elapsed':elapsed});restored=True
   if select.select([client.stdout],[],[],0.1)[0]:
    line=client.stdout.readline()
    if line:records.append(json.loads(line))
    elif client.poll() is not None:break
  client.wait(timeout=5)
  records.append({'exit_code':client.returncode,'stderr':client.stderr.read()})
finally:
 for p in reversed(children):
  if p.poll() is None:
   p.send_signal(signal.SIGINT)
   try:p.wait(timeout=3)
   except subprocess.TimeoutExpired:p.kill();p.wait()
 run('ip','netns','del',ns)
try:
 status=validate(case,records);error=None
except (ValueError,StopIteration) as e:
 status='FAIL';error=str(e)
print(json.dumps({'case':case,'scenario_status':status,'error':error,'records':records},indent=2))
if status!='PASS':sys.exit(1)
