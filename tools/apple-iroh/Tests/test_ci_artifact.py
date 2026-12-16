import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import ci_artifact  # noqa: E402


def _make_valid_artifacts(root: Path, versions: dict) -> Path:
    artifacts = root / "Artifacts"
    (artifacts / "Iroh.xcframework").mkdir(parents=True)
    (artifacts / "Swift/MeerkatIroh").mkdir(parents=True)
    plist = artifacts / "Iroh.xcframework/Info.plist"
    swift = artifacts / "Swift/MeerkatIroh/iroh_ffi.swift"
    plist.write_text("<plist/>", encoding="utf-8")
    swift.write_text("// generated\n", encoding="utf-8")

    outputs = {}
    for rel in ("Iroh.xcframework/Info.plist", "Swift/MeerkatIroh/iroh_ffi.swift"):
        path = artifacts / rel
        outputs[rel] = {"sha256": ci_artifact.sha256_file(path), "bytes": path.stat().st_size}
    manifest = {"inputs": versions, "toolchains": {}, "outputs": outputs}
    (artifacts / "build-manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    return artifacts


class CiArtifactTests(unittest.TestCase):
    def test_pack_and_unpack_roundtrip(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            versions_data = {"ffi_commit": "abc123", "patches": []}
            versions = root / "versions.json"
            versions.write_text(json.dumps(versions_data), encoding="utf-8")

            src_artifacts = _make_valid_artifacts(root / "src", versions_data)
            archive = root / "out/apple-iroh.tar.gz"
            digest = ci_artifact.pack_artifacts(src_artifacts, archive, versions)
            self.assertTrue(archive.is_file())
            self.assertTrue(Path(f"{archive}.sha256").is_file())

            dst_artifacts = root / "dst/Artifacts"
            ci_artifact.unpack_artifacts(archive, dst_artifacts, expected_sha256=digest, versions_path=versions)
            self.assertTrue((dst_artifacts / "Swift/MeerkatIroh/iroh_ffi.swift").is_file())

    def test_rejects_mismatched_versions_inputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            versions_v1 = root / "v1.json"
            versions_v2 = root / "v2.json"
            versions_v1.write_text(json.dumps({"ffi_commit": "v1"}), encoding="utf-8")
            versions_v2.write_text(json.dumps({"ffi_commit": "v2"}), encoding="utf-8")

            src_artifacts = _make_valid_artifacts(root / "src", {"ffi_commit": "v1"})
            archive = root / "apple-iroh.tar.gz"
            ci_artifact.pack_artifacts(src_artifacts, archive, versions_v1)

            with self.assertRaises(ValueError):
                ci_artifact.unpack_artifacts(archive, root / "dst/Artifacts", versions_path=versions_v2)

    def test_rejects_path_traversal_archive(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            versions = root / "versions.json"
            versions.write_text(json.dumps({"ffi_commit": "v1"}), encoding="utf-8")
            evil_file = root / "evil.txt"
            evil_file.write_text("bad", encoding="utf-8")
            archive = root / "evil.tar.gz"
            with tarfile.open(archive, "w:gz") as tar:
                tar.add(evil_file, arcname="../escape.txt")

            with self.assertRaises(ValueError):
                ci_artifact.unpack_artifacts(archive, root / "dst/Artifacts", versions_path=versions)


if __name__ == "__main__":
    unittest.main()
