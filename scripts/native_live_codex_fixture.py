#!/usr/bin/env python3
"""Scripted Codex app-server for live GPUI checks with an isolated real Host."""
import json
import os
from pathlib import Path
import sys
import time
import uuid

if "--version" in sys.argv:
    print("codex-cli 0.100.0")
    sys.exit(0)

root = Path(os.environ["MEERKAT_E2E_PROJECT"])
history = root / "history"
history.mkdir(exist_ok=True)
thread = None
turn = None
items = []
reply = "Native streaming first and second."


def send(**message):
    print(json.dumps(message, ensure_ascii=False), flush=True)


def event(method, **params):
    send(method=method, params={"threadId": thread["id"], **params})


def persist():
    # History readers run in separate app-server processes. Publish a complete
    # snapshot atomically so they never see partially written JSON.
    path = history / f"{thread['id']}.json"
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps({"thread": thread, "items": items}), encoding="utf-8")
    temp.replace(path)


def find_thread(thread_id):
    if not isinstance(thread_id, str) or Path(thread_id).name != thread_id:
        return {}
    try:
        return json.loads((history / f"{thread_id}.json").read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}


for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    request_id = request.get("id")
    params = request.get("params") or {}
    if method == "initialize":
        result = {"userAgent": "codex-cli/native-live-fixture"}
    elif method in ("thread/start", "thread/resume"):
        if method == "thread/start":
            thread = dict(id=str(uuid.uuid4()), cwd=params.get("cwd") or str(root),
                          createdAt=int(time.time()), originator="meerkat")
            items = []
            persist()
        else:
            saved = find_thread(params.get("threadId"))
            if not saved:
                send(id=request_id, error=dict(code=-32602, message="Unknown fixture thread"))
                continue
            thread, items = saved["thread"], saved["items"]
        result = dict(thread=thread, model="fixture-model", approvalPolicy="on-request",
                      sandbox=dict(type="readOnly", networkAccess=False))
    elif method == "thread/list":
        result = dict(data=[json.loads(path.read_text(encoding="utf-8"))["thread"]
                            for path in sorted(history.glob("*.json"))], nextCursor=None)
    elif method == "thread/items/list":
        data = find_thread(params.get("threadId")).get("items", [])
        if params.get("sortDirection") == "desc":
            data = data[::-1]
        result = dict(data=data, nextCursor=None)
    elif method == "thread/read":
        result = dict(thread=find_thread(params.get("threadId")).get("thread"))
    elif method == "project/list":
        result = dict(data=[], nextCursor=None)
    elif method == "model/list":
        result = dict(data=[dict(model="fixture-model", displayName="Fixture", isDefault=True)],
                      nextCursor=None)
    elif method == "config/read":
        result = dict(config={})
    elif method == "configRequirements/read":
        result = dict(requirements=None)
    elif method == "skills/list":
        result = dict(data=[])
    elif method == "turn/start":
        turn = dict(id=str(uuid.uuid4()), status="inProgress")
        user = dict(type="userMessage", id=f"user-{turn['id']}", content=params["input"])
        items.append(dict(turnId=turn["id"], item=user, completedAtMs=time.time_ns() // 1_000_000))
        persist()
        send(id=request_id, result=dict(turn=turn))
        event("turn/started", turn=turn)
        item = dict(type="agentMessage", id=f"reply-{turn['id']}", text="")
        event("item/started", turnId=turn["id"], item=item)
        event("item/agentMessage/delta", turnId=turn["id"], itemId=item["id"],
              delta="Native streaming first")
        time.sleep(1.5)
        event("item/agentMessage/delta", turnId=turn["id"], itemId=item["id"],
              delta=" and second.")
        item["text"] = reply
        items.append(dict(turnId=turn["id"], item=item, completedAtMs=time.time_ns() // 1_000_000))
        persist()
        event("item/completed", turnId=turn["id"], item=item)
        send(id="native-question", method="item/tool/requestUserInput",
             params=dict(threadId=thread["id"], turnId=turn["id"], itemId="native-question-item",
                         questions=[dict(id="color", header="Color", question="Which color do you prefer?",
                                         isOther=True, isSecret=False,
                                         options=[dict(label="Red", description="Choose Red.")])],
                         isBlocking=True))
        continue
    elif request_id == "native-question" and method is None:
        (root / "answer.json").write_text(json.dumps(request), encoding="utf-8")
        event("serverRequest/resolved", requestId=request_id)
        event("turn/completed", turn=dict(turn, status="completed"))
        continue
    else:
        result = {}
    if request_id is not None:
        send(id=request_id, result=result)
