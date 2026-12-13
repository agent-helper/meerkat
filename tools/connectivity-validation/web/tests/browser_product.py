#!/usr/bin/env python3
"""Actual Host DESKTOP/private-relay checkpoint. No default Host or OS TLS changes."""
import argparse
import base64
import json
import hashlib
import os
import pathlib
import select
import signal
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.request
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / 'tools/connectivity-validation'))
from report_privacy import public_report

WEB = ROOT / 'tools/connectivity-validation/web'

class RunDeadline:
    """Main-thread POSIX watchdog raises into normal try/finally, never kills it."""
    def __init__(self,seconds):
        self.seconds=seconds
        self.armed=False
    def __enter__(self):
        if not hasattr(signal,'setitimer'):
            raise RuntimeError('cleanup-safe runner deadlines require POSIX interval timers')
        self.previous_handler=signal.getsignal(signal.SIGALRM)
        self.previous_timer=signal.getitimer(signal.ITIMER_REAL)
        self.started=time.monotonic()
        def expired(_signal,_frame):
            raise TimeoutError('isolated runner deadline exceeded')
        signal.signal(signal.SIGALRM,expired)
        duration=min(self.seconds,self.previous_timer[0]) if self.previous_timer[0] else self.seconds
        signal.setitimer(signal.ITIMER_REAL,duration)
        self.armed=True
        return self
    def __exit__(self,*_):
        if not self.armed:return
        signal.setitimer(signal.ITIMER_REAL,0)
        signal.signal(signal.SIGALRM,self.previous_handler)
        remaining=max(.000001,self.previous_timer[0]-(time.monotonic()-self.started)) if self.previous_timer[0] else 0
        signal.setitimer(signal.ITIMER_REAL,remaining,self.previous_timer[1])
        self.armed=False

def bounded_call(work,seconds):
    with RunDeadline(seconds):
        return work()

def ready(proc, timeout=25):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if select.select([proc.stdout], [], [], .1)[0]:
            line = proc.stdout.readline()
            if not line:
                raise RuntimeError('fixture exited before readiness')
            return line
    raise TimeoutError('fixture readiness')

class Safari:
    def __init__(self, port):
        self.base = f'http://127.0.0.1:{port}'
        self.sid = None
        result = self.call('/session', {'capabilities': {'alwaysMatch': {'browserName': 'safari', 'acceptInsecureCerts': True}}})
        self.sid = result['sessionId']
        self.version = result['capabilities']['browserVersion']
    def call(self, path, data=None, method='POST'):
        url = self.base + (('/session/' + self.sid) if self.sid else '') + path
        req = urllib.request.Request(url, data=None if data is None else json.dumps(data).encode(), headers={'Content-Type': 'application/json'}, method=method)
        try:
            with urllib.request.urlopen(req, timeout=45) as response:
                value = json.load(response)['value']
        except urllib.error.HTTPError as error:
            detail = json.load(error).get('value', {})
            raise RuntimeError('Safari WebDriver: ' + detail.get('message', 'session failed')) from None
        if isinstance(value, dict) and value.get('error'):
            raise RuntimeError('Safari WebDriver: ' + value['error'])
        return value
    def goto(self, url):
        self.call('/url', {'url': url})
    def evaluate(self, script, arg=None):
        result = self.call('/execute/async', {'script': 'const done=arguments[arguments.length-1];Promise.resolve((' + script + ')(arguments[0])).then(v=>done({value:v}),e=>done({error:String(e)}));', 'args': [arg]})
        if 'error' in result:
            raise RuntimeError(result['error'])
        return result.get('value')
    def wait_ready(self):
        deadline = time.monotonic() + 25
        while not self.evaluate('()=>window.peerValidationReady===true'):
            if time.monotonic() > deadline:
                raise TimeoutError('Safari page/Wasm readiness')
            time.sleep(.1)
    def close(self):
        if self.sid:
            self.call('', method='DELETE')
            self.sid = None

def invitation_forms(fixture):
    if not fixture:
        return []
    token = fixture['pairing']['invitation']
    raw = base64.urlsafe_b64decode(token+'='*((-len(token))%4))
    link = fixture['pairingLink']
    payload = link.split('#',1)[1]
    values = {token,raw.hex(),raw.hex().upper(),link,payload,
              base64.b32encode(raw).decode(),base64.b32encode(raw).decode().rstrip('='),
              base64.b64encode(raw).decode(),base64.b64encode(raw).decode().rstrip('='),
              base64.urlsafe_b64encode(raw).decode(),str(list(raw)),json.dumps(list(raw),separators=(',',':'))}
    values.update(urllib.parse.quote(value,safe='') for value in list(values))
    for previous in fixture.get('previousFixtures',[]):
        values.update(invitation_forms(previous))
    return sorted((value for value in values if value),key=len,reverse=True)


def sanitize(value, forms):
    if isinstance(value,str):
        for secret in forms:
            value = value.replace(secret,'[redacted]')
        return value
    if isinstance(value,dict):
        return {sanitize(key,forms):sanitize(item,forms) for key,item in value.items()}
    if isinstance(value,(list,tuple)):
        return [sanitize(item,forms) for item in value]
    return value


def finish_run(result, tmp, processes, closers, fixture, output, network=None):
    """Reap children even if every browser closer fails; persist only sanitized data."""
    errors = []
    try:
        forms = invitation_forms(fixture)
    except Exception:
        fixture = None
        forms = []
        result = {'status':'FAIL','reason':'invalid invitation metadata'}
        errors.append('invitation metadata unavailable')
    def error(name, failure):
        # Sanitize BEFORE truncating: a truncated token cannot be matched later.
        detail = str(failure) if fixture else '[diagnostic omitted without invitation metadata]'
        errors.append(sanitize(name+': '+type(failure).__name__+': '+detail,forms)[:1000])
    try:
        for name, close in closers:
            try:
                close()
            except Exception as failure:
                error(name,failure)
    finally:
        # The browser driver is not the owner of these processes. No closer or
        # individual process/log failure may skip the remaining wait operations.
        for proc,log in reversed(processes):
            try:
                if proc.poll() is None:
                    if proc.stdin:
                        try:
                            proc.stdin.write('stop\n');proc.stdin.flush();proc.wait(timeout=20)
                        except (OSError,subprocess.TimeoutExpired):
                            pass
                    if proc.poll() is None:
                        proc.send_signal(signal.SIGINT)
                        try:
                            proc.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            proc.kill();proc.wait(timeout=5)
                else:
                    proc.wait(timeout=0)
            except Exception as failure:
                error('child',failure)
                try:
                    proc.kill();proc.wait(timeout=5)
                except Exception as failure:
                    error('child forced wait',failure)
            finally:
                for pipe_name in ('stdin','stdout'):
                    pipe=getattr(proc,pipe_name,None)
                    if pipe:
                        try: pipe.close()
                        except Exception as failure: error('child '+pipe_name+' close',failure)
                try:
                    log.flush()
                except Exception as failure:
                    error('log flush',failure)
        try:
            logs = {path.name:path.read_text(errors='replace') for path in sorted(tmp.glob('*.log'))}
            hits = [name for name,contents in logs.items() if any(secret in contents for secret in forms)]
            result['secretLogHits'] = hits
            if hits:
                result['status'] = 'FAIL'
            # Never copy unsanitized diagnostics into the result, including on
            # the very secret-log regression this check exists to detect.
            result['hostDiagnostics'] = sanitize(logs.get('host.log',''),forms)[-2000:] if fixture else '[omitted without invitation metadata]'
            audit = []
            if fixture:
                for line in logs.get('relay.log','').splitlines():
                    if line.startswith('{'):
                        try:
                            event = json.loads(line)
                            if not isinstance(event,dict): raise ValueError('audit object required')
                            audit.append(sanitize(event,forms))
                        except (ValueError,TypeError):
                            error('audit',ValueError('invalid structured audit event'))
            result['relayAudit'] = audit
            ledger = {}
            for event in audit:
                if event.get('event') in ('relay_open','relay_drop'):
                    key = str(event.get('endpoint_id'))+'|'+str(event.get('connection_id'))
                    ledger[key] = ledger.get(key,0)+(1 if event['event']=='relay_open' else -1)
            result['relayConnectionsAfterShutdown'] = sum(ledger.values())
            if any(ledger.values()): result['status'] = 'FAIL'
        except Exception as failure:
            error('diagnostics',failure)
        finally:
            for _,log in processes:
                try:
                    log.close()
                except Exception as failure:
                    error('log close',failure)
            if errors:
                result['status'] = 'FAIL'
                result['cleanupErrors'] = errors
            cleaned = public_report(sanitize(result,forms), network)
            pathlib.Path(output).write_text(json.dumps(cleaned,indent=2)+'\n')
    return cleaned


def run(args, adapter=None):
    result = {'case': 'browser-relay', 'checkpoint': '10b DESKTOP same-connection resources' , 'browser': args.browser, 'status': 'BLOCKED'}
    result['sourceSHA256'] = {str(path.relative_to(ROOT)):hashlib.sha256(path.read_bytes()).hexdigest() for path in [WEB/'peer-validation.mjs',WEB/'src/transport.mjs',WEB/'src/pairing.mjs',WEB/'src/desktop.mjs',WEB/'src/desktop.rs',WEB/'src/lib.rs',WEB/'src/peer.rs',WEB/'src/resource.rs',WEB/'src/memory.rs',WEB/'src/resources.mjs',WEB/'src/budget.mjs',WEB/'src/protocol.mjs',WEB/'peer_serve.py',WEB/'tests/browser_product.py',ROOT/'proto/fixtures/connectivity/invalid-endpoint.json',WEB/'pkg/meerkat_browser_probe.js',WEB/'pkg/meerkat_browser_probe_bg.wasm']}
    stage = 'fixtures'
    processes = []
    browser = context = safari = playwright = None
    watchdog=RunDeadline(min(300,getattr(args,'deadline_seconds',300)))
    started=time.monotonic()
    result['runnerDeadlineSeconds']=watchdog.seconds
    with tempfile.TemporaryDirectory(prefix='meerkat-task10a-', dir='/private/tmp') as temporary:
        tmp = pathlib.Path(temporary)
        (tmp/'allowlist').write_text('')
        def start(command, name, stdin=False, extra_env=None):
            log = open(tmp/(name+'.log'), 'w+')
            proc = subprocess.Popen(command, stdin=subprocess.PIPE if stdin else subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=log, text=True, env={**os.environ, 'RUST_LOG': '', **(extra_env or {})})
            processes.append((proc, log))
            return proc
        try:
            watchdog.__enter__()
            if adapter:
                relay_url,page_url,host,fixture=adapter.setup(tmp,start)
                result.update(adapter.evidence)
                for source in [WEB/'tests/browser_linux_product.py',ROOT/'tools/connectivity-validation/cross_host.py']:
                    result['sourceSHA256'][str(source.relative_to(ROOT))]=hashlib.sha256(source.read_bytes()).hexdigest()
            else:
                subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', str(tmp/'key.pem'), '-out', str(tmp/'cert.pem'), '-days', '1', '-subj', '/CN=localhost', '-addext', 'subjectAltName=DNS:localhost,IP:127.0.0.1', '-addext', 'basicConstraints=critical,CA:FALSE'], check=True, capture_output=True)
                subprocess.run(['openssl', 'x509', '-in', str(tmp/'cert.pem'), '-outform', 'DER', '-out', str(tmp/'cert.der')], check=True, capture_output=True)
                relay_url = 'https://127.0.0.1:19053/'
                page_url = 'https://localhost:19052/peer-validation.html'
                relay = start([str(ROOT/'target/debug/peer-probe'), 'tls-relay', '127.0.0.1:19053', str(tmp/'cert.pem'), str(tmp/'key.pem'), str(tmp/'allowlist'), 'https://localhost:19052'], 'relay')
                ready(relay)
                server = start(['python3', str(WEB/'peer_serve.py'), '--cert', str(tmp/'cert.pem'), '--tls-key', str(tmp/'key.pem'), '--relay', relay_url], 'page')
                # Readiness is an unauthenticated loopback TLS request, never a secret URL.
                for _ in range(100):
                    try:
                        urllib.request.urlopen(page_url, context=ssl._create_unverified_context(), timeout=.5).close()
                        break
                    except OSError:
                        time.sleep(.05)
                host = start([str(ROOT/'target/debug/examples/peer-mobile-harness'), '--private-output', str(tmp/'host.json'), '--relay', relay_url, '--relay-ca-der', str(tmp/'cert.der'), '--lifetime-seconds', '300'], 'host', True)
                ready(host)
                fixture = json.loads((tmp/'host.json').read_text())
                # Model discovery runs without a conversation in the isolated Agent
                # root. The reused fake app-server requires cwd/mode at startup;
                # harness project/mode alone covers conversation tests, not this read.
                provider_root = pathlib.Path(fixture['configDir']).parent/'agents'
                assert provider_root.is_dir()
                (provider_root/'mode').write_text('approval')
            import base64
            endpoint = base64.urlsafe_b64decode(fixture['pairing']['binding']['endpointId']+'=')
            if adapter: adapter.admit(endpoint.hex())
            else: (tmp/'allowlist').write_text(endpoint.hex()+'\n')
            stage = 'browser-start'
            if args.browser == 'safari':
                driver = start(['/usr/bin/safaridriver', '--port', '19054'], 'safari')
                time.sleep(.3)
                result['installedVersion'] = subprocess.run(['/usr/bin/safaridriver','--version'],capture_output=True,text=True,check=True).stdout.strip()
                safari = Safari(19054)
                page = safari
                result['version'] = safari.version
                page.goto(page_url+'#'+fixture['pairingLink'].split('#',1)[1])
                page.wait_ready()
            else:
                from playwright.sync_api import sync_playwright
                playwright = sync_playwright().start()
                if args.browser == 'chrome':
                    browser = playwright.chromium.launch(channel='chrome', headless=True)
                    context = browser.new_context(ignore_https_errors=True)
                else:
                    profile = tmp/'firefox-profile'
                    profile.mkdir()
                    context = playwright.firefox.launch_persistent_context(str(profile), headless=True, ignore_https_errors=True, env={**os.environ, 'MOZ_APP_DATA':str(profile/'app-data'), 'MOZ_LOCAL_APP_DATA':str(profile/'local-data')})
                    browser = context.browser
                page = context.new_page()
                page.set_default_timeout(35_000)
                requests, errors = [], []
                page.on('request', lambda r: requests.append(r.url))
                page.on('websocket', lambda w: requests.append(w.url))
                page.on('pageerror', lambda e: errors.append(str(e)))
                page.goto(page_url+'#'+fixture['pairingLink'].split('#',1)[1])
                page.wait_for_function('()=>window.peerValidationReady===true')
                result['version'] = browser.version
            stage = 'validation'
            vectors = json.loads((ROOT/'proto/fixtures/connectivity/pairing.json').read_text())
            vector_result = page.evaluate('''async fixture=>{
              const p=await import('./src/pairing.mjs');let count=0;
              for(const [group,parse] of [['cases',p.parseInvitationJSON],['recordCases',p.parsePublicRecord]])for(const c of fixture[group]){
                let accepted=false;try{await parse(c.json);accepted=true;}catch{}if(accepted!==c.accept)throw new Error('shared fixture failed');count++;
              }
              for(const c of fixture.bindingUpdates){const r=await p.parsePublicRecord(JSON.stringify(c.currentRecord));let accepted=false;try{await p.updateBinding(r,c.candidateBinding);accepted=true;}catch{}if(accepted!==c.accept)throw new Error('binding update failed');count++;}
              return count;
            }''', vectors)
            assert vector_result == 97
            result['sharedV2Vectors'] = vector_result
            compact_vectors = json.loads((ROOT/'proto/fixtures/connectivity/compact-pairing.json').read_text())
            compact_result = page.evaluate('''async fixture=>{
              const p=await import('./src/pairing.mjs');
              const bytes=s=>Uint8Array.from(atob(s.replaceAll('-','+').replaceAll('_','/')),c=>c.charCodeAt(0));
              const same=(a,b)=>a.length===b.length&&a.every((v,i)=>v===b[i]);
              for(const c of fixture.cases){
                const parsed=await p.parsePairingLink(c.link);
                const trusted=p.trustInvitation(parsed,'authenticated-export');
                if(!same(trusted.pin.endpointID,bytes(c.binding.endpointId))||!same(trusted.invitation,bytes(c.invitation))
                   ||JSON.stringify(parsed.relays)!==JSON.stringify(c.relays)
                   ||parsed.addresses.length!==c.addresses.length
                   ||parsed.addresses.some((route,i)=>route.host!==c.addresses[i].host||route.port!==c.addresses[i].port))
                  throw new Error('compact pairing fixture failed');
                trusted.invitation.fill(0);
              }
              return fixture.cases.length;
            }''', compact_vectors)
            assert compact_result == len(compact_vectors['cases'])
            result['compactPairingVectors'] = compact_result
            invalid_point = json.loads((ROOT/'proto/fixtures/connectivity/invalid-endpoint.json').read_text())
            invalid_result = page.evaluate('''async fixture=>{
              const p=await import('./src/pairing.mjs'),w=await import('./pkg/meerkat_browser_probe.js'),{verifySignature}=await import('./src/identity.mjs');
              const bytes=s=>Uint8Array.from(atob(s.replaceAll('-','+').replaceAll('_','/')),c=>c.charCodeAt(0));
              const message=Uint8Array.from(fixture.messageHex.match(/../g),s=>parseInt(s,16));
              const b=fixture.candidateBinding;
              if(w.peer_valid_endpoint(bytes(b.endpointId)))throw new Error('invalid point primitive accepted');
              const validSignature=await verifySignature(bytes(b.publicKey),message,bytes(b.signature));
              if(!validSignature)throw new Error('regression signature invalid');
              const reject=async work=>{try{await work();return false;}catch{return true;}};
              const invitation=await reject(()=>p.parseInvitationJSON(JSON.stringify(fixture.invitation)));
              const record=await reject(()=>p.parsePublicRecord(JSON.stringify(fixture.record)));
              const current=await p.parsePublicRecord(JSON.stringify(fixture.currentRecord));
              const update=await reject(()=>p.updateBinding(current,b));
              return {validSignature,primitiveRejected:true,invitationRejected:invitation,recordRejected:record,updateRejected:update};
            }''', invalid_point)
            assert all(invalid_result.values())
            result['signedInvalidEndpoint'] = invalid_result
            # These network negatives use an all-zero synthetic invitation; the
            # actual single-use token is supplied only after admission succeeds.
            def navigate():
                page.goto('about:blank')
                page.goto(page_url+'#'+fixture['pairingLink'].split('#',1)[1])
                if safari: page.wait_ready()
                else: page.wait_for_function('()=>window.peerValidationReady===true')
            encoded = fixture['pairingLink'].split('#',1)[1]
            compact = base64.b32decode(encoded+'='*((-len(encoded))%8))
            pin = {'endpointID':list(compact[:32]),'bindingDigest':list(compact[32:64])}
            synthetic = {'pin':pin,'invitation':[0]*16}
            denied = page.evaluate('relay=>window.prepareValidationPeer(relay)', relay_url)
            denied_result = page.evaluate('''async options=>{try{await window.pairValidationPeer(options);return false;}catch{return true;}}''', synthetic)
            assert denied_result
            if adapter:
                result['admissionDenial']=adapter.denial_observation(denied['endpointID'])
            else:
                audit = [json.loads(line) for line in (tmp/'relay.log').read_text().splitlines() if line.startswith('{')]
                assert any(e.get('event')=='access_denied' and e.get('endpoint_id')==denied['endpointID'] and e.get('reason')=='not_allowlisted' for e in audit)
                result['admissionDenial'] = {'endpointID':denied['endpointID'],'serverReason':'not_allowlisted'}
            navigate()
            wrong = page.evaluate('relay=>window.prepareValidationPeer(relay)', relay_url)
            if adapter: adapter.admit(wrong['endpointID'])
            else:
                with (tmp/'allowlist').open('a') as file: file.write(wrong['endpointID']+'\n')
            badpin = {**synthetic,'pin':{**pin,'bindingDigest':[pin['bindingDigest'][0]^1,*pin['bindingDigest'][1:]]}}
            wrong_result = page.evaluate('''async options=>{try{await window.pairValidationPeer(options);return false;}catch(e){return String(e).includes('binding rejected');}}''', badpin)
            assert wrong_result
            result['wrongBindingRejected'] = True
            # Same relay, admitted endpoint, real different browser Origin.
            page.goto(page_url.replace('localhost','127.0.0.1'))
            page.wait_for_function('()=>window.peerValidationReady===true')
            origin_peer=page.evaluate('relay=>window.prepareValidationPeer(relay)',relay_url)
            if adapter:
                adapter.admit(origin_peer['endpointID'])
                adapter.before_origin_probe()
            else:
                with (tmp/'allowlist').open('a') as file: file.write(origin_peer['endpointID']+'\n')
            assert page.evaluate('async options=>{try{await window.pairValidationPeer(options);return false;}catch{return true;}}',synthetic)
            if adapter:
                result['relayWrongOrigin']=adapter.origin_observation(origin_peer['endpointID'])
            else:
                audit=[json.loads(line) for line in (tmp/'relay.log').read_text().splitlines() if line.startswith('{')]
                assert any(e.get('event')=='access_denied' and e.get('endpoint_id')==origin_peer['endpointID'] and e.get('reason')=='origin_not_allowed' for e in audit)
                result['relayWrongOrigin']={'endpointID':origin_peer['endpointID'],'serverReason':'origin_not_allowed','origin':'https://127.0.0.1:19052'}
            result['invalidHellos']=[]
            for version,frame_cap,bulk_cap,expected in [(2,1048576,4,1),(1,1048576,5,2),(1,0,4,2),(1,134217729,4,2)]:
                navigate()
                probe=page.evaluate("async()=>{const w=await import('./pkg/meerkat_browser_probe.js');window.negativeEndpoint=new w.PeerEndpoint();return window.negativeEndpoint.endpoint_id();}")
                if adapter: adapter.admit(probe)
                else:
                    with (tmp/'allowlist').open('a') as file: file.write(probe+'\n')
                rejected=page.evaluate("""async args=>{const w=await import('./pkg/meerkat_browser_probe.js'),ep=window.negativeEndpoint;
                  try{await ep.dial(args.remote,args.relay);await ep.send_control(w.validation_hello(args.version,args.frame,args.bulk));return {code:w.validation_rejection(await ep.receive_control()),proofSent:false};}
                  finally{await ep.close();ep.free();window.negativeEndpoint=null;}}
                """,{'remote':endpoint.hex(),'relay':relay_url,'version':version,'frame':frame_cap,'bulk':bulk_cap})
                assert rejected['code']==expected and rejected['proofSent'] is False
                result['invalidHellos'].append({'version':version,'maxFrameBytes':frame_cap,'maxBulkStreams':bulk_cap,**rejected})
            navigate()
            result['userAgent'] = page.evaluate('()=>navigator.userAgent')
            result['secureContext'] = page.evaluate('()=>isSecureContext')
            prepared = page.evaluate('relay=>window.prepareValidationPeer(relay)', relay_url)
            # Public EndpointId is explicitly authorized BEFORE invitation leaves
            # private runner memory and before any browser bind/dial operation.
            if adapter: adapter.admit(prepared['endpointID'])
            else:
                with (tmp/'allowlist').open('a') as file:
                    file.write(prepared['endpointID']+'\n')
            result['preauthorizedEndpointID'] = prepared['endpointID']
            paired = page.evaluate('options=>window.pairValidationPeer(options)', {'provenance': 'authenticated-export'})
            assert paired['path'] == 'relay' and paired['maxFrameBytes'] == 1048576 and paired['maxBulkStreams'] == 4
            assert paired['identity']['hostID'] == fixture['pairing']['binding']['hostId']
            result['paired'] = paired
            business = page.evaluate("async()=>{const values=await Promise.all(['snapshot','projects','models','attachment-capabilities','settings'].map(op=>window.readValidationDesktop(op)));return values;}")
            by_type = {item['result']: item for item in business}
            assert by_type['snapshot']['projects'] >= 1
            assert any(project['path'] == fixture['project'] for project in by_type['projects']['projects'])
            assert by_type['attachment-capabilities']['maxImageBytes'] == '512000'
            assert by_type['models']['result'] == 'models'
            # The first options read may explicitly report LOADING. This bounded
            # test wait observes the fixture's real asynchronous discovery; no
            # polling is added to the SDK or application.
            models = by_type['models']
            for _ in range(50):
                if models['state'] != 1: break
                time.sleep(.1)
                models = page.evaluate("()=>window.readValidationDesktop('models')")
            result['modelsReady'] = models
            assert models['state'] == 2 and models['count'] == 2
            if adapter:
                assert by_type['settings']['failure'] is None
                result['verifiedServiceRole']='owner'
            else:
                assert by_type['failure']['code'] == 'forbidden'
            result['business'] = business
            result['resources'] = page.evaluate(r"""async fixture=>{
              const downloaded=[],request={transferID:'download-legal',direction:2,totalBytes:String(fixture.imageBytes),provider:1,sessionID:fixture.imageSession,imageID:fixture.imageID};
              const r=await window.prepareValidationResource(request);let done=0;
              while(done<fixture.imageBytes){const chunk=await r.downloadChunk();if(chunk.length>65536)throw new Error('chunk too big');downloaded.push(chunk);done+=chunk.length;}
              const terminal=await r.finishDownload();
              const range=await window.prepareValidationResource({...request,transferID:'download-range',offset:'1',length:'65537'});
              let rangeBytes=0;while(rangeBytes<65537)rangeBytes+=(await range.downloadChunk()).length;
              const rangeTerminal=await range.finishDownload();if(rangeBytes!==65537||rangeTerminal.bytes!=='65537')throw new Error('range failed');
              const hash=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',await new Blob(downloaded).arrayBuffer())),b=>b.toString(16).padStart(2,'0')).join('');
              if(hash!==fixture.imageSHA256)throw new Error('download digest mismatch');
              const u=await window.prepareValidationResource({transferID:'upload-legal',direction:1,totalBytes:String(done),uploadID:'web-legal',mediaType:'image/png',sha256:hash});
              for(const chunk of downloaded)await u.uploadChunk(chunk);
              const uploaded=await u.finishUpload();if(uploaded.bytes!==String(done)||uploaded.photo?.bytes!==String(done))throw new Error('upload terminal');
              // Four real incomplete Host staging streams hold the admission slots.
              const options=i=>({transferID:'cancel-'+i,direction:1,totalBytes:String(done),uploadID:'web-cancel-'+i,mediaType:'image/png',sha256:hash});
              const held=await Promise.all([0,1,2,3].map(i=>window.prepareValidationResource(options(i))));
              const controller=new AbortController(),waiting=window.prepareValidationResource(options(4),controller.signal).then(()=>false,e=>String(e).includes('cancel'));
              const read=await window.readValidationDesktop('snapshot');controller.abort();if(!await waiting)throw new Error('wait cancellation failed');
              await Promise.all(held.map(h=>h.cancel()));
              const sibling=await window.prepareValidationResource({...request,transferID:'download-sibling'});
              const cancelled=await window.prepareValidationResource({...options(5),transferID:'active-cancel'});
              const write=cancelled.uploadChunk(downloaded[0]).then(()=>true,()=>false);await cancelled.cancel();await write;
              let siblingBytes=0;while(siblingBytes<done)siblingBytes+=(await sibling.downloadChunk()).length;
              await sibling.finishDownload();await window.readValidationDesktop('snapshot');
              const memory=window.validationMemory();
              return {downloadBytes:done,rangeBytes,sha256:hash,terminal,upload:uploaded,queuedCancelled:true,activeCancelled:true,siblingBytes,controlSurvived:read.result==='snapshot',slots:window.validationResourceStats(),memory};
            }""",fixture)
            assert result['resources']['downloadBytes'] == fixture['imageBytes']
            assert result['resources']['slots'] == {'active':0,'waiters':0}
            assert page.evaluate('()=>window.probeInvalidValidationResource()')
            assert page.evaluate("async()=>{const read=await window.readValidationDesktop('snapshot');return read.result==='snapshot';}")
            result['invalidResourceToken']={'rejectedBeforeBytes':True,'controlSurvived':True}

            result['storageKeys'] = page.evaluate('()=>localStorage.length')
            assert result['storageKeys'] == 0
            result['cookieBytes'] = page.evaluate('()=>document.cookie.length')
            assert result['cookieBytes'] == 0
            result['fragmentCleared'] = page.evaluate('()=>location.hash===""&&window.peerBootstrapFragmentCleared===true')
            assert result['fragmentCleared']
            result['liveFreeze']=page.evaluate("""async fixture=>{
              const options=i=>({transferID:'freeze-'+i,direction:1,totalBytes:String(fixture.imageBytes),uploadID:'freeze-upload-'+i,mediaType:'image/png',sha256:fixture.imageSHA256});
              const held=await Promise.all([0,1,2,3].map(i=>window.prepareValidationResource(options(i))));
              const waiting=Array.from({length:16},(_,i)=>window.prepareValidationResource(options(i+4)).then(()=>false,()=>true));
              const before=window.validationResourceStats();
              const overflow=await window.prepareValidationResource(options(99)).then(()=>false,e=>String(e).includes('budget'));
              const pendingWrite=held[0].uploadChunk(new Uint8Array(65536)).then(()=>true,()=>false);
              document.dispatchEvent(new Event('freeze'));
              await window.closeValidationPeer();await pendingWrite;
              const cancelled=await Promise.all(waiting);
              const after=window.validationMemory();
              return {before,overflow,allWaitersRejected:cancelled.every(Boolean),after};
            }""",fixture)
            assert result['liveFreeze']['before']=={'active':4,'waiters':16}
            assert result['liveFreeze']['overflow'] and result['liveFreeze']['allWaitersRejected']
            assert result['liveFreeze']['after']['js']['retainedBytes']==0 and result['liveFreeze']['after']['wasm']['reservedBytes']==0
            page.evaluate('()=>window.closeValidationPeer()')
            # A second actual tab prepares an independent temporary identity and
            # freezing that tab blocks subsequent use before explicit cleanup.
            if safari:
                original = safari.call('/window', method='GET')
                other_handle = safari.call('/window/new', {'type':'tab'})['handle']
                safari.call('/window', {'handle':other_handle})
                other = safari
            else:
                other = context.new_page()
            other.goto(page_url)
            if safari: other.wait_ready()
            else: other.wait_for_function('()=>window.peerValidationReady===true')
            second = other.evaluate('relay=>window.prepareValidationPeer(relay)', relay_url)
            assert second['endpointID'] != prepared['endpointID']
            frozen = other.evaluate('''async()=>{document.dispatchEvent(new Event('freeze'));try{await window.pairValidationPeer({});return false;}catch(e){return String(e).includes('closed');}}''')
            assert frozen
            other.evaluate('()=>window.closeValidationPeer()')
            if safari:
                safari.call('/window', method='DELETE')
                safari.call('/window', {'handle':original})
            else: other.close()
            result['secondTabEndpointID'] = second['endpointID']
            result['freezeRejectedBeforePairing'] = frozen
            # Origin is a separate policy from admission; these HTTP probes do
            # not claim a browser Origin rejection at the relay.
            def headers_probe(headers):
                req = urllib.request.Request(page_url, headers=headers)
                try:
                    with urllib.request.urlopen(req, context=ssl._create_unverified_context()) as response:
                        return response.status, dict(response.headers)
                except urllib.error.HTTPError as error:
                    return error.code, dict(error.headers)
            origin_status,_ = headers_probe({'Origin':'https://untrusted.example'})
            cross_status,_ = headers_probe({'Sec-Fetch-Site':'cross-site'})
            _,headers = headers_probe({})
            assert origin_status == cross_status == 403
            assert 'Access-Control-Allow-Origin' not in headers and 'Set-Cookie' not in headers
            result['originDenied'] = origin_status
            result['crossSiteDenied'] = cross_status
            result['csp'] = headers['Content-Security-Policy']
            if not adapter:
                # A second isolated real Host fixture supplies >1 MiB through the
                # actual model-options handler. No production limit is relaxed.
                host.stdin.write('stop\n');host.stdin.flush();host.wait(timeout=25)
                previous_fixture=fixture
                host=start([str(ROOT/'target/debug/examples/peer-mobile-harness'),'--private-output',str(tmp/'large-host.json'),'--relay',relay_url,'--relay-ca-der',str(tmp/'cert.der'),'--lifetime-seconds','300'],'host-large',True)
                ready(host)
                fixture=json.loads((tmp/'large-host.json').read_text())
                fixture['previousFixtures']=[previous_fixture]
                provider_root=pathlib.Path(fixture['configDir']).parent/'agents'
                (provider_root/'mode').write_text('approval')
                fake_agent=provider_root.parent/'fake-codex'
                source=fake_agent.read_text()
                small="send(dict(id=ident,result=dict(data=[dict(model='gpt-a',displayName='GPT A',isDefault=True)],nextCursor='p2')))"
                assert small in source
                large="payload=dict(id=ident,result=dict(data=[dict(model='gpt-a',displayName='L'*1100000,isDefault=True)],nextCursor='p2'));open('large-model-response-bytes','w').write(str(len(json.dumps(payload))));send(payload)"
                fake_agent.write_text(source.replace(small,large))
                endpoint=base64.urlsafe_b64decode(fixture['pairing']['binding']['endpointId']+'=')
                with (tmp/'allowlist').open('a') as file:file.write(endpoint.hex()+'\n')
                navigate()
                large_peer=page.evaluate('relay=>window.prepareValidationPeer(relay)',relay_url)
                with (tmp/'allowlist').open('a') as file:file.write(large_peer['endpointID']+'\n')
                page.evaluate('options=>window.pairValidationPeer(options)',{'provenance':'authenticated-export'})
                oversized=page.evaluate("""async()=>{
                  let last;for(let i=0;i<100;i++){
                   try{last=await window.readValidationDesktop('models');if(last.state!==1)return {outcome:'reply',reply:last,memory:window.validationMemory()};}
                   catch{return {outcome:'bounded-rejection',memory:window.validationMemory()};}
                   await new Promise(r=>setTimeout(r,50));
                  }throw new Error('large model fixture did not finish');
                }""")
                source_bytes=int((provider_root/'large-model-response-bytes').read_text())
                assert source_bytes>1048576
                assert oversized['outcome']=='bounded-rejection'
                assert oversized['memory']['js']['maxReceivedFrame']<=1048576
                result['oversizedHostBusiness']={'actualAgentReplyBytes':source_bytes,**oversized}
                page.evaluate('()=>window.closeValidationPeer()')
                # Large bytes use the existing bounded raw transport oracle, with
                # a separate ALPN. This is explicitly NOT a Host/photo resource PASS.
                key_file=tmp/'raw-key'
                key_file.write_bytes(os.urandom(32));os.chmod(key_file,0o600)
                raw_id=subprocess.run([str(ROOT/'target/debug/peer-probe'),'key-id',str(key_file)],check=True,capture_output=True,text=True).stdout.strip()
                with (tmp/'allowlist').open('a') as file:file.write(raw_id+'\n')
                raw_host=start([str(ROOT/'target/debug/peer-probe'),'host',relay_url,'127.0.0.1:0','relay-only'],'raw-host',extra_env={'PROBE_KEY_FILE':str(key_file),'PROBE_CA_FILE':str(tmp/'cert.pem')})
                ready(raw_host)
                page.goto('about:blank');page.goto(page_url)
                page.wait_for_function('()=>window.peerValidationReady===true')
                raw_client=page.evaluate("async()=>{const w=await import('./pkg/meerkat_browser_probe.js');window.rawProbeKey=crypto.getRandomValues(new Uint8Array(32));return w.network_id(window.rawProbeKey);}")
                with (tmp/'allowlist').open('a') as file:file.write(raw_client+'\n')
                result['largeRawTransport']=page.evaluate("""async args=>{const w=await import('./pkg/meerkat_browser_probe.js');const before=w.wasm_linear_bytes();
                  try{const result=await w.probe(args.remote,args.relay,134217728,window.rawProbeKey,120000);return {scope:'raw meerkat-probe/1 only; not Host/photo',result,beforeLinearBytes:before,afterLinearBytes:w.wasm_linear_bytes(),chunkBytes:65536,transferred:w.bytes_transferred()};}
                  finally{window.rawProbeKey.fill(0);window.rawProbeKey=null;await w.cancel_probe();}}
                """,{'remote':raw_id,'relay':relay_url})
                assert result['largeRawTransport']['transferred']==134217728
            result['status'] = 'PASS'
            result['limitations'] = ['Host photo cap512000; legal upload/download only, no large-photo claim.', 'Safari remains blocked; full Host task census is unavailable.']
            if args.browser != 'safari':
                result['requests'] = requests
                result['pageErrors'] = errors
                assert not errors
            result['isolatedTLS'] = 'Local test certificate accepted only by isolated browser context; Host uses explicit private CA fixture. No production verifier or OS trust store changes.'
        except Exception as error:
            # Errors are fixed SDK messages or operational diagnostics. Never emit
            # fixture JSON, invitation, request bodies or the fragment URL.
            result['status'] = 'FAIL' if stage == 'validation' else 'BLOCKED'
            reason = sanitize(str(error),invitation_forms(locals().get('fixture')))
            result['reason'] = type(error).__name__ + ': ' + reason[:1000]
        finally:
            watchdog.__exit__()
            result['elapsedBeforeCleanupSeconds']=round(time.monotonic()-started,3)
            closers = [(name,close) for name,close in [('safari',safari.close if safari else None),
                       ('context',context.close if context else None),('browser',browser.close if browser else None),
                       ('playwright',playwright.stop if playwright else None)] if close]
            closers=[(name,lambda close=close:bounded_call(close,5)) for name,close in closers]
            if adapter: closers.append(('remote',lambda:adapter.cleanup(result)))
            result = finish_run(result,tmp,processes,closers,locals().get('fixture'),args.output,adapter)
            if adapter:
                result['relayConnectionsAfterShutdown']=None
                result['relayAuditScope']='Production wrapper has metrics, no custom peer-probe structured ledger; see remoteCleanup and relayMetrics.'
                pathlib.Path(args.output).write_text(json.dumps(result,indent=2)+'\n')
    print(json.dumps({'browser': args.browser, 'status': result['status'], 'reason': result.get('reason'), 'output': args.output}))
    return 0 if result['status'] == 'PASS' else 2

if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--case', choices=['browser-relay'], default='browser-relay')
    parser.add_argument('--browser', choices=['chrome', 'firefox', 'safari'], required=True)
    parser.add_argument('--output', required=True)
    raise SystemExit(run(parser.parse_args()))
