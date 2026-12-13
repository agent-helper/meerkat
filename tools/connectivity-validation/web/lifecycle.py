#!/usr/bin/env python3
"""Browser policy/lifecycle observations; JS registry is not a Rust task census."""
import argparse, json, os, pathlib, shutil, tempfile, time
pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw').mkdir(parents=True,exist_ok=True)
from playwright.sync_api import sync_playwright
from access_evidence import assert_denied,audit_checkpoint

p=argparse.ArgumentParser(); p.add_argument('browser', choices=['chrome','firefox']); a=p.parse_args()
out=pathlib.Path(__file__).resolve().parents[1]/'results/raw'/('lifecycle-'+a.browser+'.json')
records=[]
def save(): out.write_text(json.dumps(records,indent=2))
def loaded(page, url='https://localhost:18766/'):
    page.goto(url)
    deadline=time.monotonic()+30
    while not page.evaluate('window.probeReady === true'):
        if time.monotonic()>deadline: raise TimeoutError('Wasm load')
        time.sleep(.1)
    page.evaluate("slot=>{const run=window.runProbe;window.runProbe=(bytes,ignored,wrong,deadline)=>run(bytes,slot,wrong,deadline)}",3 if a.browser=="firefox" else 1)

with sync_playwright() as p:
    profile=tempfile.mkdtemp(prefix='meerkat-lifecycle-',dir='/private/tmp')
    if a.browser=='chrome':
        browser=p.chromium.launch(channel='chrome',headless=True); context=browser.new_context(ignore_https_errors=True)
    else:
        context=p.firefox.launch_persistent_context(profile,headless=True,ignore_https_errors=True,env={**os.environ,'MOZ_APP_DATA':profile+'/app','MOZ_LOCAL_APP_DATA':profile+'/local'}); browser=context.browser
    try:
        for repeat in range(1,4):
            page=context.new_page(); loaded(page,'https://127.0.0.1:18766/')
            checkpoint=audit_checkpoint()
            denied=page.evaluate('window.denialProbe("origin",'+str(3 if a.browser=='firefox' else 1)+')')
            denied['relay_decision']=assert_denied(denied,'origin_not_allowed',checkpoint)
            records.append({'case':'unapproved-origin','repeat':repeat,'result':denied}); save();page.close()
            page=context.new_page();loaded(page)
            checkpoint=audit_checkpoint()
            unknown=page.evaluate('window.denialProbe("identity",'+str(3 if a.browser=='firefox' else 1)+')')
            unknown['relay_decision']=assert_denied(unknown,'not_allowlisted',checkpoint)
            records.append({'case':'unallowlisted-identity','repeat':repeat,'result':unknown}); save()
            good=page.evaluate('window.runProbe(1048576,1)');assert good.startswith('PASS'),good
            sockets=[];page.on('websocket',lambda ws:sockets.append(ws))
            page.evaluate('window.pending=window.runProbe(134217728,1).catch(e=>String(e));void 0')
            deadline=time.monotonic()+10
            while not sockets:
                if time.monotonic()>deadline:raise TimeoutError('WebSocket open')
                page.wait_for_timeout(50)
            page.wait_for_timeout(300);page.close()
            # The page target is gone; transport/task cleanup requires server-side
            # instrumentation, so don't promote an event observation to a leak proof.
            records.append({'case':'close-active-page','repeat':repeat,'page_closed':page.is_closed(),'ws_closed_events':[ws.is_closed() for ws in sockets],'resource_proof':'page only; Rust task/socket inventory unavailable'});save()
            page=context.new_page();loaded(page);result=page.evaluate('window.runProbe(1048576,1)');assert result.startswith('PASS'),result
            records.append({'case':'new-page-after-close','repeat':repeat,'result':result});save();page.close()
        if a.browser=='chrome':
            page=context.new_page();loaded(page)
            page.evaluate('window.freezeResult=null;window.runProbe(134217728,1).then(v=>window.freezeResult=v,e=>window.freezeResult=String(e));void 0')
            page.wait_for_timeout(500);cdp=context.new_cdp_session(page)
            cdp.send('Page.setWebLifecycleState',{'state':'frozen'});time.sleep(15)
            cdp.send('Page.setWebLifecycleState',{'state':'active'})
            page.evaluate('window.cancelProbe()')
            deadline=time.monotonic()+10
            while page.evaluate('window.freezeResult === null'):
                if time.monotonic()>deadline:raise TimeoutError('resume cancellation')
                page.wait_for_timeout(100)
            r={'pending_result':page.evaluate('window.freezeResult'),'active':page.evaluate('window.activeProbeCount()')}
            assert r['active']==0,r
            good=page.evaluate('window.runProbe(1048576,1)');assert good.startswith('PASS'),good
            records.append({'case':'cdp-freeze-15s-resume-cancel-reconnect','repeat':1,'result':r,'reconnect':good,'resource_proof':'JS registry only'});save()
        else:
            records.append({'case':'freeze','status':'BLOCKED','reason':'No genuine Firefox page-freeze control in this harness; background tab is not suspension'});save()
        print(a.browser,'policy/lifecycle observations completed',flush=True)
    finally:
        save();context.close();browser.close();shutil.rmtree(profile,ignore_errors=True)
