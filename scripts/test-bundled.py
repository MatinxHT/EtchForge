"""Exercise the real bundled qemu-img, never the one found on PATH."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument("--app", action="store_true", help="Test the macOS release app")
args = parser.parse_args()
env = os.environ.copy()
if args.app:
    contents = root / "target/release/bundle/macos/EtchForge.app/Contents"
    exe = contents / "MacOS/etchforge-qemu"
    env.pop("QEMU_LIB_DIR", None)
    env.pop("DYLD_LIBRARY_PATH", None)
else:
    resources = root / "src-tauri/qemu"
    target = json.loads((resources / "manifest.json").read_text())["target"]
    suffix = ".exe" if sys.platform == "win32" else ""
    exe = root / "src-tauri/binaries" / f"etchforge-qemu-{target}{suffix}"
    env["QEMU_LIB_DIR"] = str(resources / "lib")
env["QEMU_IMG_PATH"] = str(exe.resolve(strict=True))
subprocess.run(["cargo", "test", "--locked", "-p", "etchforge-core", "--",
                "--include-ignored", "--nocapture"], cwd=root, env=env, check=True)
