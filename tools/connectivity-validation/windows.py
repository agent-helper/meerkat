#!/usr/bin/env python3
"""Run from macOS against an explicitly authorized Windows OpenSSH test account.

Requires the experiment already built in Windows %TEMP%/meerkat-g0-20261107.
Only temporary experiment keys are copied; all child processes are tracked.
"""
import argparse
import base64
import json
import os
import pathlib
import subprocess
import time
from run import BIN, ready

p = argparse.ArgumentParser()
p.add_argument('--ssh', required=True)
p.add_argument('--known-hosts', required=True)
p.add_argument('--mac-ip', required=True)
p.add_argument('--windows-ip', required=True)
p.add_argument('--keys', required=True)
p.add_argument('--relay', required=True)
p.add_argument('--output', required=True)
a = p.parse_args()
out = pathlib.Path(a.output); out.mkdir(parents=True, exist_ok=True)
keys = pathlib.Path(a.keys)
ssh = ['ssh', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes', '-o', 'UserKnownHostsFile='+a.known_hosts, a.ssh]
remote = 'AppData/Local/Temp/meerkat-g0-20261107/'
prefix = "$ErrorActionPreference='Stop'; $env:PROBE_TIMEOUT_SECS='15'; Set-Location (Join-Path $env:TEMP meerkat-g0-20261107); "
children = []; records = []
err = open(out/'stderr.log', 'a')

def command(script):
    encoded = base64.b64encode((prefix+script).encode('utf-16le')).decode()
    return ssh + ['powershell -NoProfile -EncodedCommand '+encoded]

def copy(local, name):
    subprocess.run(['scp', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes', '-o', 'UserKnownHostsFile='+a.known_hosts, str(local), a.ssh+':'+remote+name], check=True)

def start(args, env=None):
    child = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=err, text=True, env=env)
    children.append(child)
    return ready(child, timeout=25)

def check(case, args, route, env=None):
    for repeat in range(1, 4):
        begin = time.monotonic()
        r = subprocess.run(args, capture_output=True, text=True, errors="replace", timeout=40, env={**os.environ,"PROBE_TIMEOUT_SECS":"15",**(env or {})})
        rec = {'case':case, 'repeat':repeat, 'exit_code':r.returncode, 'elapsed':time.monotonic()-begin, 'stdout':r.stdout.strip(), 'stderr':r.stderr.strip()}
        if r.returncode == 0:
            value = json.loads(r.stdout)
            rec['oracle'] = value['status']=='PASS' and value['path']==route and value['exporter_match'] and value['bytes']==1048576 and value['sha256']=='631b84027d6b9e52b539c4e8373622d23032dfadc64d60af87339c9037e4f769'
        else: rec['oracle'] = False
        records.append(rec)
        (out/'matrix.json').write_text(json.dumps(records, indent=2))
        print(case, repeat, 'PASS' if rec['oracle'] else 'FAIL', flush=True)

try:
    copy(keys/'client', 'temporary-key')
    mac = start([str(BIN), 'host', '-', '0.0.0.0:0'])
    port = next(v['Ip'].rsplit(':',1)[1] for v in mac['addrs'] if 'Ip' in v and ':' in v['Ip'])
    mac['addrs'] = [{'Ip':a.mac_ip+':'+port}]
    ticket = out/'mac-ticket.json'; ticket.write_text(json.dumps(mac)); copy(ticket, 'mac-ticket.json')
    check('windows-to-mac-lan', command('.\\target\\debug\\peer-probe.exe client mac-ticket.json - auto; exit $LASTEXITCODE'), 'direct')
    win = start(command('.\\target\\debug\\peer-probe.exe host - 0.0.0.0:0'))
    port = next(v['Ip'].rsplit(':',1)[1] for v in win['addrs'] if 'Ip' in v)
    win['addrs'] = [{'Ip':a.windows_ip+':'+port}]
    ticket = out/'windows-ticket.json'; ticket.write_text(json.dumps(win))
    check('mac-to-windows-lan', [str(BIN),'client',str(ticket),'-','auto'], 'direct')
    public = {'id':json.loads((keys/'ids.json').read_text())['host'], 'addrs':[{'Relay':a.relay}]}
    ticket = out/'public-ticket.json'; ticket.write_text(json.dumps(public)); copy(ticket, 'public-ticket.json')
    check('windows-to-mac-public-relay', command("$env:PROBE_KEY_FILE='temporary-key'; .\\target\\debug\\peer-probe.exe client public-ticket.json '"+a.relay+"' relay-only; exit $LASTEXITCODE"), 'relay')
    win = start(command("$env:PROBE_KEY_FILE='temporary-key'; .\\target\\debug\\peer-probe.exe host '"+a.relay+"' 127.0.0.1:0 relay-only"))
    ticket = out/'windows-relay-ticket.json'; ticket.write_text(json.dumps(win))
    check('mac-to-windows-public-relay', [str(BIN),'client',str(ticket),a.relay,'relay-only'], 'relay', {**os.environ,'PROBE_KEY_FILE':str(keys/'web')})
finally:
    # Kill only binaries from this unique experiment directory, never product Host.
    cleanup = "$exe=Join-Path (Get-Location) 'target\\debug\\peer-probe.exe'; Get-Process peer-probe -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force; Remove-Item temporary-key -ErrorAction SilentlyContinue"
    try:
        subprocess.run(command(cleanup), capture_output=True, timeout=20, check=True)
    finally:
        for child in reversed(children):
            child.terminate()
            try: child.wait(timeout=5)
            except subprocess.TimeoutExpired: child.kill(); child.wait()
        err.close()
if len(records) != 12 or not all(record['oracle'] for record in records):
    raise SystemExit("Windows matrix incomplete or failed; see matrix.json")
