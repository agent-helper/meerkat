#!/usr/bin/env python3
"""Build the pinned, patched Apple FFI for the local Swift package.

Use --bootstrap for a fresh checkout, or --source with a prepared offline cache.
"""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

PACKAGE = Path(__file__).resolve().parent
REPOSITORY = PACKAGE.parents[1]
HOST_TARGET = "aarch64-apple-darwin"


def digest(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_hash(path, expected):
    if digest(path) != expected:
        raise ValueError(f"checksum mismatch: {path}")


def core_digest(root):
    """Fingerprint the Cargo manifest, build script and compiled crate sources."""
    root = Path(root)
    result = hashlib.sha256()
    for path in sorted([root / "Cargo.toml", root / "build.rs", *root.joinpath("src").rglob("*.rs")]):
        result.update(path.relative_to(root).as_posix().encode() + b"\0")
        result.update(bytes.fromhex(digest(path)))
    return result.hexdigest()


def checked(command, **kwargs):
    subprocess.run([str(part) for part in command], check=True, **kwargs)


def prepare_source(checkout, destination, config, repository):
    checkout, destination = Path(checkout), Path(destination)
    actual = subprocess.check_output(["git", "-C", str(checkout), "rev-parse", "HEAD"], text=True).strip()
    if actual != config["ffi_commit"]:
        raise ValueError("upstream checkout HEAD does not match pinned ffi_commit")
    patches = []
    for entry in config["patches"]:
        path = Path(repository) / entry["path"]
        verify_hash(path, entry["sha256"])
        patches.append(path)
    archive = subprocess.check_output(["git", "-C", str(checkout), "archive", config["ffi_commit"]])
    destination.mkdir(parents=True, exist_ok=False)
    with tarfile.open(fileobj=io.BytesIO(archive)) as source:
        source.extractall(destination, filter="data")
    verify_hash(destination / "Cargo.lock", config["source_lock_sha256"])
    # Isolate git apply from any enclosing consumer repository. Otherwise git
    # can silently skip diff --git paths when invoked from its subdirectory.
    checked(["git", "init", "--quiet", destination])
    for patch in patches:
        checked(["git", "apply", "--unidiff-zero", patch], cwd=destination)
    if "core_source" in config:
        core = destination / "meerkat-core"
        shutil.copytree(Path(repository) / config["core_source"], core)
        if core_digest(core) != config["core_source_sha256"]:
            raise ValueError("vendored Iroh source does not match the Apple build inputs")
    (destination / ".meerkat-prepared").write_text(config["ffi_commit"] + "\n")


def toolchains():
    commands = {"rustc": ["rustc", "--version"], "swift": ["swift", "--version"], "xcode": ["xcodebuild", "-version"]}
    return {name: subprocess.check_output(command, text=True).strip() for name, command in commands.items()}


def publish_artifacts(stage, artifacts):
    """Publish a complete ABI set; failed rename restores the previous set."""
    previous = stage.parent / "artifacts-previous"
    if previous.exists():
        raise ValueError("previous artifact backup exists; inspect interrupted publication first")
    had_previous = artifacts.exists()
    if had_previous:
        artifacts.rename(previous)
    try:
        stage.rename(artifacts)
    except BaseException:
        if had_previous:
            previous.rename(artifacts)
        raise
    if had_previous:
        shutil.rmtree(previous)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    inputs = parser.add_mutually_exclusive_group(required=True)
    inputs.add_argument("--bootstrap", action="store_true", help="fetch pinned upstream source and locked Cargo dependencies")
    inputs.add_argument("--source", type=Path, help="existing exact upstream git checkout; working edits are ignored")
    parser.add_argument("--cargo-target-dir", type=Path, help="optional reusable compiler cache; never a runtime dependency")
    parser.add_argument("--prepare-only", action="store_true", help="verify pins and prepare source without compiling")
    args = parser.parse_args()
    config = json.loads((PACKAGE / "versions.json").read_text())
    actual_tools = toolchains()
    source = PACKAGE / "Build/source"
    if source.exists():
        if not (source / ".meerkat-prepared").is_file():
            raise ValueError("refusing to replace unrecognized Build/source directory")
        shutil.rmtree(source)
    if args.bootstrap:
        with tempfile.TemporaryDirectory() as directory:
            checked(["git", "init", "--quiet", directory])
            checked(["git", "fetch", "--depth=1", "https://github.com/n0-computer/iroh-ffi.git", config["ffi_commit"]], cwd=directory)
            checked(["git", "checkout", "--quiet", "--detach", "FETCH_HEAD"], cwd=directory)
            prepare_source(directory, source, config, REPOSITORY)
    else:
        prepare_source(args.source.resolve(), source, config, REPOSITORY)
    if args.prepare_only:
        print(f"Verified and prepared {source}")
        return
    cache = (args.cargo_target_dir or REPOSITORY / "target").resolve()
    env = dict(os.environ, CARGO_TARGET_DIR=str(cache), CARGO_NET_OFFLINE="true", CARGO_PROFILE_DEV_DEBUG="0",
               CARGO_INCREMENTAL="0", MACOSX_DEPLOYMENT_TARGET=config["deployment"]["macos"],
               IPHONEOS_DEPLOYMENT_TARGET=config["deployment"]["ios"])
    if args.bootstrap:
        checked(["cargo", "fetch", "--locked", "--target", HOST_TARGET, "--target", "aarch64-apple-ios"],
                cwd=source, env=dict(env, CARGO_NET_OFFLINE="false"))
    # Explicit targets override both CARGO_BUILD_TARGET and inherited build.target.
    # Consume only those target-qualified outputs, never stale unqualified files.
    # Host debug dylib is solely UniFFI metadata input. Both shipped slices are static Release.
    checked(["cargo", "build", "--offline", "--locked", "--lib", "--target", HOST_TARGET], cwd=source, env=env)
    generated = PACKAGE / "Build/generated"
    generated.mkdir(parents=True, exist_ok=True)
    checked(["cargo", "run", "--offline", "--locked", "--target", HOST_TARGET, "--bin", "uniffi-bindgen", "--", "generate",
             "--language", "swift", "--metadata-no-deps", "--out-dir", generated, "--library", cache / HOST_TARGET / "debug/libiroh_ffi.dylib",
             "--config", source / "uniffi.toml"], cwd=source, env=env)
    shutil.copyfile(generated / "iroh_ffiFFI.modulemap", generated / "module.modulemap")
    headers = PACKAGE / "Build/headers"
    headers.mkdir(parents=True, exist_ok=True)
    for name in ["iroh_ffiFFI.h", "module.modulemap"]:
        shutil.copyfile(generated / name, headers / name)
    host = subprocess.check_output(["rustc", "-vV"], text=True)
    if "host: aarch64-apple-darwin" not in host:
        raise ValueError("this manifest builds a macOS arm64 + iOS arm64 package; unsupported build host")
    checked(["cargo", "build", "--offline", "--locked", "--release", "--lib", "--target", HOST_TARGET], cwd=source, env=env)
    checked(["cargo", "build", "--offline", "--locked", "--release", "--lib", "--target", "aarch64-apple-ios"], cwd=source, env=env)
    stage = PACKAGE / "Build/artifacts-stage"
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir()
    checked(["xcodebuild", "-create-xcframework", "-library", cache / HOST_TARGET / "release/libiroh_ffi.a", "-headers", headers,
             "-library", cache / "aarch64-apple-ios/release/libiroh_ffi.a", "-headers", headers,
             "-output", stage / "Iroh.xcframework"])
    licenses = stage / "Licenses"
    licenses.mkdir()
    for name in ["LICENSE-MIT", "LICENSE-APACHE"]:
        shutil.copyfile(source / name, licenses / name)
    if "core_source" in config:
        for name in ["LICENSE-MIT", "LICENSE-APACHE", "LICENSE-BSD3"]:
            shutil.copyfile(source / "meerkat-core" / name, licenses / ("iroh-" + name))
    swift_source = stage / "Swift/MeerkatIroh/iroh_ffi.swift"
    swift_source.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(generated / "iroh_ffi.swift", swift_source)
    manifest = {"inputs": config, "toolchains": actual_tools, "outputs": {}}
    for path in sorted(stage.rglob("*")):
        if path.is_file():
            manifest["outputs"][str(path.relative_to(stage))] = {"sha256": digest(path), "bytes": path.stat().st_size}
    (stage / "build-manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    artifacts = PACKAGE / "Artifacts"
    publish_artifacts(stage, artifacts)
    print(f"Static package ready: {artifacts}; run swift test --package-path {PACKAGE}")


if __name__ == "__main__":
    main()
