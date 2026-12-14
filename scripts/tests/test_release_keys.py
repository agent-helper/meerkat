import base64
import re
import unittest
from pathlib import Path


class ReleaseKeyTests(unittest.TestCase):
    def test_installers_pin_a_trusted_ed25519_key(self):
        root = Path(__file__).resolve().parents[2]
        source = (root / "crates/meerkat-release/src/signature.rs").read_text()
        keys = source.split("pub const TRUSTED_KEYS:", 1)[1].split(" = &", 1)[1].split(";", 1)[0]
        raw = bytes.fromhex("".join(re.findall(r"0x([0-9a-f]{2})", keys)))
        trusted = [raw[i:i + 32] for i in range(0, len(raw), 32)]
        pins = set()
        for script, variable in [("install.sh", "release_key="), ("install.ps1", "$releaseKey = ")]:
            text = (root / "host" / script).read_text()
            encoded = text.split(variable + "'", 1)[1].split("'", 1)[0]
            der = base64.b64decode(encoded, validate=True)
            self.assertEqual(der[:-32], bytes.fromhex("302a300506032b6570032100"))
            self.assertIn(der[-32:], trusted)
            pins.add(der)
        self.assertEqual(len(pins), 1)
