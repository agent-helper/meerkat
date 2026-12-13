#!/usr/bin/env python3
"""Safari active-tab closure; OS suspension blocked until verified page/PID mapping."""
import json,pathlib,time,urllib.request,sys
pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw').mkdir(parents=True,exist_ok=True)
from safari_process import select_automation_webcontent
if '--close-only' not in sys.argv:
 select_automation_webcontent(set(),set())
sid=json.load(open('/tmp/meerkat-safari-session.json'))['value']['sessionId'];base='http://localhost:18769/session/'+sid
out=pathlib.Path(__file__).resolve().parents[1]/'results/raw/resources-safari.json';records=[]
def request(path,data=None,method='POST'):
 raw=None if data is None else json.dumps(data).encode()
 return json.load(urllib.request.urlopen(urllib.request.Request(base+path,data=raw,headers={'Content-Type':'application/json'},method=method),timeout=60))['value']
def js(code):return request('/execute/sync',{'script':code,'args':[]})
def wait(code):
 deadline=time.monotonic()+30
 while not js('return '+code):
  if time.monotonic()>deadline:raise TimeoutError(code)
  time.sleep(.1)
def counts():
 result={k:0 for k in ('host_task','host_connection','host_stream')}
 for line in pathlib.Path('/tmp/meerkat-g0-resources/host.log').read_text().splitlines():
  try:e=json.loads(line)
  except ValueError:continue
  if e.get('event') in ('resource_open','resource_drop'):result[e['kind']]+=1 if e['event']=='resource_open' else -1
 return result
def drain():
 start=time.monotonic()
 while any(counts().values()):
  if time.monotonic()-start>45:raise AssertionError(counts())
  time.sleep(.1)
 return {'ms':(time.monotonic()-start)*1000,'counts':counts()}
try:
 if '--close-only' in sys.argv:
  if out.exists():records=json.loads(out.read_text())
  original=request('/window',method='GET')
  for repeat in range(1,4):
   new=request('/window/new',{'type':'tab'})['handle'];request('/window',{'handle':new})
   request('/url',{'url':'https://localhost:18766/'});wait('window.probeReady===true')
   js('window.runProbe(134217728,2).catch(()=>{});');wait('window.probeBytes()>0 && window.activeProbeCount()>0')
   assert counts()['host_stream']>0
   request('/window',method='DELETE');request('/window',{'handle':original})
   records.append({'case':'close-active-tab','repeat':repeat,'released':drain()})
   out.write_text(json.dumps(records,indent=2))
  print(json.dumps(records));raise SystemExit(0)
finally:
 out.write_text(json.dumps(records,indent=2))
 request('',method='DELETE')
