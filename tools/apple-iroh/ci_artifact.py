#!/usr/bin/env python3
"""Pack, verify, and unpack prebuilt MeerkatIroh artifacts for CI (Xcode Cloud / GitHub Actions).

Compatible with macOS system Python 3.9+ so Xcode Cloud can fetch and verify
prebuilt artifacts without installing Homebrew Python or Rust.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tarfile
import tempfile

PACKAGE = Path(__file__).resolve().parent
VERSIONS_PATH = PACKAGE / "versions.json"
DEFAULT_ARTIFACTS = PACKAGE / "Artifacts"
REQUIRED_RELATIVE_PATHS = (
    "build-manifest.json",
    "Iroh.xcframework/Info.plist",
    "Swift/MeerkatIroh/iroh_ffi.swift",
)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def versions_hash(versions_path: Path = VERSIONS_PATH, short: bool = True) -> str:
    digest = sha256_file(versions_path)
    return digest[:12] if short else digest


def verify_artifacts(artifacts_dir: Path, versions_path: Path = VERSIONS_PATH) -> dict:
    """Verify build-manifest.json inputs match versions.json and every output hash matches."""
    if not artifacts_dir.is_dir():
        raise ValueError(f"artifacts directory does not exist: {artifacts_dir}")

    for rel in REQUIRED_RELATIVE_PATHS:
        if not (artifacts_dir / rel).is_file():
            raise ValueError(f"missing required artifact file: {rel}")

    expected_inputs = json.loads(versions_path.read_text(encoding="utf-8"))
    manifest = json.loads((artifacts_dir / "build-manifest.json").read_text(encoding="utf-8"))

    if manifest.get("inputs") != expected_inputs:
        raise ValueError(
            "artifact build-manifest inputs do not match current tools/apple-iroh/versions.json"
        )

    outputs = manifest.get("outputs")
    if not isinstance(outputs, dict) or not outputs:
        raise ValueError("artifact build-manifest has empty or invalid outputs")

    for rel_path, meta in outputs.items():
        if Path(rel_path).is_absolute() or ".." in Path(rel_path).parts:
            raise ValueError(f"unsafe output path in manifest: {rel_path}")
        target = artifacts_dir / rel_path
        if not target.is_file():
            raise ValueError(f"manifest output missing on disk: {rel_path}")
        expected_bytes = meta.get("bytes")
        actual_bytes = target.stat().st_size
        if expected_bytes != actual_bytes:
            raise ValueError(f"size mismatch for {rel_path}: expected {expected_bytes}, got {actual_bytes}")
        expected_sha = meta.get("sha256")
        actual_sha = sha256_file(target)
        if expected_sha != actual_sha:
            raise ValueError(f"sha256 mismatch for {rel_path}: expected {expected_sha}, got {actual_sha}")

    return manifest


def _safe_extract_tar(archive_path: Path, destination: Path) -> None:
    dest_resolved = destination.resolve()
    with tarfile.open(archive_path, "r:gz") as tar:
        members = tar.getmembers()
        for member in members:
            member_path = Path(member.name)
            if member_path.is_absolute() or ".." in member_path.parts:
                raise ValueError(f"unsafe tar entry path: {member.name}")
            if member.issym() or member.islnk() or member.isdev():
                raise ValueError(f"unsupported tar entry type (link/device): {member.name}")
            target = (destination / member_path).resolve()
            try:
                target.relative_to(dest_resolved)
            except ValueError as exc:
                raise ValueError(f"tar entry escapes destination: {member.name}") from exc
        tar.extractall(destination, members=members)


def pack_artifacts(artifacts_dir: Path, output_archive: Path, versions_path: Path = VERSIONS_PATH) -> str:
    verify_artifacts(artifacts_dir, versions_path)
    output_archive.parent.mkdir(parents=True, exist_ok=True)
    with tarfile.open(output_archive, "w:gz") as tar:
        for path in sorted(artifacts_dir.rglob("*")):
            rel = path.relative_to(artifacts_dir)
            tar.add(path, arcname=rel.as_posix(), recursive=False)
    digest = sha256_file(output_archive)
    sha_file = Path(f"{output_archive}.sha256")
    sha_file.write_text(f"{digest}  {output_archive.name}\n", encoding="utf-8")
    return digest


def unpack_artifacts(
    archive_path: Path,
    artifacts_dir: Path,
    expected_sha256: str = "",
    versions_path: Path = VERSIONS_PATH,
) -> None:
    if expected_sha256:
        actual = sha256_file(archive_path)
        if actual.lower() != expected_sha256.strip().lower():
            raise ValueError(
                f"archive sha256 mismatch: expected {expected_sha256.strip()}, got {actual}"
            )

    artifacts_dir.parent.mkdir(parents=True, exist_ok=True)
    stage = Path(tempfile.mkdtemp(prefix=".artifacts-unpack-", dir=artifacts_dir.parent))
    backup = None
    try:
        _safe_extract_tar(archive_path, stage)
        verify_artifacts(stage, versions_path)
        if artifacts_dir.exists():
            backup = artifacts_dir.parent / f".artifacts-backup-{stage.name}"
            artifacts_dir.rename(backup)
        try:
            stage.rename(artifacts_dir)
        except BaseException:
            if backup is not None and backup.exists():
                backup.rename(artifacts_dir)
            raise
        if backup is not None and backup.exists():
            shutil.rmtree(backup)
    except BaseException:
        if stage.exists():
            shutil.rmtree(stage)
        raise


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p_hash = sub.add_parser("hash", help="Print the content hash of tools/apple-iroh/versions.json")
    p_hash.add_argument("--full", action="store_true", help="Print full 64-char sha256")
    p_hash.add_argument("--versions", type=Path, default=VERSIONS_PATH)

    p_verify = sub.add_parser("verify", help="Verify an Artifacts directory against versions.json")
    p_verify.add_argument("--artifacts", type=Path, default=DEFAULT_ARTIFACTS)
    p_verify.add_argument("--versions", type=Path, default=VERSIONS_PATH)

    p_pack = sub.add_parser("pack", help="Verify and pack Artifacts into a .tar.gz + .sha256")
    p_pack.add_argument("--artifacts", type=Path, default=DEFAULT_ARTIFACTS)
    p_pack.add_argument("--output", type=Path, required=True)
    p_pack.add_argument("--versions", type=Path, default=VERSIONS_PATH)

    p_unpack = sub.add_parser("unpack", help="Verify and atomically unpack a .tar.gz into Artifacts")
    p_unpack.add_argument("--archive", type=Path, required=True)
    p_unpack.add_argument("--artifacts", type=Path, default=DEFAULT_ARTIFACTS)
    p_unpack.add_argument("--sha256", default="", help="Optional expected archive sha256")
    p_unpack.add_argument("--versions", type=Path, default=VERSIONS_PATH)

    args = parser.parse_args(argv)
    if args.command == "hash":
        print(versions_hash(args.versions, short=not args.full))
        return 0
    if args.command == "verify":
        verify_artifacts(args.artifacts, args.versions)
        print(f"Verified artifacts in {args.artifacts}")
        return 0
    if args.command == "pack":
        digest = pack_artifacts(args.artifacts, args.output, args.versions)
        print(f"Packed {args.output} (sha256: {digest})")
        return 0
    if args.command == "unpack":
        unpack_artifacts(args.archive, args.artifacts, expected_sha256=args.sha256, versions_path=args.versions)
        print(f"Unpacked verified artifacts into {args.artifacts}")
        return 0
    return 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        sys.exit(1)
