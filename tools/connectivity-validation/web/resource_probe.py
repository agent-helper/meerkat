#!/usr/bin/env python3
"""Local TLS server lifetime evidence, isolated browser only."""
import argparse,json,pathlib,time,os,tempfile,shutil,signal,subprocess
pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw').mkdir(parents=True,exist_ok=True)
from playwright.sync_api import sync_playwright
p=argparse.ArgumentParser();p.add_argument('browser',choices=['chrome','firefox']);p.add_argument('--freeze-only',action='store_true');a=p.parse_args()
logs=pathlib.Path('/tmp/meerkat-g0-resources');records=[]
out=pathlib.Path(__file__).resolve().parents[1]/'results/raw'/('resources-'+a.browser+'.json')
if a.freeze_only and out.exists():records=json.loads(out.read_text())
def events(name):
 result=[]
 for line in (logs/(name+'.log')).read_text().splitlines():
  try: result.append(json.loads(line))
  except ValueError: pass
 return result
def inventory():
 counts={k:0 for k in ['host_task','host_connection','host_stream']}
 for e in events('host'):
  if e.get('event') in ('resource_open','resource_drop'):counts[e['kind']]+=1 if e['event']=='resource_open' else -1
 return counts
def drained():
 deadline=time.monotonic()+45
 while any(inventory().values()):
  if time.monotonic()>deadline:raise AssertionError(inventory())
  time.sleep(.1)
 return inventory()
def wait(page, expression):
 deadline=time.monotonic()+30
 while not page.evaluate(expression):
  if time.monotonic()>deadline:raise TimeoutError(expression)
  page.wait_for_timeout(50)
def load(page):
 page.goto('https://localhost:18766/');wait(page,'window.probeReady === true')
def active(page):
 page.evaluate('window.result=null;window.runProbe(134217728).then(v=>window.result=v,e=>window.result=String(e));void 0')
 wait(page,'window.probeBytes()>0 && window.activeProbeCount()>0')
 assert inventory()['host_stream']>0
with sync_playwright() as pw:
 profile=tempfile.mkdtemp(prefix='meerkat-resource-',dir='/private/tmp')
 browser=None
 if a.browser=='chrome':
  browser=pw.chromium.launch(channel='chrome');ctx=browser.new_context(ignore_https_errors=True)
 else:ctx=pw.firefox.launch_persistent_context(profile,headless=True,ignore_https_errors=True,env={**os.environ,'MOZ_APP_DATA':profile+'/app','MOZ_LOCAL_APP_DATA':profile+'/local'})
 try:
  for repeat in range(0 if a.freeze_only else 3):
   page=ctx.new_page();load(page);active(page);begin=time.monotonic();page.close()
   counts=drained();records.append({'case':'close','repeat':repeat+1,'drain_ms':(time.monotonic()-begin)*1000,'host':counts})
   out.write_text(json.dumps(records,indent=2))
  for repeat in range(3):
   page=ctx.new_page();load(page);active(page)
   if a.browser=='chrome':
    cdp=ctx.new_cdp_session(page);cdp.send('Page.setWebLifecycleState',{'state':'frozen'});time.sleep(15);frozen=inventory();cdp.send('Page.setWebLifecycleState',{'state':'active'})
    mechanism='CDP page lifecycle frozen'
   else:
    # The profile is unique to this harness. Suspend its Firefox parent process,
    # not a user browser; this is process suspension, not a claimed page API.
    rows=subprocess.check_output(['ps','-axo','pid=,command='],text=True).splitlines()
    ids=[int(row.strip().split(None,1)[0]) for row in rows if profile in row and '-profile' in row]
    parents={int(row.split()[0]):int(row.split()[1]) for row in subprocess.check_output(['ps','-axo','pid=,ppid='],text=True).splitlines()}
    roots=[pid for pid in ids if parents.get(pid) not in ids]
    assert len(roots)==1,roots
    pid=roots[0]
    tree={pid}
    rows=subprocess.check_output(['ps','-axo','pid=,ppid='],text=True).splitlines()
    pairs=[tuple(map(int,row.split())) for row in rows]
    while True:
     expanded=tree|{child for child,parent in pairs if parent in tree}
     if expanded==tree:break
     tree=expanded
    stopped=[]
    try:
     for child in sorted(tree):os.kill(child,signal.SIGSTOP);stopped.append(child)
     time.sleep(15);frozen=inventory()
    finally:
     for child in stopped:
      try:os.kill(child,signal.SIGCONT)
      except ProcessLookupError:pass
    mechanism='isolated Firefox process tree SIGSTOP/SIGCONT (OS suspension)'
   page.evaluate('window.cancelProbe()');wait(page,'window.result !== null');counts=drained()
   result=page.evaluate('window.runProbe(1048576)');assert result.startswith('PASS'),result
   page.close();drained();records.append({'case':'freeze-resume','repeat':repeat+1,'mechanism':mechanism,'while_frozen':frozen,'after_cancel':counts,'reconnect':result})
   out.write_text(json.dumps(records,indent=2))
  print(json.dumps(records))
 finally:
  ctx.close()
  if browser:browser.close()
  shutil.rmtree(profile,ignore_errors=True)
  out.write_text(json.dumps(records,indent=2))
