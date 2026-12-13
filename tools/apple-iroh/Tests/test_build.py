import hashlib
import importlib.util
import json
import os
from unittest.mock import patch
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "build.py"
spec = importlib.util.spec_from_file_location("apple_build", SCRIPT)
build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(build)


class BuildInputsTests(unittest.TestCase):
    def test_inherited_target_cannot_select_stale_host_artifacts(self):
        for override in (None, "aarch64-apple-ios", "x86_64-unknown-linux-gnu"):
            with self.subTest(override=override), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                package, cache = root / "package", (root / "cache").resolve()
                package.mkdir()
                config = {"toolchains": {}, "deployment": {"macos": "14.0", "ios": "17.5"}}
                (package / "versions.json").write_text(json.dumps(config))
                for profile, filename in (("debug", "libiroh_ffi.dylib"), ("release", "libiroh_ffi.a")):
                    stale = cache / profile / filename
                    stale.parent.mkdir(parents=True)
                    stale.write_text("stale ABI")
                consumed = []
                def prepare(checkout, destination, *_):
                    destination.mkdir(parents=True)
                    # Cargo config is another valid inherited target source.
                    (destination / ".cargo").mkdir()
                    (destination / ".cargo/config.toml").write_text('[build]\ntarget = "aarch64-apple-ios"\n')
                    for name in ("LICENSE-MIT", "LICENSE-APACHE"):
                        (destination / name).write_text("license")
                def run(command, **kwargs):
                    command = [str(item) for item in command]
                    if command[0] == "cargo":
                        # Model Cargo precedence: CLI > env > config. Only current
                        # target-qualified outputs are produced; old host files remain.
                        target = command[command.index("--target") + 1] if "--target" in command else kwargs["env"].get("CARGO_BUILD_TARGET", "aarch64-apple-ios")
                        if command[1] == "build":
                            profile = "release" if "--release" in command else "debug"
                            filename = "libiroh_ffi.a" if profile == "release" else "libiroh_ffi.dylib"
                            output = cache / target / profile / filename
                            output.parent.mkdir(parents=True, exist_ok=True)
                            output.write_text("current ABI")
                        else:
                            self.assertEqual(target, "aarch64-apple-darwin")
                            library = Path(command[command.index("--library") + 1])
                            self.assertEqual(library.read_text(), "current ABI")
                            consumed.append(library)
                            out = Path(command[command.index("--out-dir") + 1])
                            for name in ("iroh_ffiFFI.modulemap", "iroh_ffiFFI.h", "iroh_ffi.swift"):
                                (out / name).write_text("current ABI")
                    elif command[0] == "xcodebuild":
                        libraries = [Path(command[i + 1]) for i, arg in enumerate(command) if arg == "-library"]
                        for library in libraries:
                            self.assertEqual(library.read_text(), "current ABI")
                        consumed.extend(libraries)
                        Path(command[command.index("-output") + 1]).mkdir()
                inherited_env = dict(os.environ)
                inherited_env.pop("CARGO_BUILD_TARGET", None)
                if override is not None:
                    inherited_env["CARGO_BUILD_TARGET"] = override
                argv = ["build.py", "--source", str(root), "--cargo-target-dir", str(cache)]
                with patch.object(build, "PACKAGE", package), patch.object(build, "toolchains", return_value={}), patch.object(build, "prepare_source", side_effect=prepare), patch.object(build, "checked", side_effect=run), patch.object(build.subprocess, "check_output", return_value="host: aarch64-apple-darwin"), patch("sys.argv", argv), patch.dict(os.environ, inherited_env, clear=True):
                    build.main()
                self.assertEqual(len(consumed), 3)
                self.assertTrue(all(path.is_relative_to(cache / "aarch64-apple-darwin") for path in consumed[:2]))
                self.assertEqual((cache / "debug/libiroh_ffi.dylib").read_text(), "stale ABI")
                self.assertEqual((cache / "release/libiroh_ffi.a").read_text(), "stale ABI")

    def test_failed_artifact_publish_restores_complete_old_abi(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            old, stage = root / "Artifacts", root / "stage"
            old.mkdir()
            stage.mkdir()
            for name in ("binary", "swift"):
                (old / name).write_text("old ABI")
                (stage / name).write_text("new ABI")
            rename = Path.rename
            def fail_stage(path, destination):
                if path == stage:
                    raise OSError("publication failure")
                return rename(path, destination)
            with patch.object(Path, "rename", fail_stage):
                with self.assertRaisesRegex(OSError, "publication failure"):
                    build.publish_artifacts(stage, old)
            self.assertEqual((old / "binary").read_text(), "old ABI")
            self.assertEqual((old / "swift").read_text(), "old ABI")
            build.publish_artifacts(stage, old)
            self.assertEqual((old / "binary").read_text(), "new ABI")
            self.assertEqual((old / "swift").read_text(), "new ABI")

    def test_modified_pinned_input_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "patch"
            path.write_bytes(b"approved")
            digest = hashlib.sha256(b"approved").hexdigest()
            build.verify_hash(path, digest)
            path.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "checksum"):
                build.verify_hash(path, digest)

    def test_source_archive_uses_exact_commit_not_dirty_checkout(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "upstream"
            source.mkdir()
            def git(*args):
                return subprocess.check_output(["git", "-C", str(source), *args], stderr=subprocess.DEVNULL).decode().strip()
            git("init")
            (source / "Cargo.lock").write_text("pinned\n")
            git("add", "Cargo.lock")
            git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-m", "fixture")
            commit = git("rev-parse", "HEAD")
            (source / "Cargo.lock").write_text("uncommitted\n")
            config = {"ffi_commit": commit, "source_lock_sha256": hashlib.sha256(b"pinned\n").hexdigest(), "patches": []}
            # A vendored build directory is nested in the consumer's git repo;
            # patches must target the archived upstream, not be silently skipped.
            consumer = root / "consumer"
            subprocess.run(["git", "init", str(consumer)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            patch = root / "change.patch"
            patch.write_text("diff --git a/Cargo.lock b/Cargo.lock\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1 +1 @@\n-pinned\n+patched\n")
            config["patches"] = [{"path": "change.patch", "sha256": hashlib.sha256(patch.read_bytes()).hexdigest()}]
            output = consumer / "prepared"
            build.prepare_source(source, output, config, root)
            self.assertEqual((output / "Cargo.lock").read_text(), "patched\n")
            self.assertEqual((source / "Cargo.lock").read_text(), "uncommitted\n")

    def test_wrong_source_commit_fails_before_creating_output(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "upstream"
            source.mkdir()
            subprocess.run(["git", "init", str(source)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            with self.assertRaises((ValueError, subprocess.CalledProcessError)):
                build.prepare_source(source, root / "prepared", {"ffi_commit": "0" * 40, "patches": []}, root)
            self.assertFalse((root / "prepared").exists())


if __name__ == "__main__":
    unittest.main()
