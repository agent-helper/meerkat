"""Host-only builds and desktop bundle packaging."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


def run_script(script, args, cwd, tools, env):
    bash = "bash"
    if os.name == "nt":
        # Windows also ships a WSL bash that cannot consume these native paths.
        git_exec = Path(subprocess.check_output(["git", "--exec-path"], text=True).strip())
        bash = next(parent / "bin/bash.exe" for parent in git_exec.parents
                    if (parent / "bin/bash.exe").is_file())
    # Run fixture scripts and the build hook with the same Python as unittest.
    python = tools / "python3"
    python.write_text("#!/bin/sh\nexec " + shlex.quote(Path(sys.executable).as_posix())
                      + ' "$@"\n', encoding="utf-8", newline="\n")
    python.chmod(0o755)
    # Prepend after Git Bash initializes PATH so its own uname cannot shadow the fixture.
    command = 'export PATH="$(cd "$1" && pwd):$PATH"; shift; exec bash "$@"'
    return subprocess.run([bash, "-c", command, "build-test", tools.as_posix(),
                           script.as_posix(), *args], cwd=cwd, env=env,
                          capture_output=True, text=True, encoding="utf-8")


class BuildHostService(unittest.TestCase):
    def run_hook(self, fail=False, automatic_id=False, windows=False, out=False, linux=False):
        with tempfile.TemporaryDirectory(prefix="meerkat build 空格 ") as tmp:
            folder = Path(tmp)
            platform = "MINGW64_NT-10.0-20348" if windows else "Linux" if linux else "Darwin"
            uname = folder / "uname"
            uname.write_text(f"#!/bin/sh\necho {platform}\n", newline="\n")
            uname.chmod(0o755)
            cargo = folder / "cargo"
            cargo.write_text("#!/usr/bin/env python3\n"
                             "import json, os, sys\n"
                             "with open(os.environ['BUILD_LOG'], 'a') as f:\n"
                             " f.write(json.dumps([sys.argv[1:], os.environ.get('MEERKAT_HOST_BUILD_ID')])+'\\n')\n"
                             "sys.exit(7 if os.environ.get('FAIL_HOST') and 'meerkat-host-cli' in sys.argv else 0)\n", newline="\n")
            cargo.chmod(0o755)
            signer = folder / "codesign"
            signer.write_text("#!/usr/bin/env python3\nimport json, os, sys\nwith open(os.environ['BUILD_LOG'], 'a') as f: f.write(json.dumps([['codesign'] + sys.argv[1:], os.environ.get('MEERKAT_HOST_BUILD_ID')])+'\\n')\n", newline="\n")
            if linux:
                # No codesign on Linux runners: the fake logs the call, then fails like a missing tool.
                signer.write_text(signer.read_text() + "sys.exit(127)\n", newline="\n")
            signer.chmod(0o755)
            if out:
                # `rustc -vV` names the target; the fake cargo leaves the built files.
                rustc = folder / "rustc"
                triple = "x86_64-pc-windows-msvc" if windows else "x86_64-unknown-linux-gnu"
                rustc.write_text(f"#!/bin/sh\necho 'rustc 1.0.0'\necho 'host: {triple}'\n", newline="\n")
                rustc.chmod(0o755)
                cargo.write_text(cargo.read_text().replace(
                    "sys.exit(", "t = os.environ.get('CARGO_TARGET_DIR')\n"
                    "if t and '--profile' in sys.argv and 'meerkat-host-cli' in sys.argv:\n"
                    " os.makedirs(t + '/host', exist_ok=True)\n"
                    " for n in ['meerkat-host', 'meerkat-hook']:\n"
                    "  open(t + '/host/' + n + ('.exe' if os.environ.get('WIN') else ''), 'w').write(n)\n"
                    "sys.exit(", 1), newline="\n")
            log = folder / "calls"
            env = dict(os.environ,
                       BUILD_LOG=str(log), MEERKAT_HOST_BUILD_ID="test-build",
                       FAIL_HOST="1" if fail else "")
            if out:
                env["CARGO_TARGET_DIR"] = (folder / "tgt").as_posix()
                if windows:
                    env["WIN"] = "1"
            if automatic_id:
                env.pop("MEERKAT_HOST_BUILD_ID", None)
            result = run_script(ROOT / "scripts/build_host_service.sh",
                                ["--out", (folder / "dist out").as_posix()] if out else [],
                                folder, folder, env)
            calls = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
            if out:
                names = sorted(p.name for p in (folder / "dist out").glob("*")) if (folder / "dist out").exists() else []
                return result, calls, names
            return result, calls

    def test_host_uses_unwind_profile_and_desktop_is_not_built(self):
        result, calls = self.run_hook()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls, [
            [["build", "-p", "meerkat-host-cli", "--bin", "meerkat-host", "--profile", "host", "--locked"], "test-build"],
            [["codesign", "--force", "-s", "-", "--options", "runtime", "--timestamp", "target/host/meerkat-host"], "test-build"],
        ])

    def test_automatic_build_id_is_stable_and_shared(self):
        first, calls = self.run_hook(automatic_id=True)
        second, again = self.run_hook(automatic_id=True)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(second.returncode, 0, second.stderr)
        identity = calls[0][1]
        self.assertRegex(identity, r"^[0-9a-f]{24}$")
        self.assertTrue(all(call[1] == identity for call in calls + again))

    def test_windows_builds_the_hook_forwarder_beside_the_host_and_signs_nothing(self):
        result, calls = self.run_hook(windows=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls, [
            [["build", "-p", "meerkat-host-cli", "--bin", "meerkat-host", "--bin", "meerkat-hook",
              "--profile", "host", "--locked"], "test-build"],
        ])

    def host_version(self):
        for line in (ROOT / "host/Cargo.toml").read_text().splitlines():
            if line.startswith("version"):
                return line.split('"')[1]

    def test_out_dir_names_assets_by_version_and_target(self):
        version = self.host_version()
        result, calls, names = self.run_hook(out=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(names, [f"meerkat-host-{version}-x86_64-unknown-linux-gnu"])
        self.assertFalse(any(call[0][:3] == ["build", "-p", "meerkat"] for call in calls))
        self.assertEqual(calls[0][0][:3], ["build", "-p", "meerkat-host-cli"])

    def test_out_dir_on_windows_adds_the_hook_companion(self):
        version = self.host_version()
        result, calls, names = self.run_hook(out=True, windows=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(names, [
            f"meerkat-hook-{version}-x86_64-pc-windows-msvc.exe",
            f"meerkat-host-{version}-x86_64-pc-windows-msvc.exe",
        ])
        self.assertEqual(len(calls), 1)

    def test_linux_builds_the_host_without_codesign(self):
        result, calls = self.run_hook(linux=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls, [
            [["build", "-p", "meerkat-host-cli", "--bin", "meerkat-host", "--profile", "host", "--locked"], "test-build"],
        ])

    def test_linux_out_dir_never_calls_codesign(self):
        version = self.host_version()
        result, calls, names = self.run_hook(out=True, linux=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(names, [f"meerkat-host-{version}-x86_64-unknown-linux-gnu"])
        self.assertFalse(any(call[0][0] == "codesign" for call in calls))

    def test_script_does_not_build_the_desktop(self):
        self.assertNotIn("cargo build -p meerkat ", (ROOT / "scripts/build_host_service.sh").read_text())
        for kwargs in ({}, {"windows": True}, {"linux": True}, {"out": True}):
            result, calls = self.run_hook(**kwargs)[:2]
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(any(c[0][:3] == ["build", "-p", "meerkat"] for c in calls), kwargs)

    def test_packager_bundles_the_host_and_runs_the_desktop_hook(self):
        manifest = (ROOT / "desktop/Cargo.toml").read_text()
        line = next(l for l in manifest.splitlines() if l.startswith("binaries"))
        self.assertIn("meerkat-host", line)
        self.assertIn('before-packaging-command = "bash ../scripts/build_desktop.sh"', manifest)

    def test_failed_host_build_stops_packaging(self):
        result, calls = self.run_hook(fail=True)
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assertEqual(len(calls), 1)


class DesktopBundle(unittest.TestCase):
    def run_bundle(self, windows=False, fail=False):
        with tempfile.TemporaryDirectory(prefix="meerkat desktop 空格 ") as tmp:
            root = Path(tmp)
            (root / "scripts").mkdir()
            (root / "desktop").mkdir()
            for name in ["build_host_service.sh", "build_desktop.sh"]:
                (root / "scripts" / name).write_bytes((ROOT / "scripts" / name).read_bytes())
            tools = root / "tools"
            tools.mkdir()
            for name, body in {
                "uname": "#!/bin/sh\necho " + ("MINGW64_NT" if windows else "Darwin") + "\n",
                "codesign": "#!/bin/sh\nexit 0\n",
                "cargo": """#!/usr/bin/env python3
import os, sys, json
from pathlib import Path
with open(os.environ['BUILD_LOG'], 'a') as f:
    f.write(json.dumps(sys.argv[1:]) + '\\n')
if os.environ.get('FAIL_HOST') and 'meerkat-host-cli' in sys.argv: sys.exit(7)
built = Path(os.environ['CARGO_TARGET_DIR'])
profile = 'host' if 'meerkat-host-cli' in sys.argv else 'release'
(built / profile).mkdir(parents=True, exist_ok=True)
for name in (['meerkat-host', 'meerkat-hook'] if profile == 'host' else ['meerkat']):
    (built / profile / (name + ('.exe' if os.environ.get('WIN') else ''))).write_text(profile + name)
""",
            }.items():
                p = tools / name
                p.write_text(body, newline="\n")
                p.chmod(0o755)
            built = root / "custom target"
            log = root / "calls"
            env = dict(os.environ, BUILD_LOG=str(log),
                       MEERKAT_HOST_BUILD_ID="test-build", CARGO_TARGET_DIR=built.as_posix(),
                       WIN="1" if windows else "", FAIL_HOST="1" if fail else "")
            result = run_script(root / "scripts/build_desktop.sh", [], root / "desktop", tools, env)
            calls = [json.loads(line) for line in log.read_text().splitlines()]
            host = built / 'release' / ('meerkat-host.exe' if windows else 'meerkat-host')
            hook = root / 'desktop/.host-bundle/meerkat-hook.exe'
            return result, calls, host.read_text() if host.exists() else None, hook.read_text() if hook.exists() else None

    def test_desktop_hook_builds_separate_profiles_and_stages_host(self):
        result, calls, host, hook = self.run_bundle()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('--profile', calls[0])
        self.assertIn('host', calls[0])
        self.assertEqual(calls[-1], ['build', '-p', 'meerkat', '--release', '--locked'])
        self.assertEqual(host, 'hostmeerkat-host')
        self.assertIsNone(hook)

    def test_windows_hook_companion_is_staged_for_the_installer(self):
        result, calls, host, hook = self.run_bundle(windows=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(host, 'hostmeerkat-host')
        self.assertEqual(hook, 'hostmeerkat-hook')

    def test_failed_host_build_never_builds_desktop_or_copies_a_host(self):
        result, calls, host, hook = self.run_bundle(fail=True)
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assertEqual(len(calls), 1)
        self.assertIsNone(host)
        self.assertIsNone(hook)


if __name__ == "__main__":
    unittest.main()
