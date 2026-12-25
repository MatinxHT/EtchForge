"""Stage a native, relocatable qemu-img and its library closure for Tauri."""
import json
import os
import platform
import re
import shutil
import subprocess
import sys
from pathlib import Path

APP = Path(__file__).resolve().parents[1] / "src-tauri"
ROOT = APP / "qemu"
LIB = ROOT / "lib"
BIN = APP / "binaries"
WIN = sys.platform == "win32"
MAC = sys.platform == "darwin"


def run(*args):
    return subprocess.check_output(list(map(str, args)), text=True).strip()


def copy(src, dst):
    shutil.copyfile(src, dst)
    dst.chmod(0o755)


def licenses(root, name):
    for file in root.glob("*"):
        if file.is_file() and re.match(r"(COPYING|LICENSE|LICENCE|NOTICE|COPYRIGHT|[LA]?GPL|MIT|BSD|Apache|sbom\.)", file.name, re.I):
            dst = ROOT / "licenses" / name
            dst.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(file, dst / file.name)


def mac_stage(src, dst):
    copy(src, dst)
    prefix = src.resolve().parent.parent
    licenses(prefix, prefix.parent.name)
    edits = []
    for line in run("otool", "-L", src).splitlines()[1:]:
        name = line.strip().split(" (compatibility")[0]
        if name.startswith(("/System/", "/usr/lib/")):
            continue
        dep = Path(name)
        if dep.name == dst.name:
            continue
        if not dep.is_absolute() or not dep.exists():
            raise RuntimeError(f"Expected a Homebrew dylib, got {name}")
        target = LIB / dep.name
        if not target.exists():
            mac_stage(dep, target)
        base = "@loader_path" if dst.parent == LIB else "@executable_path/../Resources/qemu/lib"
        edits += ["-change", name, f"{base}/{dep.name}"]
    if dst.parent == LIB:
        edits += ["-id", f"@loader_path/{dst.name}"]
    if edits:
        subprocess.run(["install_name_tool", *edits, dst], check=True)
    subprocess.run(["codesign", "-f", "-s", "-", dst], check=True)


def linux_stage(src, dst):
    copy(src, dst)
    licenses(Path("/usr/share/doc/qemu-utils"), "qemu-utils")
    for line in run("ldd", src).splitlines():
        if "not found" in line:
            raise RuntimeError(line)
        match = re.match(r"\s*(\S+) => (/\S+)", line)
        if not match:
            continue
        name, path = match.groups()
        if re.match(r"lib(c|dl|m|pthread|rt|resolv|util|anl)\.so\.", name):
            continue
        copy(path, LIB / name)
        pkg = subprocess.run(["dpkg-query", "-S", str(Path(path).resolve())],
                             capture_output=True, text=True).stdout.split(":")[0]
        if pkg:
            licenses(Path("/usr/share/doc") / pkg, pkg)


def windows_stage(src, dst):
    # The MSYS2 UCRT package installs its shared libraries alongside qemu-img.
    copy(src, dst)
    for dll in re.findall(r"DLL Name:\s*(\S+)", run(src.parent / "objdump.exe", "-p", src)):
        path = src.parent / dll
        target = LIB / dll
        if path.is_file() and not target.exists():
            windows_stage(path, target)


def windows_enable_utf8(exe):
    # qemu-img uses narrow argv and Win32 file APIs. Set the code page on
    # the staged process itself so both tests and installed builds use UTF-8.
    mt = shutil.which("mt.exe")
    if not mt:
        sdk = Path(os.environ["ProgramFiles(x86)"]) / "Windows Kits/10/bin"
        mt = max(sdk.glob("10.*/x64/mt.exe"), default=None)
    if not mt:
        sys.exit("Install the Windows SDK or add its mt.exe to PATH.")
    manifest = Path(__file__).with_name("qemu-img.exe.manifest")
    subprocess.run([mt, "-nologo", "-manifest", manifest, f"-outputresource:{exe};#1"],
                   check=True)


def main():
    triple = re.search(r"host: (\S+)", run("rustc", "-vV"))[1]
    exe = BIN / ("etchforge-qemu-" + triple + (".exe" if WIN else ""))
    manifest_path = ROOT / "manifest.json"
    if "--if-missing" in sys.argv and exe.is_file() and manifest_path.is_file():
        cached = json.loads(manifest_path.read_text(encoding="utf-8"))
        if (cached["target"] == triple
                and (not WIN or cached.get("activeCodePage") == "UTF-8")
                and all((LIB / name).is_file() for name in cached["libraries"])):
            print(cached["version"], triple, "already staged")
            return
    source = os.getenv("QEMU_IMG_PATH") or shutil.which("qemu-img")
    if not source:
        sys.exit("Install qemu-img or set QEMU_IMG_PATH to its executable.")
    src = Path(source).resolve(strict=True)
    if ROOT.is_symlink() or BIN.is_symlink() or exe.is_symlink():
        sys.exit("Refusing symlinked staging paths")
    if ROOT.exists():
        shutil.rmtree(ROOT)
    LIB.mkdir(parents=True)
    BIN.mkdir(exist_ok=True)
    if MAC:
        mac_stage(src, exe)
    elif WIN:
        windows_stage(src, exe)
        windows_enable_utf8(exe)
        notices = src.parent.parent / "share" / "licenses"
        if notices.exists():
            shutil.copytree(notices, ROOT / "licenses")
    else:
        linux_stage(src, exe)
    env = os.environ.copy()
    if WIN:
        env["PATH"] = str(LIB) + os.pathsep + env["PATH"]
    else:
        env["DYLD_LIBRARY_PATH" if MAC else "LD_LIBRARY_PATH"] = str(LIB)
    version = subprocess.check_output([exe, "--version"], env=env, text=True).splitlines()[0]
    manifest = dict(version=version, target=triple, system=platform.system(),
                    libraries=sorted(p.name for p in LIB.iterdir()), source="https://www.qemu.org/download/")
    if WIN:
        manifest["activeCodePage"] = "UTF-8"
    if MAC:
        versions = [(12, 3)]  # WKWebView with native <dialog> support
        for binary in [exe, *LIB.iterdir()]:
            for v in re.findall(r"minos ([0-9.]+)", run("otool", "-l", binary)):
                versions.append(tuple(map(int, v.split("."))))
        manifest["minimumSystemVersion"] = ".".join(map(str, max(versions)))
    manifest_path.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    print(version, triple, len(manifest["libraries"]), "libraries")


if __name__ == "__main__":
    main()
