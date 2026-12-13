#!/usr/bin/env python3
"""Explicit live gate. No installation, login, credential copying or permissive fallback."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import signal
import time
import subprocess
import tempfile

SDK_COMMIT = "c10b52c674e5c709c7263544b38e8a5dad10e01d"


def session_groups(session_id):
    """SDK children create new process groups but retain this supervisor session."""
    listing = subprocess.check_output(["/bin/ps", "-axo", "pid="], timeout=5)
    groups = set()
    for value in listing.split():
        try:
            pid = int(value)
            if os.getsid(pid) == session_id:
                groups.add(os.getpgid(pid))
        except (ProcessLookupError, PermissionError):
            continue
    return groups


def cleanup_session(process):
    def remaining_groups():
        # Linux keeps the exited leader visible to ps until its parent reaps it.
        process.poll()
        return session_groups(process.pid)

    for sig, grace in [(signal.SIGTERM, 0.5), (signal.SIGKILL, 2.0)]:
        for group in remaining_groups():
            try:
                os.killpg(group, sig)
            except ProcessLookupError:
                pass
        until = time.monotonic() + grace
        while time.monotonic() < until:
            if not remaining_groups():
                return
            time.sleep(0.02)
    if remaining_groups():
        raise RuntimeError("supervised session cleanup incomplete")


def run_supervised(command, cwd, env, log, timeout):
    # Fail before launch if this environment forbids process enumeration.
    session_groups(os.getsid(0))
    process = subprocess.Popen(command, cwd=cwd, env=env, stdout=log, stderr=log,
                               stdin=subprocess.DEVNULL, start_new_session=True)
    try:
        return process.wait(timeout=timeout)
    finally:
        # Also clean children surviving a failed/panicked test or normal cargo exit.
        try:
            cleanup_session(process)
        finally:
            if process.poll() is None:
                process.kill()
            process.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--auth-env", choices=["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"])
    parser.add_argument("--run-model-tests", action="store_true", help="explicitly spend model quota")
    parser.add_argument("--output", type=Path, default=Path("verification/claude-control-live.json"))
    args = parser.parse_args()
    report = {"sdk_commit": SDK_COMMIT, "platform": platform.platform(), "cli_version": None, "status": "unverified"}
    if not args.run_model_tests:
        report["reason"] = "model calls not authorized; no CLI invoked"
    elif platform.system() != "Darwin":
        report["reason"] = "runtime platform not supported by this verifier"
    elif not args.cli.is_absolute() or not args.cli.is_file() or not os.access(args.cli, os.X_OK):
        report["reason"] = "explicit absolute executable path required"
    elif not args.auth_env or not os.environ.get(args.auth_env):
        report["reason"] = "explicitly selected authentication unavailable"
    else:
        with args.cli.open("rb") as source:
            magic = source.read(4)
        if magic not in [b"\xcf\xfa\xed\xfe", b"\xfe\xed\xfa\xcf", b"\xca\xfe\xba\xbe", b"\xbe\xba\xfe\xca"]:
            report["reason"] = "native macOS executable required; shims rejected"
        else:
            with tempfile.TemporaryDirectory(prefix="meerkat-live-") as temporary:
                root = Path(temporary)
                config = root / "config"
                config.mkdir()
                env = {key: os.environ[key] for key in ["PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME", "TMPDIR"] if key in os.environ}
                # The native CLI gets only this selected auth key via CliOptions.
                env[args.auth_env] = os.environ[args.auth_env]
                env.update(MEERKAT_LIVE_MODEL_TESTS="explicitly-authorized", MEERKAT_LIVE_CLI=str(args.cli), MEERKAT_LIVE_CONFIG=str(config), MEERKAT_LIVE_AUTH_ENV=args.auth_env)
                try:
                    version = subprocess.run([str(args.cli), "--version"], env={"PATH": env.get("PATH", ""), "HOME": str(root), "CLAUDE_CONFIG_DIR": str(config)}, capture_output=True, timeout=15, check=True)
                    match = re.search(rb"\b\d+\.\d+\.\d+\b", version.stdout)
                    if not match:
                        raise ValueError("unrecognized version")
                    report["cli_version"] = match[0].decode("ascii")
                    command = ["cargo", "test", "-p", "claude-code-sdk", "--features", "test-support", "--test", "live_cli", "--", "--ignored", "--test-threads=1"]
                    # Raw model output and any panic details are not copied into the result.
                    with (root / "cargo.log").open("wb") as log:
                        result = run_supervised(command, cwd=Path(__file__).resolve().parents[1], env=env, log=log, timeout=1800)
                    report["status"] = "passed" if result == 0 else "failed"
                    report["scenarios"] = ["read_only_and_two_turns", "controlled_write_allow", "controlled_write_deny", "interrupt_while_waiting_for_approval", "interrupt_running_turn", "explicit_resume_known_session"]
                    report["limitations"] = ["Live abnormal termination not implemented; offline fake covers crash/reaping", "No Windows runtime verification", "Children that deliberately create a new POSIX session are outside supervisor ownership"]
                except (OSError, subprocess.SubprocessError, ValueError, RuntimeError):
                    report["status"] = "failed"
                    report["reason"] = "version/authentication/test preflight failed; details suppressed"
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps(report, ensure_ascii=False))
    return 0 if report["status"] == "passed" else 2


if __name__ == "__main__":
    raise SystemExit(main())
