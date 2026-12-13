#!/usr/bin/env python3
"""Drive actual Safari using its official WebDriver, never substitute Playwright WebKit."""
import json,pathlib,time,urllib.request
pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw').mkdir(parents=True,exist_ok=True)
sid=json.load(open('/tmp/meerkat-safari-session.json'))['value']['sessionId']
base='http://localhost:18769/session/'+sid
out=pathlib.Path(__file__).resolve().parents[1]/'results/raw/browser-safari.json';records=[]
def request(path,data=None,method='POST'):
 raw=None if data is None else json.dumps(data).encode()
 r=urllib.request.Request(base+path,data=raw,headers={'Content-Type':'application/json'},method=method)
 result=json.load(urllib.request.urlopen(r,timeout=650))['value']
 if isinstance(result,dict) and result.get('error'):raise RuntimeError(result)
 return result
def sync(code):return request('/execute/sync',{'script':code,'args':[]})
def evaluate(expression):
 return request('/execute/async',{'script':"const done=arguments[arguments.length-1];Promise.resolve("+expression+").then(v=>done({value:v}),e=>done({error:String(e)}));",'args':[]})
def save():out.write_text(json.dumps(records,indent=2))
try:
 request('/timeouts',{'script':620000,'pageLoad':30000})
 request('/url',{'url':'https://localhost:18766/'})
 begin=time.monotonic()
 while not sync('return window.probeReady === true'):
  if time.monotonic()-begin>30:raise TimeoutError('Safari Wasm load')
  time.sleep(.2)
 records.append({'ua':sync('return navigator.userAgent'),'secureContext':sync('return isSecureContext'),'page_certificate':'local self-signed; acceptInsecureCerts only for this test'})
 binding=evaluate('window.checkBinding()');assert 'value' in binding;records.append({'case':'p256-binding',**binding});save()
 for size in (1048576,134217728):
  for repeat in range(3):
   begin=time.monotonic();r=evaluate(f'window.runProbe({size},1)')
   assert r.get('value','').startswith('PASS'),r
   records.append({'case':'echo','bytes':size,'repeat':repeat+1,'elapsed':time.monotonic()-begin,**r});save();print('Safari',size,repeat+1,'PASS',flush=True)
finally:save()
