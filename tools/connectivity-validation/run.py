#!/usr/bin/env python3
"""Isolated repeatable probes; never changes firewall, router or product config."""
import argparse, json, os, pathlib, select, signal, subprocess, tempfile, time, sys
ROOT = pathlib.Path(__file__).resolve().parent
REPO = ROOT.parents[1]
BIN = REPO / 'target/debug/peer-probe'

def product_command():
    command = ['cargo', 'test', '-p', 'meerkat-host', '--features', 'test-support', '--offline', '--locked']
    for name in ('peer_auth', 'peer_session', 'peer_mobile', 'peer_streams', 'peer_management', 'peer_lifecycle'):
        command += ['--test', name]
    env = dict(os.environ, CARGO_TARGET_DIR=str(REPO / 'target'), CARGO_PROFILE_DEV_DEBUG='0', CARGO_INCREMENTAL='0')
    return command, env

def product_local(out, timeout=600):
    """Real product handlers on this machine; never claims a cross-device matrix PASS."""
    if os.name != 'posix':
        raise RuntimeError('product-local runner requires POSIX process-group cleanup; run Cargo directly on Windows')
    command, env = product_command()
    result = {'case':'product-local', 'scope':'local Rust client and real Host handlers; not cross-device acceptance',
              'command':command, 'targetDir':str(REPO / 'target'), 'status':'FAIL'}
    started = time.monotonic()
    try:
        with (out / 'product-local.log').open('w') as log:
            process = subprocess.Popen(command, cwd=REPO, env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
            try:
                code = process.wait(timeout=timeout)
            except (subprocess.TimeoutExpired, KeyboardInterrupt):
                # The Cargo process owns test children; terminate the isolated group.
                try: os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError: pass
                process.wait()
                raise
        result['exitCode'] = code
        if code == 0: result['status'] = 'PASS'
    except subprocess.TimeoutExpired:
        result['reason'] = f'{timeout} second product test deadline exceeded'
    finally:
        result['elapsedSeconds'] = round(time.monotonic()-started, 3)
        (out / 'product-local.json').write_text(json.dumps(result, indent=2)+'\n')
    print(json.dumps(result))
    return 0 if result['status']=='PASS' else 1

def ready(proc, timeout=20):
    deadline=time.monotonic()+timeout
    while time.monotonic()<deadline:
        if select.select([proc.stdout],[],[],0.2)[0]:
            line=proc.stdout.readline()
            if not line: raise RuntimeError('probe exited before ready')
            try: return json.loads(line)
            except json.JSONDecodeError: pass
    raise TimeoutError('readiness deadline')

def main():
    p=argparse.ArgumentParser();p.add_argument('--case',choices=['lan','relay-only','swift-direct','swift-relay','browser-relay','product-local'],required=True)
    p.add_argument('--browser',choices=['chrome','firefox','safari'],default='chrome');p.add_argument('--output',required=True);p.add_argument('--repeat',type=int,default=3)
    a=p.parse_args();out=pathlib.Path(a.output);out.mkdir(parents=True,exist_ok=True)
    if a.case=='product-local':
        return product_local(out)
    if a.case=='browser-relay':
        return subprocess.run([sys.executable,str(ROOT/'web/tests/browser_product.py'),'--case',a.case,'--browser',a.browser,'--output',str(out/f'task10a-browser-{a.browser}.json')]).returncode
    children=[]; records=[]
    with tempfile.TemporaryDirectory(prefix='meerkat-connectivity-') as tmp:
        err=open(out/'stderr.log','a')
        def start(args):
            child=subprocess.Popen(args,stdout=subprocess.PIPE,stderr=err,text=True)
            children.append(child);return child
        try:
            relay='-'
            if 'relay' in a.case:
                relay=ready(start([str(BIN),'relay']))['relay_url']
            host=ready(start([str(BIN),'host',relay,'127.0.0.1:0', 'relay-only' if 'relay' in a.case else 'auto']))
            ticket=pathlib.Path(tmp)/'ticket.json';ticket.write_text(json.dumps(host));ticket.chmod(0o600)
            for i in range(a.repeat):
                if a.case.startswith('swift'):
                    # Use explicit endpoint ID; no public discovery is configured.
                    ips=[v['Ip'] for v in host['addrs'] if 'Ip' in v] if relay=='-' else []
                    args=['/tmp/meerkat-swift-probe',host['id'],relay,*ips]
                else: args=[str(BIN),'client',str(ticket),relay,'relay-only' if relay!='-' else 'auto']
                r=subprocess.run(args,text=True,capture_output=True,timeout=70)
                record={'case':a.case,'repeat':i+1,'exit_code':r.returncode,'stdout':r.stdout.strip(),'stderr':r.stderr.strip()}
                if r.returncode: raise RuntimeError(record)
                if not a.case.startswith('swift'):
                    value=json.loads(r.stdout);expected='relay' if relay!='-' else 'direct'
                    if value['path']!=expected: raise RuntimeError(f'expected {expected}: {value}')
                records.append(record)
        finally:
            for child in reversed(children):
                child.send_signal(signal.SIGINT)
                try: child.wait(timeout=5)
                except subprocess.TimeoutExpired: child.kill();child.wait()
            err.close()
            (out/f'{a.case}.json').write_text(json.dumps(records,indent=2)+'\n')
    print(json.dumps({'case':a.case,'status':'PASS','repeats':len(records)}))
if __name__=='__main__':raise SystemExit(main())
