#!/usr/bin/env python3
import json,time,pathlib,tempfile,os,shutil,sys,subprocess
pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw').mkdir(parents=True,exist_ok=True)
from playwright.sync_api import sync_playwright
kind=sys.argv[1];records=[]
with sync_playwright() as p:
 profile=tempfile.mkdtemp(prefix='meerkat-mem-',dir='/private/tmp');browser=None
 if kind=='chrome':
  browser=p.chromium.launch(channel='chrome');ctx=browser.new_context(ignore_https_errors=True)
 else:ctx=p.firefox.launch_persistent_context(profile,headless=True,ignore_https_errors=True,env={**os.environ,'MOZ_APP_DATA':profile+'/app','MOZ_LOCAL_APP_DATA':profile+'/local'})
 try:
  page=ctx.new_page();start=time.monotonic();page.goto('https://localhost:18766/')
  while not page.evaluate('window.probeReady===true'):page.wait_for_timeout(50)
  load_ms=(time.monotonic()-start)*1000
  cdp=browser.new_browser_cdp_session() if browser else None
  def process_rss():
   rows=[line.strip().split(None,3) for line in subprocess.check_output(['ps','-axo','pid=,ppid=,rss=,command='],text=True).splitlines()]
   if cdp:
    ids={int(item['id']) for item in cdp.send('SystemInfo.getProcessInfo')['processInfo']}
   else:
    ids={int(row[0]) for row in rows if len(row)==4 and profile in row[3]}
    while True:
     expanded=ids|{int(row[0]) for row in rows if int(row[1]) in ids}
     if expanded==ids:break
     ids=expanded
   values={int(row[0]):int(row[2])*1024 for row in rows if int(row[0]) in ids}
   assert values,'no isolated browser processes'
   return sum(values.values())
  for repeat in range(int(sys.argv[2]) if len(sys.argv)>2 else 3):
   before=page.evaluate('window.probeMemoryBytes()');rss_before=process_rss();rss_peak=rss_before;start=time.monotonic()
   page.evaluate('window.result=null;window.runProbe(134217728,'+str(3 if kind=='firefox' else 1)+').then(v=>window.result=v,e=>window.result=String(e));void 0')
   peak=before
   while page.evaluate('window.result===null'):
    peak=max(peak,page.evaluate('window.probeMemoryBytes()'));rss_peak=max(rss_peak,process_rss())
    if time.monotonic()-start>120:raise TimeoutError('bulk')
    page.wait_for_timeout(250)
   result=page.evaluate('window.result');assert result.startswith('PASS'),result
   records.append({'repeat':repeat+1,'load_ms':load_ms,'elapsed_ms':(time.monotonic()-start)*1000,'process_rss_sum_before':rss_before,'process_rss_sum_peak_sampled':rss_peak,'process_rss_sum_after':process_rss(),'wasm_before':before,'wasm_peak_sampled':peak,'wasm_after':page.evaluate('window.probeMemoryBytes()'),'result':result})
  suffix='-gc' if 'gc' in sys.argv[3:] else ''
  if suffix:
   observation={'rss_after_bulk':process_rss(),'wasm_after_bulk':page.evaluate('window.probeMemoryBytes()')}
   page.wait_for_timeout(30000)
   observation['rss_after_idle_30s']=process_rss()
   try:
    page.request_gc();page.wait_for_timeout(5000);observation['gc']='requested'
   except Exception as error:observation['gc']=str(error)
   observation['rss_after_gc']=process_rss();observation['wasm_after_gc']=page.evaluate('window.probeMemoryBytes()')
   pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw/gc-'+kind+'.json').write_text(json.dumps(observation,indent=2))
  print(json.dumps(records));pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw/performance-'+kind+suffix+'.json').write_text(json.dumps(records,indent=2))
 finally:
  ctx.close()
  if browser:browser.close()
  shutil.rmtree(profile,ignore_errors=True)
