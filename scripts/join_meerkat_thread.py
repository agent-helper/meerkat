"""Session Link 3, acceptance 6a: a terminal joins meerkat's own Codex thread on the shared daemon.

Runs the live test `agent_chat::live::live_owned_codex_runs_on_the_daemon`: meerkat's conversation runs a
turn on the daemon, prints `THREAD <id>` and `CWD <dir>`, and stays on the thread. This script then starts
`codex resume <id>` in a PTY in that directory, without -c/--enable/--disable/--search (any of them makes the
TUI fall back to an embedded app-server), types one turn there and checks that the TUI stayed on the shared
daemon and that meerkat's conversation followed the turn. The TUI is closed, then the test ends and deletes
the thread.

The daemon must already run; this script never starts, stops or restarts it.

Usage:
  uv run --with pyte python3 scripts/join_meerkat_thread.py [work-dir]

The work dir (default: a new temp dir) receives screens.txt and test.log. Accepting the TUI's trust prompt
writes a `[projects."<test dir>"]` table into config.toml, and the TUI saves the typed prompt in history.jsonl;
both are removed again at the end, by rewriting the user's real files in CODEX_HOME without Codex's lock. No
other Codex (another TUI, `codex exec`, the Codex app; the daemon aside) may be in use while this script runs:
a prompt it saves to history.jsonl meanwhile could be lost.
"""

import json
import os
import pty
import queue
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

import pyte

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
APP_BUNDLE_CODEX = "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex"
CODEX = os.environ.get("CODEX_BIN") or shutil.which("codex") or APP_BUNDLE_CODEX
CODEX_HOME = os.environ.get("CODEX_HOME") or os.path.expanduser("~/.codex")
SOCK = os.path.join(CODEX_HOME, "app-server-control", "app-server-control.sock")
CONFIG = os.path.join(CODEX_HOME, "config.toml")
HISTORY = os.path.join(CODEX_HOME, "history.jsonl")
TEST = "agent_chat::live::live_owned_codex_runs_on_the_daemon"
PROMPT = "Reply with the single word: pong"
EMBEDDED = "Running without the shared background server"
COLS, ROWS = 140, 45

results: list[tuple[str, bool, str]] = []


class Term:
    """A program in a PTY, its screen rendered with pyte."""

    def __init__(self, argv: list[str], cwd: str, env: dict, screens: str) -> None:
        import fcntl
        import struct
        import termios

        self.screens = screens
        self.screen = pyte.Screen(COLS, ROWS)
        self.stream = pyte.ByteStream(self.screen)
        self.lock = threading.Lock()
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(cwd)
            os.execvpe(argv[0], argv, env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        threading.Thread(target=self._pump, daemon=True).start()

    def _pump(self) -> None:
        while True:
            try:
                ready, _, _ = select.select([self.fd], [], [], 0.5)
                data = os.read(self.fd, 65536) if ready else b""
            except OSError:
                return
            if ready and not data:
                return
            with self.lock:
                self.stream.feed(data)

    def text(self) -> str:
        with self.lock:
            return "\n".join(line.rstrip() for line in self.screen.display)

    def send(self, data: str) -> None:
        os.write(self.fd, data.encode())

    def type_line(self, text: str) -> None:
        self.send(text)
        time.sleep(0.8)
        self.send("\r")

    def snapshot(self, label: str) -> None:
        with open(self.screens, "a", encoding="utf-8") as f:
            f.write(f"\n===== {label} @ {time.strftime('%H:%M:%S')} =====\n{self.text()}\n")

    def exited(self) -> bool:
        try:
            pid, _ = os.waitpid(self.pid, os.WNOHANG)
        except ChildProcessError:
            return True
        return pid != 0

    def close(self) -> str:
        """Quits the TUI as a user does; signals only if it does not go."""
        self.type_line("/quit")
        if wait_until(self.exited, 15):
            return "quit"
        for sig, how in ((signal.SIGTERM, "SIGTERM"), (signal.SIGKILL, "SIGKILL")):
            try:
                os.kill(self.pid, sig)
            except ProcessLookupError:
                return "quit"
            if wait_until(self.exited, 5):
                return how
        return "still running"


class Test:
    """The live test, its output read line by line on a thread."""

    def __init__(self, done: str, log: str) -> None:
        env = dict(os.environ, MEERKAT_LIVE_JOIN_DONE=done)
        command = ["cargo", "test", "-p", "meerkat-host", "--lib", "--", "--ignored", TEST, "--exact", "--nocapture"]
        print("test:", " ".join(command), flush=True)
        self.process = subprocess.Popen(command, cwd=ROOT, env=env, stdout=subprocess.PIPE,
                                        stderr=subprocess.STDOUT, text=True, bufsize=1)
        self.lines: "queue.Queue[str]" = queue.Queue()
        self.output: list[str] = []
        threading.Thread(target=self._read, args=(log,), daemon=True).start()

    def _read(self, log: str) -> None:
        with open(log, "w", encoding="utf-8") as f:
            for line in self.process.stdout:
                f.write(line)
                f.flush()
                line = line.rstrip("\n")
                self.output.append(line)
                if not line.startswith("update:"):
                    print("  |", line, flush=True)
                self.lines.put(line)

    def line(self, prefix: str, timeout: float) -> str | None:
        """The next line starting with `prefix`, or None once the test ended or `timeout` passed."""
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                line = self.lines.get(timeout=0.5)
            except queue.Empty:
                if self.process.poll() is not None and self.lines.empty():
                    return None
                continue
            if line.startswith(prefix):
                return line
        return None


def wait_until(pred, timeout: float, step: float = 0.5):
    deadline = time.time() + timeout
    while time.time() < deadline:
        got = pred()
        if got:
            return got
        time.sleep(step)
    return None


def record(name: str, ok: bool, detail: str) -> None:
    results.append((name, ok, detail))
    print(f"[{'PASS' if ok else 'FAIL'}] {name}: {detail}", flush=True)


def read(path: str) -> bytes | None:
    try:
        with open(path, "rb") as f:
            return f.read()
    except FileNotFoundError:
        return None


def replace(path: str, data: bytes) -> None:
    """Atomically, keeping the file's mode. Takes no lock of Codex's: no Codex may write the file
    meanwhile. A failed write leaves no temporary file behind."""
    mode = os.stat(path).st_mode & 0o777
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path), prefix=".meerkat-")
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except FileNotFoundError:
            pass
        raise


def restore_config(before: bytes | None, cwd: str) -> str:
    """Removes the tables naming the test directory that the TUI added to config.toml, if that
    gives back exactly the file as it was; otherwise leaves the file and reports the difference."""
    after = read(CONFIG)
    if after == before:
        return "config.toml unchanged"
    if before is None or after is None:
        return f"config.toml {'created' if before is None else 'removed'} during the run: left as is"
    names = {cwd, os.path.realpath(cwd), cwd.removeprefix("/private")}
    kept: list[str] = []
    skip = False
    for line in after.decode().splitlines(keepends=True):
        if line.startswith("["):
            skip = any(f'"{name}"' in line for name in names)
            if skip and kept and kept[-1].strip() == "":
                kept.pop()
        if not skip:
            kept.append(line)
    cleaned = "".join(kept).encode()
    if cleaned == before:
        replace(CONFIG, cleaned)
        return "config.toml: removed the test directory's trust table; now identical to before the run"
    import difflib

    diff = "".join(difflib.unified_diff(before.decode().splitlines(True), after.decode().splitlines(True),
                                        "before", "after"))
    return f"WARNING: config.toml changed otherwise during the run, left as is:\n{diff}"


def drop_history(thread: str) -> str:
    """Removes the lines of `thread` from the TUI's prompt history."""
    data = read(HISTORY)
    if data is None:
        return "history.jsonl absent"
    lines = data.decode().splitlines(keepends=True)

    def ours(line: str) -> bool:
        try:
            return json.loads(line).get("session_id") == thread
        except (json.JSONDecodeError, AttributeError):
            return False

    kept = [line for line in lines if not ours(line)]
    if len(kept) == len(lines):
        return "history.jsonl: nothing of the test thread"
    replace(HISTORY, "".join(kept).encode())
    return f"history.jsonl: removed {len(lines) - len(kept)} line(s) of the test thread"


def ready(term: Term) -> bool:
    """Answers first-run screens; true once the composer shows."""
    screen = term.text()
    lower = screen.lower()
    if "trust" in lower and ("directory" in lower or "folder" in lower or "project" in lower) \
            and "hook" not in lower:
        term.snapshot("trust prompt")
        term.send("\r")  # "Yes, continue": the table it writes is removed at the end
        time.sleep(2)
        return False
    if "hooks need review" in lower:
        term.snapshot("hooks review")
        term.send("3")  # Continue without trusting: nothing is written
        time.sleep(2)
        return False
    if "update available" in lower:
        term.snapshot("update prompt")
        term.send("\x1b[B\r")  # Skip
        time.sleep(2)
        return False
    return "context left" in lower or "send" in lower or "› " in screen


def main() -> int:
    work = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else tempfile.mkdtemp(prefix="join-meerkat-")
    os.makedirs(work, exist_ok=True)
    screens, log, done = (os.path.join(work, name) for name in ("screens.txt", "test.log", "tui-closed"))
    for path in (screens, done):
        if os.path.exists(path):
            os.remove(path)
    version = subprocess.run([CODEX, "--version"], capture_output=True, text=True, timeout=20)
    print(f"codex={CODEX} {(version.stdout or version.stderr).strip()} work={work}", flush=True)
    if not os.path.exists(SOCK):
        print(f"FAIL: needs a running Codex daemon (需要已运行的 daemon): {SOCK} does not exist. "
              "Start `codex` in a terminal first; this script never starts it.", flush=True)
        return 1
    config_before = read(CONFIG)
    test = Test(done, log)
    term = None
    thread = cwd = None
    try:
        line = test.line("THREAD ", 900)
        thread = line.split()[1] if line else None
        line = test.line("CWD ", 30)
        cwd = line[len("CWD "):] if line else None
        record("meerkat's conversation runs on the daemon", bool(thread and cwd), f"thread={thread} cwd={cwd}")
        if not (thread and cwd):
            return 1
        env = {k: v for k, v in os.environ.items() if not k.startswith("CLAUDE")}
        env["TERM"] = "xterm-256color"
        term = Term([CODEX, "resume", thread], cwd, env, screens)
        up = wait_until(lambda: ready(term), 90)
        time.sleep(3)
        term.snapshot("resumed")
        embedded = EMBEDDED in term.text()
        record("TUI resumed on the shared daemon", bool(up) and not embedded and not term.exited(),
               f"composer={bool(up)} embedded_warning={embedded}")
        if not up or embedded:
            return 1
        term.type_line(PROMPT)
        followed = test.line("FOLLOWED ", 180)
        wait_until(lambda: "pong" in term.text().lower().replace(PROMPT.lower(), ""), 30)
        term.snapshot("after the TUI turn")
        shown = "pong" in term.text().lower().replace(PROMPT.lower(), "")
        detail = followed or "no FOLLOWED line"
        ok = bool(followed) and "following=true" in followed and json.dumps(PROMPT) in followed \
            and "pong" in followed.split(" reply=", 1)[-1].lower()
        record("the TUI's turn reached meerkat's conversation", ok and shown,
               f"{detail} reply_in_tui={shown}")
    finally:
        if term:
            term.snapshot("before quit")
            print(f"TUI closed: {term.close()}", flush=True)
        open(done, "w").close()
        try:
            code = test.process.wait(timeout=180)
        except subprocess.TimeoutExpired:
            test.process.terminate()
            code = test.process.wait(timeout=30)
        passed = code == 0 and any("1 passed" in line for line in test.output)
        record("live test", passed, f"exit={code}")
        if cwd:
            print(restore_config(config_before, cwd), flush=True)
        if thread:
            print(drop_history(thread), flush=True)
    failed = [name for name, ok, _ in results if not ok]
    print("FAIL" if failed else "PASS", "join_meerkat_thread", failed or "", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
