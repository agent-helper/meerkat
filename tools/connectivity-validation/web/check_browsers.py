#!/usr/bin/env python3
import argparse,json,pathlib,time,tempfile,shutil,os,sys
pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw').mkdir(parents=True,exist_ok=True)
from playwright.sync_api import sync_playwright
p=argparse.ArgumentParser();p.add_argument('browser',choices=['chrome','firefox']);p.add_argument('--bulk-only',action='store_true');p.add_argument('--checks-only',action='store_true');a=p.parse_args()
out=pathlib.Path(__file__).resolve().parents[1]/'results/raw'/('browser-'+a.browser+('-checks' if a.checks_only else '')+'.json')
records=[];requests=set();errors=[]
def wait_js(page,expression):
 deadline=time.monotonic()+30
 while not page.evaluate(expression):
  if time.monotonic()>deadline:raise TimeoutError(expression)
  time.sleep(.1)
def save():out.write_text(json.dumps({'browser':a.browser,'records':records,'requests':sorted(requests),'page_errors':errors},indent=2))
with sync_playwright() as pw:
 profile=tempfile.mkdtemp(prefix='meerkat-browser-',dir='/private/tmp')
 if a.browser=='chrome':
  browser=pw.chromium.launch(channel='chrome',headless=True);context=browser.new_context(ignore_https_errors=True)
 else:
  context=pw.firefox.launch_persistent_context(profile,headless=True,ignore_https_errors=True,env={**os.environ,'MOZ_APP_DATA':profile+'/app-data','MOZ_LOCAL_APP_DATA':profile+'/local-data'});browser=context.browser
 page=context.new_page();page.set_default_timeout(650000)
 page.on('request',lambda r:requests.add(r.url))
 page.on('websocket',lambda ws:requests.add(ws.url))
 page.on('pageerror',lambda e:errors.append(str(e)))
 try:
  page.goto('https://localhost:18766/');wait_js(page,'window.probeReady === true')
  records.append({'version':browser.version,'userAgent':page.evaluate('navigator.userAgent'),'secureContext':page.evaluate('isSecureContext'),'page_certificate':'self-signed; ignored only in isolated browser context'})
  records.append({'case':'p256-binding','result':page.evaluate('window.checkBinding()')});save()
  for size in (() if a.checks_only else (1048576,134217728)):
   for repeat in range(3):
    begin=time.monotonic();value=page.evaluate('([n,slot])=>window.runProbe(n,slot)',[size,2 if a.browser=='chrome' else 3])
    assert value.startswith('PASS') and 'exporter_match=true' in value
    records.append({'case':'echo','bytes':size,'repeat':repeat+1,'elapsed':time.monotonic()-begin,'result':value,'active_after':page.evaluate('window.activeProbeCount()')});save();print(a.browser,size,repeat+1,'PASS',flush=True)
  if a.bulk_only:save();sys.exit(0)
  value=page.evaluate('''async()=>{try{await window.runProbe(1048576,1,true,1500);return {unexpected:true};}catch(e){return {error:String(e),active:window.activeProbeCount()};}}''')
  assert not value.get('unexpected') and value['active']==0;records.append({'case':'unknown-peer-no-data-observation','result':value});save()
  value=page.evaluate('window.checkCancellation(1)')
  records.append({'case':'cancel-active-transfer-within-1s','result':value});save()
  other=context.new_page();other.goto('https://localhost:18766/');wait_js(other,'window.probeReady === true')
  page.evaluate('window.concurrentResult=null;window.runProbe(1048576,1).then(v=>window.concurrentResult=v);void 0')
  other.evaluate('window.concurrentResult=null;window.runProbe(1048576,2).then(v=>window.concurrentResult=v);void 0')
  wait_js(page,'window.activeProbeCount() === 1');wait_js(other,'window.activeProbeCount() === 1')
  overlap=page.evaluate('window.activeProbeCount() === 1 && window.concurrentResult === null') and other.evaluate('window.activeProbeCount() === 1 && window.concurrentResult === null')
  assert overlap,'probes did not overlap'
  wait_js(page,'window.concurrentResult !== null');wait_js(other,'window.concurrentResult !== null')
  result1=page.evaluate('window.concurrentResult');result2=other.evaluate('window.concurrentResult')
  assert result1.startswith('PASS') and result2.startswith('PASS');records.append({'case':'two-tabs-distinct-identities','overlap_observed':overlap,'results':[result1,result2]});other.close();save()
 finally:save();context.close();browser.close();shutil.rmtree(profile,ignore_errors=True)
