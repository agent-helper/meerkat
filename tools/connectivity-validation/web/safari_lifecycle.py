#!/usr/bin/env python3
"""Actual Safari automation session; ephemeral key slot 2, no user tabs."""
import json,pathlib,time,urllib.request,sys
pathlib.Path(__file__).resolve().parents[1].joinpath('results/raw').mkdir(parents=True,exist_ok=True)
from access_evidence import assert_denied,audit_checkpoint
tabs_only="--two-tabs-only" in sys.argv
sid=json.load(open('/tmp/meerkat-safari-session.json'))['value']['sessionId']
base='http://localhost:18769/session/'+sid
out=pathlib.Path(__file__).resolve().parents[1]/('results/raw/two-tabs-safari.json' if tabs_only else 'results/raw/lifecycle-safari.json');records=[]
def request(path,data=None,method='POST'):
    raw=None if data is None else json.dumps(data).encode()
    r=urllib.request.Request(base+path,data=raw,headers={'Content-Type':'application/json'},method=method)
    return json.load(urllib.request.urlopen(r,timeout=60))['value']
def sync(code):return request('/execute/sync',{'script':code,'args':[]})
def evaluate(expression):
    return request('/execute/async',{'script':'const done=arguments[arguments.length-1];Promise.resolve('+expression+').then(v=>done({value:v}),e=>done({error:String(e)}));','args':[]})
def save():out.write_text(json.dumps(records,indent=2))
def load(url='https://localhost:18766/'):
    request('/url',{'url':url});deadline=time.monotonic()+20
    while not sync('return window.probeReady === true'):
        if time.monotonic()>deadline:raise TimeoutError('Wasm load')
        time.sleep(.1)
request('/timeouts',{'script':45000,'pageLoad':30000})
try:
    for repeat in ([] if tabs_only else range(1,4)):
        load('https://127.0.0.1:18766/')
        checkpoint=audit_checkpoint()
        denied=evaluate('window.denialProbe("origin",2)')['value']
        denied['relay_decision']=assert_denied(denied,'origin_not_allowed',checkpoint)
        records.append({'case':'unapproved-origin','repeat':repeat,**denied});save()
        load()
        wrong=evaluate('window.runProbe(1048576,2,true,1500)');assert 'error' in wrong,wrong
        records.append({'case':'unknown-peer','repeat':repeat,**wrong});save()
        checkpoint=audit_checkpoint()
        unknown=evaluate('window.denialProbe("identity",2)')['value']
        unknown['relay_decision']=assert_denied(unknown,'not_allowlisted',checkpoint)
        records.append({'case':'unallowlisted-identity','repeat':repeat,**unknown});save()
        cancel=evaluate('window.checkCancellation(2)')
        assert 'value' in cancel,cancel
        records.append({'case':'cancel-active-transfer-within-1s','repeat':repeat,**cancel});save()
        original=request('/window',method='GET');new=request('/window/new',{'type':'tab'})['handle'];request('/window',{'handle':new});load()
        sync('window.runProbe(134217728,2).catch(()=>{});return true');time.sleep(.5)
        request('/window',method='DELETE');request('/window',{'handle':original})
        result=evaluate('window.runProbe(1048576,2)');assert result.get('value','').startswith('PASS'),result
        records.append({'case':'close-tab-and-reconnect','repeat':repeat,**result,'resource_proof':'closed browser window; Rust task/socket inventory unavailable'});save()
    for repeat in range(1,4):
        load();original=request('/window',method='GET')
        new=request('/window/new',{'type':'tab'})['handle'];request('/window',{'handle':new});load()
        request('/window',{'handle':original});sync('window.tabResult=window.runProbe(1048576,1);return true')
        request('/window',{'handle':new});sync('window.tabResult=window.runProbe(1048576,2);return true')
        time.sleep(.2)
        second_active=sync('return window.activeProbeCount() === 1')
        request('/window',{'handle':original});first_active=sync('return window.activeProbeCount() === 1')
        assert first_active and second_active,'no overlap observed'
        request('/window',{'handle':new});second=evaluate('window.tabResult')
        request('/window',method='DELETE');request('/window',{'handle':original})
        first=evaluate('window.tabResult')
        assert first.get('value','').startswith('PASS') and second.get('value','').startswith('PASS'),(first,second)
        records.append({'case':'two-tabs-distinct-identities','repeat':repeat,'overlap_observed':first_active and second_active,'results':[first,second]});save()
    records.append({'case':'freeze','status':'BLOCKED','reason':'Safari WebDriver has no genuine page-freeze API; no suspension claim'});save()
    print('Safari lifecycle/policy checks complete')
finally:save()
