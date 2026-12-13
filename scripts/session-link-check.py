#!/usr/bin/env python3
"""Session Link 1, 2 and 3: checks meerkat against the real Claude Code / Codex CLIs.

Plan 1 (default): owned conversations (turns, resume after release). Its fork check went
with the desktop's in-process State (d7d8913); no live test replaces it yet.
Plan 2 (--discovery): sessions running in other processes are discovered and vanish
when their process exits (Claude's live registry); an unsent Codex thread that another
process holds stays hidden.
Plan 3 (--daemon): Codex's shared app-server daemon, which must already run (this script
and the tests never start, stop or restart it): another client's thread is listed as
shared with the daemon's status, meerkat's own Codex conversation runs on the daemon,
and a terminal's `codex resume` joins that thread, its turn followed by meerkat
(`scripts/join_meerkat_thread.py`, run with `uv run --with pyte`).

Without --live it only prints the commands and versions (read-only). With --live it
runs the ignored `live_` tests, which start real CLIs with the user's logins (prompts
are tiny or absent) and need no credentials from this script. Every thread they make
lives in a temporary directory and is deleted afterwards.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys

CODEX_APP = "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex"
TESTS = [
    "agent_chat::live::live_owned_claude_reads_claude_md",
    "agent_chat::live::live_resume_after_release_codex",
]
DISCOVERY_TESTS = [
    "session_list::live::live_discovers_a_running_claude_session_as_external",
    "session_list::live::live_codex_unsent_held_thread_stays_hidden",
]
DAEMON_TESTS = [
    "session_list::live::live_daemon_thread_is_listed_as_shared_with_status",
    "agent_chat::live::live_owned_codex_runs_on_the_daemon",
]
JOIN = os.path.join("scripts", "join_meerkat_thread.py")
# The live tests are in the `meerkat-host` lib.
HOST = ["cargo", "test", "-p", "meerkat-host", "--lib", "--", "--ignored"]
COMMAND = HOST + ["live_", "--nocapture"]


def command_for(name):
    return HOST + [name, "--exact", "--nocapture"]


def version(path):
    if not path or not os.path.exists(path):
        return "not found"
    try:
        out = subprocess.run([path, "--version"], capture_output=True, text=True, timeout=20)
        return (out.stdout or out.stderr).strip()
    except Exception as error:
        return f"error: {error}"


def daemon(codex):
    """What `codex app-server daemon version` says (read-only; it starts nothing)."""
    home = os.environ.get("CODEX_HOME") or os.path.expanduser("~/.codex")
    socket = os.path.join(home, "app-server-control", "app-server-control.sock")
    if not os.path.exists(socket):
        return False, f"no socket at {socket}"
    try:
        out = subprocess.run([codex, "app-server", "daemon", "version"],
                             capture_output=True, text=True, timeout=20)
        info = json.loads(out.stdout)
    except Exception as error:
        return False, f"cannot ask {codex}: {error}"
    return info.get("status") == "running", json.dumps(info)


def run(command, root):
    process = subprocess.run(command, cwd=root, capture_output=True, text=True)
    sys.stdout.write("".join(line for line in process.stdout.splitlines(True)
                             if not line.startswith("update:")))
    sys.stderr.write(process.stderr)
    return process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true", help="run the real turns")
    group = parser.add_mutually_exclusive_group()
    group.add_argument(
        "--discovery", action="store_true", help="plan 2 discovery tests instead of plan 1's"
    )
    group.add_argument(
        "--daemon", action="store_true", help="plan 3 shared-daemon tests instead of plan 1's"
    )
    args = parser.parse_args()
    live = args.live
    claude = shutil.which("claude") or os.path.expanduser("~/.local/bin/claude")
    codex = shutil.which("codex") or CODEX_APP
    print(f"claude: {claude} -> {version(claude)}")
    print(f"codex:  {codex} -> {version(codex)}")
    names = DISCOVERY_TESTS if args.discovery else DAEMON_TESTS if args.daemon else TESTS
    if args.daemon:
        running, info = daemon(codex)
        print(f"daemon: {info}")
    print("command:", " ".join(COMMAND))
    if not live:
        print("dry run; pass --live to start real turns")
        return 0
    if args.daemon and not running:
        print("FAIL  needs a running Codex daemon (需要已运行的 daemon); it is never started here")
        return 1
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    failed = False
    for name in names:
        process = run(command_for(name), root)
        ok = process.returncode == 0 and "1 passed" in process.stdout
        failed |= not ok
        print(f"{'PASS' if ok else 'FAIL'}  {name.rsplit('::', 1)[-1]}")
    if args.daemon:
        process = run(["uv", "run", "-q", "--with", "pyte", "python3", JOIN], root)
        ok = process.returncode == 0
        failed |= not ok
        print(f"{'PASS' if ok else 'FAIL'}  join_meerkat_thread (codex resume in a PTY, 6a)")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
