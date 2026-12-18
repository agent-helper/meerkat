#!/usr/bin/python3
import json, sys, os, subprocess, signal, time
open("pid","w").write(str(os.getpid()))
approval_count=0
mode=open('mode').read()
ready=False
reset_permissions=mode in ('resume-defaults','resume-legacy-defaults','resume-wrong-permissions')
thread='saved-thread' if mode=='resume' or reset_permissions else 'forked-thread' if mode in ('fork','fork-at') else 'thread-1'
probed=False
default_profile=None if mode=='resume-legacy-defaults' else dict(id='custom')
turn=0
active=False

def send(v):
    print(json.dumps(v, ensure_ascii=False),flush=True)
def notice(method,params): send(dict(method=method,params=params))
def done(status='completed'):
    global active
    active=False
    notice('turn/completed',dict(threadId=thread,turn=dict(id='turn-'+str(turn),status=status)))
for line in sys.stdin:
    v=json.loads(line); method=v.get('method'); ident=v.get('id')
    if method=='initialize':
        if mode=='init-timeout': continue
        if mode=='init-reject':
            send(dict(id=ident,error=dict(code=-32600,message='rejected')))
            continue
        assert v['params']['clientInfo']['name']=='meerkat'
        send(dict(id=ident,result=dict(userAgent='fake')))
    elif method=='initialized': ready=True
    elif method in ('thread/start','thread/resume','thread/fork'):
        assert ready
        params=v['params']
        if method=='thread/start' and params.get('ephemeral'):
            assert not probed
            assert not any(key in params for key in ('sandbox','permissions','approvalPolicy','approvalsReviewer'))
            probed=True
            send(dict(id=ident,result=dict(thread=dict(id='probe',ephemeral=True),approvalPolicy='on-request',approvalsReviewer='user',sandbox=dict(type='readOnly',networkAccess=False),activePermissionProfile=default_profile)))
            continue
        if probed or reset_permissions:
            assert method=='thread/resume' and probed
            if default_profile:
                assert params['permissions']=='custom' and 'sandbox' not in params
            else:
                assert params['sandbox']=='read-only' and 'permissions' not in params
            assert params['approvalPolicy']=='on-request' and params['approvalsReviewer']=='user'
            sandbox=dict(type='dangerFullAccess') if mode=='resume-wrong-permissions' else dict(type='readOnly',networkAccess=False)
            thread=params['threadId']
            send(dict(id=ident,result=dict(thread=dict(id=thread),approvalPolicy='on-request',approvalsReviewer='user',sandbox=sandbox,activePermissionProfile=default_profile)))
            continue
        if mode=='no-policy':
            assert 'sandbox' not in v['params'] and 'approvalPolicy' not in v['params'] and 'approvalsReviewer' not in v['params']
        else:
            assert v['params']['approvalPolicy']=='on-request'
            assert v['params']['sandbox']=='read-only'
            assert v['params'].get('approvalsReviewer','user')=='user'
        if mode=='fork': assert method=='thread/fork' and v['params']['threadId']=='saved-thread' and 'lastTurnId' not in v['params']
        if mode=='fork-at': assert method=='thread/fork' and v['params']['lastTurnId']=='turn-2'
        if mode=='resume': assert method=='thread/resume' and v['params']['threadId']==thread
        if mode=='descendant':
            child=subprocess.Popen(['/bin/sleep','60'])
            open('descendant-pid','w').write(str(child.pid))
            def stop(*args):
                child.terminate()
                child.wait()
                sys.exit(0)
            signal.signal(signal.SIGTERM,stop)
        send(dict(id=ident,result=dict(thread=dict(id=thread),approvalPolicy='on-request',approvalsReviewer='user',sandbox=dict(type='readOnly',networkAccess=False),activePermissionProfile=dict(id=':read-only',extends=None),model='gpt-a',reasoningEffort='low')))
    elif method=='configRequirements/read':
        send(dict(id=ident,result=dict(requirements=None if mode=='worker-permission' else dict(allowedApprovalsReviewers=['user']))))
    elif method=='skills/list':
        send(dict(id=ident,result=dict(data=[])))
    elif method=='model/list':
        if mode=='worker-default-effort':
            send(dict(id=ident,result=dict(data=[dict(model='gpt-a',displayName='GPT A',isDefault=True,defaultReasoningEffort='medium',supportedReasoningEfforts=[dict(reasoningEffort=e) for e in ('low','medium','high')])],nextCursor=None)))
        elif v['params'].get('cursor')=='p2': send(dict(id=ident,result=dict(data=[dict(model='gpt-b',displayName='GPT B')],nextCursor=None)))
        else: send(dict(id=ident,result=dict(data=[dict(model='gpt-a',displayName='GPT A',isDefault=True)],nextCursor='p2')))
    elif method=='config/read':
        assert v['params']['cwd']
        config=dict(approval_policy='untrusted')
        if mode=='worker-default-effort': config['model_reasoning_effort']='high'
        send(dict(id=ident,result=dict(config=config)))
    elif method=='turn/start':
        assert ready and v['params']['threadId']==thread
        assert mode!='resume-wrong-permissions'
        assert v['params']['input'][0]['type']=='text'
        turn+=1
        active=True
        if mode=='steer-starting': continue
        if mode=='worker-default-effort':
            expected={1:None,2:'low',3:'high'}[turn]
            assert v['params'].get('effort')==expected
        if mode=='worker-permission':
            p=v['params']
            if turn==2: assert p['approvalPolicy']=='never' and p['sandboxPolicy']=={'type':'dangerFullAccess'}
            elif turn==4: assert p['approvalsReviewer']=='auto_review' and p['sandboxPolicy']['type']=='workspaceWrite'
            else: assert 'approvalPolicy' not in p and 'sandboxPolicy' not in p
            if turn==2:
                send(dict(id=ident,error=dict(code=-32000,message='rejected')))
                continue
        if mode=='model':
            p=v['params']
            if turn in (1,4): assert 'model' not in p and 'effort' not in p
            else: assert p['model']=='gpt-b' and p['effort']=='high'
            if turn==2:
                send(dict(id=ident,error=dict(code=-32000,message='rejected')))
                continue
            if turn==3: notice('thread/settings/updated',dict(threadId=thread,threadSettings=dict(model='gpt-b',effort='high')))
        if mode=='permission':
            p=v['params']
            if turn in (1,4): assert 'approvalPolicy' not in p and 'sandboxPolicy' not in p
            else: assert p['approvalPolicy']=='never' and p['approvalsReviewer']=='user' and p['sandboxPolicy']=={'type':'dangerFullAccess'}
            if turn==2:
                send(dict(id=ident,error=dict(code=-32000,message='rejected')))
                continue
            if turn==3: notice('thread/settings/updated',dict(threadId=thread,threadSettings=dict(approvalPolicy='never',approvalsReviewer='user',sandboxPolicy=dict(type='dangerFullAccess'),activePermissionProfile=None)))
        if mode=='timeout': continue
        if mode=='turn-reject' and turn==1:
            send(dict(id=ident,error=dict(code=-32000,message='rejected')))
            continue
        if mode=='out-of-order':
            pending_start=ident
            notice('turn/started',dict(threadId=thread,turn=dict(id='turn-'+str(turn),status='inProgress')))
            continue
        if mode=='malformed': print('{broken',flush=True);continue
        if mode=='huge': print('x'*5000,flush=True);continue
        if mode=='partial': sys.stdout.write('{broken');sys.stdout.flush();sys.exit(0)
        if mode=='flood':
            for i in range(100): notice('future/event',dict(threadId=thread,delta='x'))
            continue
        if mode=='unknown':
            send(dict(id='unknown',method='item/tool/call',params=dict(threadId=thread,turnId='turn-'+str(turn))))
        if mode=='early': done()
        send(dict(id=ident,result=dict(turn=dict(id='turn-'+str(turn),status='inProgress'))))
        if mode=='two-ids':
            for i in (42,'42'): send(dict(id=i,method='item/fileChange/requestApproval',params=dict(threadId=thread,turnId='turn-'+str(turn))))
        elif mode=='ask':
            send(dict(id=0,method='item/tool/requestUserInput',params=dict(threadId=thread,turnId='turn-'+str(turn),itemId='call_5a0fcc2a86044770b7cb522ee54701b5',questions=[dict(id='preferred_color',header='Color',question='Which color do you prefer?',isOther=True,isSecret=False,options=[dict(label='Red',description='Choose Red.'),dict(label='Blue',description='Choose Blue.')])],isBlocking=True,autoResolutionMs=None)))
        elif mode in ('approval','revoke','expire','reuse','duplicate','accept-cancel','expiry-race'):
            send(dict(id=42,method='item/fileChange/requestApproval' if mode=='reuse' else 'item/commandExecution/requestApproval',params=dict(threadId=thread,turnId='turn-'+str(turn),itemId='item-1',command='echo hello',availableDecisions=['accept','cancel'] if mode=='accept-cancel' else ['decline','cancel'] if mode=='reuse' else ['accept','decline','cancel'])))
            if mode=='revoke': notice('serverRequest/resolved',dict(threadId=thread,requestId=42))
            if mode=='duplicate': send(dict(id=42,method='item/fileChange/requestApproval',params=dict(threadId=thread,turnId='turn-'+str(turn))))
        elif mode not in ('early','unknown','two-ids','interrupt-starting','steer-race','steer-review','steer-silent'):
            notice('item/agentMessage/delta',dict(threadId=thread,turnId='turn-'+str(turn),itemId='item-1',delta='hello'))
            done()
            if mode=='eof': sys.exit(0)
    elif method=='turn/steer':
        assert v['params']['threadId']==thread
        want=v['params']['expectedTurnId']
        if mode=='steer-review':
            send(dict(id=ident,error=dict(code=-32600,message='cannot steer a review turn')))
            done()
        elif mode=='steer-silent':
            send(dict(id=ident,error=dict(code=-32603)))
            done()
        elif mode=='steer-race':
            send(dict(id=ident,error=dict(code=-32600,message='no active turn to steer')))
            done()
        elif not active:
            send(dict(id=ident,error=dict(code=-32600,message='no active turn to steer')))
        elif want!='turn-'+str(turn):
            send(dict(id=ident,error=dict(code=-32600,message='expected active turn id `%s` but found `turn-%d`'%(want,turn))))
        else:
            send(dict(id=ident,result=dict(turnId=want)))
            item=dict(type='userMessage',id='user-steer',content=v['params']['input'])
            notice('item/started',dict(threadId=thread,turnId=want,item=item))
            notice('item/completed',dict(threadId=thread,turnId=want,item=item))
    elif method=='turn/interrupt':
        if mode=='interrupt-starting':
            mode='interrupt-retry'
            send(dict(id=ident,error=dict(code=-32600,message='no active turn to interrupt')))
            continue
        assert v['params']['turnId']=='turn-'+str(turn)
        send(dict(id=ident,result={}))
        if mode=='out-of-order': send(dict(id=pending_start,result=dict(turn=dict(id='turn-'+str(turn),status='inProgress'))))
        done('interrupted')
    elif mode=='ask' and method is None and ident==0:
        open('answer','w').write(json.dumps(v))
        notice('serverRequest/resolved',dict(threadId=thread,requestId=0))
        done()
    elif ident in (42,'42'):
        assert mode=='expiry-race' or v['result']['decision']==('cancel' if mode=='accept-cancel' else 'decline' if mode in ('expire','reuse') else 'accept')
        notice('serverRequest/resolved',dict(threadId=thread,requestId=42))
        if mode=='expiry-race':
            approval_count+=1
            assert approval_count==1
            open('response-count','w').write(str(approval_count))
            done()
        if mode=='accept-cancel': done('interrupted')
        if mode=='two-ids':
            approval_count+=1
            if approval_count==2: done()
        if mode=='reuse':
            approval_count+=1
            if approval_count==1: send(dict(id=42,method='item/fileChange/requestApproval',params=dict(threadId=thread,turnId='turn-'+str(turn),availableDecisions=['decline'])))
            else: done('failed')
    elif ident=='unknown':
        assert v['error']['code']==-32601
        notice('future/event',dict(threadId=thread,extra={'x':1}))
        done()
if mode=='descendant':
    # Keep the leader alive after stdin EOF so supervisor exercises process-group TERM.
    while True: time.sleep(1)
