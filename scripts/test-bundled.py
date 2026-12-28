"""Exercise the real bundled qemu-img, never the one found on PATH."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
source = parser.add_mutually_exclusive_group()
source.add_argument("--app", action="store_true", help="Test the macOS release app")
source.add_argument("--archive", type=Path, help="Extract and test the portable release archive")
args = parser.parse_args()
suffix = ".exe" if sys.platform == "win32" else ""


def test_core(exe, resources, mac_app=False):
    manifest = json.loads((resources / "manifest.json").read_text(encoding="utf-8"))
    for name in manifest["libraries"]:
        if not (resources / "lib" / name).is_file():
            sys.exit(f"Missing QEMU library: {name}")
    env = os.environ.copy()
    if mac_app:
        env.pop("QEMU_LIB_DIR", None)
        env.pop("DYLD_LIBRARY_PATH", None)
    else:
        env["QEMU_LIB_DIR"] = str(resources / "lib")
    env["QEMU_IMG_PATH"] = str(exe.resolve(strict=True))
    subprocess.run(["cargo", "test", "--locked", "-p", "etchforge-core", "--",
                    "--include-ignored", "--nocapture"], cwd=root, env=env, check=True)


def test_app(app):
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    contents = app / "Contents"
    test_core(contents / "MacOS/etchforge-qemu", contents / "Resources/qemu", mac_app=True)


if args.archive:
    with TemporaryDirectory(prefix="EtchForge test ") as tmp:
        if sys.platform == "darwin":
            subprocess.run(["ditto", "-x", "-k", args.archive, tmp], check=True)
            test_app(Path(tmp) / "EtchForge.app")
        else:
            if sys.platform == "win32":
                shutil.unpack_archive(args.archive, tmp, "zip")
            else:
                shutil.unpack_archive(args.archive, tmp, "gztar", filter="data")
            app = Path(tmp) / "EtchForge"
            main = app / ("EtchForge.exe" if suffix else "etchforge")
            if not main.is_file() or not main.stat().st_size or not os.access(main, os.X_OK):
                sys.exit(f"Missing or invalid application executable: {main}")
            test_core(app / f"etchforge-qemu{suffix}", app / "qemu")
elif args.app:
    test_app(root / "target/release/bundle/macos/EtchForge.app")
else:
    resources = root / "src-tauri/qemu"
    target = json.loads((resources / "manifest.json").read_text())["target"]
    exe = root / "src-tauri/binaries" / f"etchforge-qemu-{target}{suffix}"
    test_core(exe, resources)
