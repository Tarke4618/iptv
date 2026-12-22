import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".github/scripts"))
import sign_update as u


class SignedUpdate(unittest.TestCase):
    def test_archive_members_match_installed_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / u.LINUX).write_bytes(b"iptv.build.12;")
            for name, member in [(u.ANDROID, "lib/arm64-v8a/libiptv_app_lib.so"),
                                 (u.WINDOWS, "iptv-app-windows-x86_64.exe")]:
                with zipfile.ZipFile(root / name, "w") as archive:
                    archive.writestr(member, b"iptv.build.12;")
            payload = u.manifest(root, "v1", 12)
            self.assertEqual(set(json.loads(payload)["files"]), {u.LINUX, u.WINDOWS, u.ANDROID})
            for tag, build in [("v1", 1), ("v../a", 12), ("v1", 0)]:
                with self.assertRaises(ValueError):
                    u.manifest(root, tag, build)
            key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "ED25519"])
            public = root / "key.pub"
            subprocess.run(["openssl", "pkey", "-pubout", "-out", str(public)], input=key, check=True)
            self.assertEqual(u.sign(payload, key, public)["payload"], payload)


if __name__ == "__main__":
    unittest.main()
