"""Sign a build-specific list of application downloads in the release job."""

import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile


ANDROID = "iptv-app-android-arm64.apk"
WINDOWS = "iptv-app-windows-player-x86_64.zip"
LINUX = "iptv-app-linux-x86_64"
PUBLIC = Path(__file__).with_name("update.pub")


def manifest(root, tag, build):
    if not re.fullmatch(r"v[A-Za-z0-9._-]{1,95}", tag) or build <= 0:
        raise ValueError("Invalid update tag or build number")
    files = {}
    for name, member in [(LINUX, None), (WINDOWS, "iptv-app-windows-x86_64.exe"),
                         (ANDROID, "lib/arm64-v8a/libiptv_app_lib.so")]:
        path = root / name
        data = path.read_bytes()
        if member:
            with zipfile.ZipFile(path) as package:
                binary = package.read(member)
        else:
            binary = data
        if f"iptv.build.{build};".encode() not in binary:
            raise ValueError(f"{name} missing the installed build number")
        files[name] = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    return json.dumps(dict(build=build, tag=tag, files=files), separators=(",", ":"))


def sign(payload, key, public=PUBLIC):
    with tempfile.TemporaryDirectory() as tmp:
        message = Path(tmp) / "message"
        message.write_bytes(payload.encode())
        sig = Path(tmp) / "sig"
        cmd = ["openssl", "pkeyutl", "-rawin", "-in", str(message)]
        subprocess.run([*cmd, "-sign", "-inkey", "/dev/stdin", "-out", str(sig)], input=key, check=True)
        subprocess.run([*cmd, "-verify", "-pubin", "-inkey", str(public), "-sigfile", str(sig)], check=True)
        return {"payload": payload, "signature": base64.b64encode(sig.read_bytes()).decode()}


if __name__ == "__main__":
    key = base64.b64decode(os.environ.pop("IPTV_UPDATE_KEY"), validate=True)
    payload = manifest(Path.cwd(), os.environ["RELEASE_TAG"], int(os.environ["GITHUB_RUN_NUMBER"]))
    Path("update.json").write_text(json.dumps(sign(payload, key)) + "\n", encoding="utf-8")
