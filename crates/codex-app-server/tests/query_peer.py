#!/usr/bin/python3
import json, sys
mode=open('mode').read()
ready=False

def send(v):
    print(json.dumps(v, ensure_ascii=False),flush=True)
for line in sys.stdin:
    v=json.loads(line); method=v.get('method'); ident=v.get('id')
    if method=='initialize':
        assert v['params']['clientInfo']['name']=='meerkat'
        send(dict(id=ident,result=dict(userAgent='fake')))
    elif method=='initialized': ready=True
    elif method=='thread/list':
        assert ready
        if mode=='reject':
            send(dict(id=ident,error=dict(code=-32600,message='rejected')))
            mode='ok'
            continue
        if mode=='timeout': continue
        if mode=='exit': sys.exit(0)
        send(dict(method='remoteControl/status/changed',params=dict(status='off')))
        send(dict(id='server-1',method='item/tool/requestUserInput',params={}))
        send(dict(id=ident,result=dict(data=[dict(id='t1',cursor=v['params'].get('cursor'))],nextCursor=None)))
    elif method=='config/read':
        assert 'cwd' not in v['params']
        send(dict(id=ident,result=dict(config=dict(model='m2'),origins={})))
    elif method=='account/rateLimits/read':
        assert v['params'] is None
        send(dict(id=ident,result=dict(rateLimits=dict(limitId='codex',planType='plus',primary=dict(usedPercent=2,windowDurationMins=300,resetsAt=1793677786)))))
    elif method=='model/list':
        if v['params'].get('cursor')=='p2': send(dict(id=ident,result=dict(data=[dict(model='m2')],nextCursor=None)))
        else: send(dict(id=ident,result=dict(data=[dict(model='m1')],nextCursor='p2')))
    elif ident=='server-1':
        assert v['error']['code']==-32601
    else:
        open('unexpected','w').write(method or '')
