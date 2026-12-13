#!/usr/bin/python3
"""ACP stdio fixture. Its workspace is a fresh temporary directory."""
import json
import os
import sys

if "--version" in sys.argv:
    print("1.5.14")
    sys.exit(0)
assert sys.argv[1:] == ["acp"]
with open("pid", "w") as pid:
    pid.write(str(os.getpid()))


def frame(**fields):
    print(json.dumps(dict(jsonrpc="2.0", **fields)), flush=True)


def update(**fields):
    frame(method="session/update", params=dict(sessionId=session, update=fields))


session = "acp-session"
prompt_id = None
for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    ident = request.get("id")
    params = request.get("params", {})
    if method == "initialize":
        assert params["protocolVersion"] == 1 and params["clientCapabilities"] == {}
        frame(id=ident, result=dict(protocolVersion=1, agentCapabilities=dict(
            sessionCapabilities=dict(resume={},close={}), promptCapabilities=dict(image=True))))
    elif method in ("session/new", "session/resume"):
        assert os.path.samefile(params["cwd"], os.getcwd()) and params["mcpServers"] == []
        if method == "session/resume":
            assert params["sessionId"] == session
            update(sessionUpdate="current_mode_update", currentModeId="auto")
            update(sessionUpdate="usage_update", used=125, size=1000)
        frame(id=ident, result=dict(sessionId=session))
    elif method == "session/set_model":
        assert params == dict(sessionId=session, modelId="gemini-high")
        frame(id=ident, result={})
    elif method == "session/set_mode":
        assert params["sessionId"] == session
        mode = params["modeId"]
        if mode == "refused":
            frame(id=ident, error=dict(code=-32602, message="mode unavailable"))
            continue
        assert mode in ("default", "accept-edits", "auto", "plan")
        update(sessionUpdate="usage_update", used=10, size=100)
        update(sessionUpdate="current_mode_update", currentModeId=mode)
        frame(id=ident, result={})
        update(sessionUpdate="config_option_update", configOptions=[
            dict(category="mode", currentValue=mode, options=[dict(value=mode, name=mode.title())])])
    elif method == "session/prompt":
        assert params["sessionId"] == session
        if params["prompt"][0]["text"] == "direction":
            assert prompt_id is not None and prompt_id != ident
            frame(id=ident, result=dict(stopReason="end_turn"))
            continue
        if params["prompt"][0]["text"] == "refuse steer":
            frame(id=ident, error=dict(code=-32602, message="direction refused"))
            continue
        prompt_id = ident
        text = params["prompt"][0]["text"]
        if text == "broken":
            print("invalid JSON", flush=True)
            continue
        if text in ("approve", "cancel", "persistent-only"):
            update(sessionUpdate="tool_call", toolCallId="tool", title="Read a file", kind="read")
            options = [dict(optionId="persistent", kind="allow_always", name="Always allow")]
            if text != "persistent-only":
                options.append(dict(optionId="once", kind="allow_once", name="Allow once"))
            frame(id="permission", method="session/request_permission", params=dict(
                sessionId=session, toolCall=dict(toolCallId="tool", title="Read a file"), options=options))
        else:
            for chunk in ("hel", "lo"):
                update(sessionUpdate="agent_message_chunk", content=dict(type="text", text=chunk))
            frame(id=ident, result=dict(stopReason="end_turn"))
    elif method == "session/close":
        assert params["sessionId"] == session
        frame(id=ident, result={})
    elif method == "session/cancel":
        assert params["sessionId"] == session
    elif ident == "permission":
        outcome = request["result"]["outcome"]
        assert outcome == (dict(outcome="selected", optionId="once") if text == "approve"
                           else dict(outcome="cancelled"))
        update(sessionUpdate="tool_call_update", toolCallId="tool", status="completed")
        frame(id=prompt_id, result=dict(stopReason="cancelled" if text == "cancel" else "end_turn"))
    else:
        raise AssertionError(method)
