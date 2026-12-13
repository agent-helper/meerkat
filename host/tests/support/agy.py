#!/usr/bin/env python3
"""ACP peer for the two-client Host test. Each prompt waits for explicit approval."""
import json
import sys


def send(**message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)


if "--version" in sys.argv:
    print("1.5.14")
    sys.exit(0)
assert sys.argv[1] == "acp"
session = "test-acp-session"
turn = 0
prompt_id = None
for line in sys.stdin:
    msg = json.loads(line)
    method = msg.get("method")
    args = msg.get("params", {})
    if method == "initialize":
        send(id=msg["id"], result={"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"resume": {}}}})
    elif method == "session/new":
        send(id=msg["id"], result={"sessionId": session})
    elif method == "session/resume":
        assert args["sessionId"] == session
        turn = 2
        send(id=msg["id"], result={})
    elif method == "session/prompt":
        turn += 1
        assert args["sessionId"] == session
        assert args["prompt"][0]["text"] == ["first", "second", "third"][turn - 1]
        if turn == 3:
            send(method="session/update", params={"sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "resumed"},
            }})
            send(id=msg["id"], result={"stopReason": "end_turn"})
            continue
        prompt_id = msg["id"]
        send(id=f"permission-{turn}", method="session/request_permission", params={
            "sessionId": session,
            "toolCall": {"toolCallId": f"call-{turn}", "title": "Run test", "kind": "execute"},
            "options": [
                {"optionId": "no", "name": "Deny", "kind": "reject_once"},
                {"optionId": "yes", "name": "Allow once", "kind": "allow_once"},
            ],
        })
    elif method is None:
        assert msg["id"] == f"permission-{turn}"
        assert msg["result"]["outcome"] == {"outcome": "selected", "optionId": "yes"}
        send(method="session/update", params={"sessionId": session, "update": {
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": f"approved {turn}"},
        }})
        send(id=prompt_id, result={"stopReason": "end_turn"})
    elif method == "session/close":
        send(id=msg["id"], result={})
    elif "id" in msg:
        send(id=msg["id"], error={"code": -32601, "message": "Method not found"})
