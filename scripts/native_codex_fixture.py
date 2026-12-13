#!/usr/bin/env python3
"""Read-only Codex app-server fixture for native diagnostics; never runs an Agent."""
import json
import sys

if "--version" in sys.argv:
    print("codex-cli native-fixture")
    sys.exit(0)

THREAD = dict(id="verify-codex", name="Desktop layout review", cwd="/demo/project", updatedAt=1790928000)
REPLY = "The compact title bar and sidebar are ready for review.\n\n- Inline `code`, **bold** and *italic* text\n- A long path: `/Users/me/Documents/Projects/meerkat-desktop/src/chat_ui/transcript.rs`\n\n```text\ncargo test --bin meerkat chat_ui\n```"
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request.get("method")
    if method == "initialize":
        result = dict(userAgent="native-fixture")
    elif method == "project/list":
        result = dict(data=[])
    elif method == "thread/list":
        result = dict(data=[THREAD], nextCursor=None)
    elif method == "thread/items/list":
        result = dict(data=[
            dict(turnId="fixture-turn", item=dict(id="reply", type="agentMessage", text=REPLY)),
            dict(turnId="fixture-turn", item=dict(id="prompt", type="userMessage", content=[dict(type="text", text="Review the desktop companion layout.")])),
        ], nextCursor=None)
    elif method == "thread/read":
        result = dict(thread=THREAD)
    else:
        print(json.dumps(dict(id=request["id"], error=dict(code=-32601, message="read-only native fixture"))), flush=True)
        continue
    print(json.dumps(dict(id=request["id"], result=result)), flush=True)
