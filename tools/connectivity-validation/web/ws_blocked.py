"""Verify real WSS HTTP rejection and bounded client failure in isolated Chrome."""
import json,pathlib,time
pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw').mkdir(parents=True,exist_ok=True)
from playwright.sync_api import sync_playwright
records=[]
with sync_playwright() as p:
 b=p.chromium.launch(channel='chrome',headless=True);c=b.new_context(ignore_https_errors=True);page=c.new_page();page.goto('https://localhost:18766/');page.wait_for_timeout(1000)
 d=c.new_cdp_session(page);d.send('Network.enable');errors=[];responses=[]
 d.on('Network.webSocketFrameError',lambda e:errors.append(e.get('errorMessage')))
 d.on('Network.webSocketHandshakeResponseReceived',lambda e:responses.append(e['response']['status']))
 for n in range(3):
  old=len(errors);begin=time.monotonic()
  result=page.evaluate('''async()=>{const {probe}=await import('/pkg/meerkat_browser_probe.js');const c=await(await fetch('/web-config')).json();try{return {unexpected:await probe(c.id,'https://localhost:18766/',1048576,crypto.getRandomValues(new Uint8Array(32)),2000)}}catch(e){return {error:String(e),active:window.activeProbeCount()}}}''')
  elapsed=time.monotonic()-begin;observed=errors[old:]
  assert 'error' in result and result['active']==0 and elapsed<7 and any('404' in e for e in observed),(result,elapsed,observed)
  records.append({'repeat':n+1,'elapsed':elapsed,'result':result,'websocket_errors':observed,'http_status':responses[:]})
 b.close()
(pathlib.Path(__file__).resolve().parents[1]/'results/raw/browser-ws-blocked.json').write_text(json.dumps(records,indent=2));print('WebSocket HTTP404 rejection + bounded failure 3/3 PASS')
