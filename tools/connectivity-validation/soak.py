#!/usr/bin/env python3
"""30-minute isolated relay stream, with deterministic payload and final exporter check."""
import json,os,pathlib,signal,subprocess,tempfile,time
from run import BIN,ready
out=pathlib.Path(__file__).resolve().parent/'results/raw/soak';out.mkdir(parents=True,exist_ok=True)
children=[]
with tempfile.TemporaryDirectory(prefix='meerkat-soak-') as tmp, (out/'stderr.log').open('w') as err:
 def start(args,**kw):
  p=subprocess.Popen(args,stdout=subprocess.PIPE,stderr=err,text=True,**kw);children.append(p);return p
 try:
  relay=ready(start([str(BIN),'relay']))['relay_url']
  addr=ready(start([str(BIN),'host',relay,'127.0.0.1:0','relay-only']))
  ticket=pathlib.Path(tmp)/'ticket.json';ticket.write_text(json.dumps(addr))
  env=dict(os.environ,PROBE_INTERVAL_MS='1000',PROBE_TIMEOUT_SECS='2100')
  begin=time.monotonic()
  with (out/'progress.jsonl').open('w') as log:
   client=start([str(BIN),'client',str(ticket),relay,'relay-only',str(1800*65536)],env=env)
   final=None
   for line in client.stdout:
    log.write(line);log.flush();item=json.loads(line)
    if item.get('status')=='PASS':final=item
   code=client.wait(timeout=10)
  elapsed=time.monotonic()-begin
  assert code==0 and final and elapsed>=1800 and final['bytes']==1800*65536 and final['path']=='relay' and final['exporter_match']
  (out/'summary.json').write_text(json.dumps({'status':'PASS','elapsed_seconds':elapsed,'result':final},indent=2))
  print('30-minute soak PASS',flush=True)
 finally:
  for p in reversed(children):
   if p.poll() is None:
    p.send_signal(signal.SIGINT)
    try:p.wait(timeout=5)
    except subprocess.TimeoutExpired:p.kill();p.wait()
