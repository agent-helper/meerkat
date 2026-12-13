"""Exercise the real native event loop with opt-in diagnostics and isolated config."""
import argparse
import json
import os
import pathlib
import sqlite3
import struct
import subprocess
import tempfile

ROOT=pathlib.Path(__file__).resolve().parents[1]


def run_self_test(binary, directory, output, env, log_name):
    for capture in output.glob("*.png"):
        capture.unlink()
    log_path = output / log_name
    command = [str(binary.resolve()), "--self-test", "--config-dir", directory,
               "--capture-dir", str(output)]
    if log_name == "native-restart.log":
        command.append("--self-test-restart")
    # The diagnostics Host inherits stderr. A file lets us observe desktop
    # exit even if the Host survives an abort with its log descriptor open.
    try:
        with log_path.open("wb") as log:
            process = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT,
                                     timeout=90, env=env)
    finally:
        app_logs = sorted((pathlib.Path(directory) / "logs").glob("*.log"))
        (output / "native-app.log").write_text(
            "\n".join(path.read_text(errors="replace") for path in app_logs)
        )
    return process, log_path.read_text(errors="replace")


if __name__=="__main__":
    parser=argparse.ArgumentParser();parser.add_argument("binary",type=pathlib.Path)
    parser.add_argument("--animation",choices=["Meerkat","Otter"],default="Meerkat")
    parser.add_argument("--language",choices=["Auto","Chinese","English"],default="Auto")
    # Dark/Light force the window theme so screenshots do not depend on the macOS appearance.
    parser.add_argument("--appearance",choices=["System","Light","Dark"],default="System")
    args=parser.parse_args()
    output=ROOT/"verification";output.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="meerkat-verify-") as directory:
        # Keep the short diagnostic observation windows independent of the slower default.
        settings={"fps":15,"desktop_animation":args.animation,"language":args.language,"appearance":args.appearance}
        settings["main_window_size"]=[1040,720]
        if os.name == "nt":
            # Keep the verification window inside a 1080p display at 125–150% DPI.
            settings["main_window_size"]=[800,500]
        (pathlib.Path(directory)/"settings.json").write_text(json.dumps(settings)+"\n")
        # The real Codex app-server uses its DB, so JSONL alone cannot supply history.
        # A read-only peer keeps this verification independent of installed Agent CLIs.
        fixture=pathlib.Path(directory)/"codex-fixture"
        fixture.write_text((ROOT/"scripts/native_codex_fixture.py").read_text())
        fixture.chmod(0o755)
        with sqlite3.connect(pathlib.Path(directory)/"host.sqlite3") as db:
            db.executescript((ROOT/"crates/meerkat-host/src/schema.sql").read_text())
            db.execute("UPDATE host_settings SET settings = ? WHERE id = 1",
                       [json.dumps({"runtime_paths":{"codex":str(fixture),"claude":"/nonexistent/native-claude"}})])
        # Native history fixtures live beside isolated settings, never in the user's CLI homes.
        # Replies carry Markdown so screenshots show headings, lists, tables, quotes and code.
        codex_root=pathlib.Path(directory)/"codex"
        claude_root=pathlib.Path(directory)/"claude"
        def jsonl(path, rows):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("".join(json.dumps(row)+"\n" for row in rows))
        jsonl(codex_root/"sessions/2026/10/16/rollout-verify-codex.jsonl", [
            {"type":"session_meta","payload":{"id":"verify-codex","cwd":"/demo/project","source":"cli"}},
            {"type":"event_msg","payload":{"type":"user_message","message":"Review the desktop companion layout."}},
            {"type":"event_msg","payload":{"type":"agent_message","message":"The compact title bar and sidebar are ready for review.\n\n- Inline `code`, **bold** and *italic* text\n- A long path: `/Users/me/Documents/Projects/meerkat-desktop/src/chat_ui/transcript.rs`\n\n```text\ncargo test --bin meerkat chat_ui\n```"}},
        ])
        jsonl(codex_root/"session_index.jsonl", [{"id":"verify-codex","thread_name":"Desktop layout review"}])
        jsonl(claude_root/"projects/-demo-project/verify-claude.jsonl", [
            {"type":"user","uuid":"u","parentUuid":None,"sessionId":"verify-claude","cwd":"/demo/project","message":{"content":"检查最近会话切换。"}},
            {"type":"assistant","uuid":"a","parentUuid":"u","sessionId":"verify-claude","message":{"content":[{"type":"text","text":"切换 Agent 后，最近会话会**同步刷新**。\n\n## 检查项\n\n1. 侧栏按 `今天` / `昨天` 分组\n2. 气泡靠右，回复渲染 Markdown\n   - [x] 代码块可复制\n   - [ ] 表格不溢出\n\n| 项目 | 状态 |\n|---|---|\n| 字体 | 苹方 Semibold |\n| 链接 | [文档](https://example.com) |\n\n> 引用内容用左侧竖条标出。\n\n```rust\nfn main() {\n    println!(\"meerkat\");\n}\n```"}]}},
            {"type":"ai-title","sessionId":"verify-claude","aiTitle":"验证 Agent 历史会话"},
        ])
        env=dict(os.environ, CODEX_HOME=str(codex_root), CLAUDE_CONFIG_DIR=str(claude_root))
        process, first_log = run_self_test(args.binary, directory, output, env, "native.log")
        print(first_log, end="")
        assert process.returncode==0,f"exit={process.returncode}; see verification/native-app.log\n{first_log}"
        assert "SELF_TEST_PASS" in first_log,first_log
        desktop_png=(output/"desktop.png").read_bytes()
        display_scale=struct.unpack(">II",desktop_png[16:24])[0]/128
        chat_size=(800,500) if os.name == "nt" else (1040,720)
        for kind,logical in [("desktop",(128,128)), *[(name,chat_size) for name in ("settings","chat-empty","chat-messages","chat-codex-history","chat-claude-history","chat-panes","chat-pane-alert","mission-control")]]:
            png=(output/f"{kind}.png").read_bytes();size=struct.unpack(">II",png[16:24])
            expected=tuple(round(value*display_scale) for value in logical)
            assert size==expected,(kind,size,expected)
            assert f"CHECK display {kind}.png:" in first_log
        assert (output/"chat-empty.png").read_bytes() != (output/"chat-messages.png").read_bytes(), "Chat screenshots must show distinct empty and populated states"
        assert not (pathlib.Path(directory)/"conversations.json").exists()
        # Repeat with the saved config to verify restoration across process launches.
        # Restart restores the split workspace: keep those captures separate so
        # chat-empty.png and the first-launch comparisons retain their meaning.
        restart_output = output / "restart"
        restart_output.mkdir(exist_ok=True)
        second, restart_log = run_self_test(args.binary, directory, restart_output, env, "native-restart.log")
        (output / "native-restart.log").write_text(restart_log)
        (output / "native-restart-app.log").write_text((restart_output / "native-app.log").read_text())
        assert second.returncode==0,f"exit={second.returncode}; see verification/native-restart-app.log\n{restart_log}"
        assert "CHECK desktop position restored across launch" in restart_log
        assert "CHECK main window position restored across launch" in restart_log
        assert "SELF_TEST_PASS" in restart_log
        assert not (pathlib.Path(directory)/"conversations.json").exists()
        config=json.loads((pathlib.Path(directory)/"settings.json").read_text())
        assert config["show_desktop"] and config["animate_desktop"]
        assert config["language"]==args.language
        assert config["appearance"]==args.appearance
        assert config["desktop_animation"]==args.animation
        assert "animate_tray" not in config
        assert config["status"]=="Working"
        assert config["desktop_position"] is not None
        assert config["main_window_position"] is not None
        assert config["desktop_position"] != config["main_window_position"]
        (output/"settings.json").write_text(json.dumps(config,indent=2)+"\n")
    print("Native integration verified; no real user config touched.")
