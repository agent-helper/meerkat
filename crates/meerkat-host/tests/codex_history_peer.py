#!/usr/bin/python3
# Fake `codex` for history tests: `--version` and a read-only app-server.
import json, os, sys
here=os.path.dirname(os.path.abspath(sys.argv[0]))
mode=open(os.path.join(here,'mode')).read()
if sys.argv[1:]==['--version']:
    print('codex-cli 0.0.0-test')
    sys.exit(0)
assert 'app-server' in sys.argv
if mode=='broken': sys.exit(1)

def send(v): print(json.dumps(v, ensure_ascii=False),flush=True)
def thread(id,name,preview,cwd,recency):
    path=os.path.join(here,'sessions','rollout-named.jsonl') if mode=='rollout-recency' and id=='named' else None
    return dict(id=id,name=name,preview=preview,cwd=cwd,path=path,recencyAt=recency,
                updatedAt=900 if id=='named' else recency,source='vscode')
def item(kind,**fields): return dict(turnId='turn',item=dict(type=kind,id=kind,**fields))
THREADS={
    None:([thread('named','Named title','first prompt','/p/a',300),
           thread('cmd',None,'<command-name>/clear</command-name>\n<command-args>clear</command-args>','/p/a',200)],'page-2'),
    'page-2':([thread('preview','','Line one\nLine two','/p/b',100)],None),
}
ITEMS={
    None:([item('agentMessage',text='<EXTERNAL SESSION IMPORTED>'),
           item('agentMessage',text='Final answer'),
           item('commandExecution',command='ls',aggregatedOutput='x',status='completed'),
           item('fileChange',status='completed',changes=[dict(path='/p/a',kind=dict(type='update',move_path=None),diff='@@ -1 +1 @@\n-a\n+b\n')])],'items-2'),
    'items-2':([item('agentMessage',text='[external_agent_tool_call: Bash]\ninput: {}\n[/external_agent_tool_call]'),
                item('reasoning',summary=[]),
                item('userMessage',content=[dict(type='text',text='Question',text_elements=[])])],None),
}
# Images sent from Codex Desktop or the terminal: app-server names the files they were read
# from, which are gone; their bytes are in the rollout (written by the test).
def user(turn,*content): return dict(turnId=turn,item=dict(type='userMessage',id='u-'+turn,content=list(content)))
GONE='/nonexistent/meerkat/'
IMAGE_ITEMS=[user('turn-2',dict(type='localImage',path=GONE+'c.png')),
             dict(turnId='turn-1',item=dict(type='agentMessage',id='a-1',text='Seen')),
             user('turn-1',dict(type='text',text='Look',text_elements=[]),
                  dict(type='localImage',path=GONE+'a.png'),dict(type='localImage',path=GONE+'b.png'))]
for line in sys.stdin:
    v=json.loads(line); method=v.get('method'); ident=v.get('id'); p=v.get('params') or {}
    if method=='initialize': send(dict(id=ident,result=dict(userAgent='fake')))
    elif method=='initialized': pass
    elif method=='project/list': send(dict(id=ident,result=dict(data=[])))
    elif method=='thread/list':
        assert p['sortKey']=='recency_at' and p['useStateDbOnly'] is True and p['modelProviders']==[]
        data,cursor=THREADS[p.get('cursor')]
        send(dict(id=ident,result=dict(data=data,nextCursor=cursor)))
    elif method=='thread/items/list':
        assert p['sortDirection']=='desc'
        if p['limit'] != 100:
            data=[dict(item=item('commandExecution')['item'],completedAtMs=900000),
                  dict(item=item('agentMessage',text='Final answer')['item'],completedAtMs=301234)] if p['threadId']=='named' and mode=='ok' else []
            send(dict(id=ident,result=dict(data=data,nextCursor=None)))
            continue
        assert p['threadId']=='named'
        data,cursor=(IMAGE_ITEMS,None) if mode.startswith('images') else ITEMS[p.get('cursor')]
        send(dict(id=ident,result=dict(data=data,nextCursor=cursor,backwardsCursor=None)))
    elif method=='thread/read' and mode.startswith('images'):
        assert p=={'threadId':'named','includeTurns':False}
        # `images`: the rollout is where the thread says; `images-unnamed`: found by its name.
        path=os.path.join(here,'moved','rollout.jsonl') if mode=='images' else None
        send(dict(id=ident,result=dict(thread=dict(id='named',path=path))))
    else:
        send(dict(id=ident,error=dict(code=-32601,message='unexpected '+str(method))))
