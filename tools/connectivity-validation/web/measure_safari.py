#!/usr/bin/env python3
import json,pathlib,time,urllib.request
pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw').mkdir(parents=True,exist_ok=True)
base='http://localhost:18769'
def call(path,data=None,method='POST'):
 return json.load(urllib.request.urlopen(urllib.request.Request(base+path,data=None if data is None else json.dumps(data).encode(),headers={'Content-Type':'application/json'},method=method),timeout=60))['value']
sid=call('/session',{'capabilities':{'alwaysMatch':{'browserName':'safari','acceptInsecureCerts':True}}})['sessionId'];base+='/session/'+sid
records=[]
def js(code):return call('/execute/sync',{'script':code,'args':[]})
try:
 start=time.monotonic();call('/url',{'url':'https://localhost:18766/'})
 while not js('return window.probeReady===true'):time.sleep(.1)
 load_ms=(time.monotonic()-start)*1000
 for repeat in range(3):
  before=js('return window.probeMemoryBytes()');peak=before;start=time.monotonic()
  js('window.result=null;window.runProbe(134217728,2).then(v=>window.result=v,e=>window.result=String(e));')
  while js('return window.result===null'):
   peak=max(peak,js('return window.probeMemoryBytes()'))
   if time.monotonic()-start>120:raise TimeoutError('bulk')
   time.sleep(.25)
  result=js('return window.result');assert result.startswith('PASS'),result
  records.append({'repeat':repeat+1,'load_ms':load_ms,'elapsed_ms':(time.monotonic()-start)*1000,'wasm_before':before,'wasm_peak_sampled':peak,'wasm_after':js('return window.probeMemoryBytes()'),'result':result})
 print(json.dumps(records))
finally:
 pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw/performance-safari.json').write_text(json.dumps(records,indent=2));call('',method='DELETE')
