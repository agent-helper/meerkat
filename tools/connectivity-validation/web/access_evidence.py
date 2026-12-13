"""Negative tests require the authenticated relay's decision for the exact ID."""
import json, os, shlex, subprocess

def audit_lines():
    remote=os.environ["PROBE_RELAY_AUDIT_SSH"]
    path=os.environ["PROBE_RELAY_AUDIT_PATH"]
    return subprocess.check_output(["ssh","-o","BatchMode=yes",remote,"cat "+shlex.quote(path)],text=True).splitlines()

def audit_checkpoint(): return len(audit_lines())

def assert_denied(result, reason, checkpoint):
    assert 'error' in result and not result.get('unexpected') and result['active']==0, result
    events=[]
    for line in audit_lines()[checkpoint:]:
        try: value=json.loads(line)
        except json.JSONDecodeError: continue
        if value.get('event')=='access_denied' and value.get('endpoint_id')==result['endpoint_id'] and value.get('reason')==reason:
            events.append(value)
    assert events, 'No relay denial decision for this identity; a client timeout is insufficient'
    return events[-1]
