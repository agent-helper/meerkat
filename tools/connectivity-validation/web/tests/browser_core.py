#!/usr/bin/env python3
"""Actual isolated Chrome core smoke; never claims Host/business acceptance."""
import argparse
import json
import pathlib
import sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
from report_privacy import public_report
from playwright.sync_api import sync_playwright

parser = argparse.ArgumentParser()
parser.add_argument('--url', default='https://localhost:19052/peer-validation.html')
parser.add_argument('--output', required=True)
args = parser.parse_args()
with sync_playwright() as pw:
    browser = pw.chromium.launch(channel='chrome', headless=True)
    context = browser.new_context(ignore_https_errors=True)
    requests, errors = [], []
    try:
        page = context.new_page()
        page.on('request', lambda r: requests.append(r.url))
        page.on('pageerror', lambda e: errors.append(str(e)))
        bootstrap_order = []
        def before_sdk_import(route):
            bootstrap_order.append(page.evaluate('()=>({clean:location.hash==="",scrubbed:window.peerBootstrapFragmentCleared===true})'))
            route.continue_()
        page.route('**/src/pairing.mjs', before_sdk_import)
        response = page.goto(args.url+'#invite='+'06'*32)
        assert page.url == args.url
        page.wait_for_function('()=>window.peerValidationReady === true')
        preparation_cancelled = page.evaluate('''async()=>{
          const {preparePeer}=await import('./src/transport.mjs');
          const wasm=await import('./pkg/meerkat_browser_probe.js');
          let resolveModule;
          const deferredModule=new Promise(resolve=>{resolveModule=resolve;});
          const preparing=preparePeer({relay:'https://relay.example/',wasm:deferredModule});
          document.dispatchEvent(new Event('freeze'));
          resolveModule(wasm);
          try {const unexpected=await preparing;await unexpected.close();return false;}
          catch(error){return String(error).includes('closed');}
        }''')
        assert preparation_cancelled, 'freeze during Wasm preparation returned an owner'
        assert bootstrap_order and all(v['clean'] and v['scrubbed'] for v in bootstrap_order)
        # Freeze terminates the page generation. Only a reload may pair again.
        page.reload()
        page.wait_for_function('()=>window.peerValidationReady === true')
        first = page.evaluate("window.prepareValidationPeer('https://relay.example/')")
        other = context.new_page()
        other.goto(args.url)
        other.wait_for_function('()=>window.peerValidationReady === true')
        second = other.evaluate("window.prepareValidationPeer('https://relay.example/')")
        assert first['endpointID'] != second['endpointID']
        codec = page.evaluate('''async()=>{
          const w=await import('./pkg/meerkat_browser_probe.js');
          const frame=new Uint8Array([0x12,1,0x64]);
          const envelope=w.peer_wrap_frame(frame,1048576);
          let unknown=false,overhead=false,compression=false;
          try{w.peer_challenge(new Uint8Array([0x4a,0]));}catch{unknown=true;}
          try{w.peer_wrap_frame(frame,3);}catch{overhead=true;}
          try{w.peer_wrap_frame(new Uint8Array([8,127,18,1,100]),1048576);}catch{compression=true;}
          return {hello:[...w.peer_hello()],envelope:[...envelope],roundtrip:[...w.peer_unwrap_frame(envelope)],unknown,overhead,compression,storageKeys:localStorage.length,secureContext:isSecureContext};
        }''')
        assert codec['envelope'] == [0x42,3,0x12,1,0x64]
        assert codec['roundtrip'] == [0x12,1,0x64]
        assert codec['unknown'] and codec['overhead'] and codec['compression']
        assert codec['storageKeys'] == 0 and codec['secureContext']
        page.evaluate('window.closeValidationPeer()')
        other.evaluate('window.closeValidationPeer()')
        third = page.evaluate("window.prepareValidationPeer('https://relay.example/')")
        assert third['endpointID'] not in [first['endpointID'],second['endpointID']]
        page.evaluate("document.dispatchEvent(new Event('freeze'))")
        frozen = page.evaluate("async()=>{try{await window.pairValidationPeer({});return false;}catch(e){return String(e).includes('closed');}}")
        assert frozen, 'freeze did not close owner before another pair attempt'
        page.evaluate('window.closeValidationPeer()')
        assert not errors
        assert all(url.startswith(args.url.rsplit('/',1)[0]+'/') for url in requests)
        csp = response.headers.get('content-security-policy', '')
        assert "default-src 'none'" in csp and "'wasm-unsafe-eval'" in csp
        assert response.headers.get('referrer-policy') == 'no-referrer'
        origin_denied = context.request.get(args.url, headers={'Origin':'https://untrusted.example'}).status
        site_denied = context.request.get(args.url, headers={'Sec-Fetch-Site':'cross-site'}).status
        path_denied = context.request.get(args.url.rsplit('/',1)[0]+'/Cargo.toml').status
        assert (origin_denied,site_denied,path_denied) == (403,403,404)
        assert 'access-control-allow-origin' not in response.headers
        result = {'fragmentClearedBeforeSDKImport':bootstrap_order,'freezeDuringPreparationRejected':preparation_cancelled,'freezeClosedBeforeRePair':frozen,'originDenied':origin_denied,'crossSiteDenied':site_denied,'unlistedFileDenied':path_denied,'fragmentClearedBeforeWasm':True,'scope':'Core Wasm/Chrome smoke only; no Host auth/business or browser support claim','version':browser.version,'userAgent':page.evaluate('navigator.userAgent'),'temporaryEndpointIDs':[first['endpointID'],second['endpointID'],third['endpointID']],'codec':codec,'sameOriginRequests':requests,'pageErrors':errors,'csp':csp,'isolatedTLS':'local fixture certificate ignored only in this context'}
        pathlib.Path(args.output).write_text(json.dumps(public_report(result),indent=2)+'\n')
        print('PASS actual Chrome core Wasm, fresh per-owner identities, prost Frame8, limits, lifecycle, CSP')
    finally:
        context.close()
        browser.close()
