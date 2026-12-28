#!/usr/bin/env python3
"""Builds ready-to-install downloads: oophaga plus its own C compiler.

    python3 packaging/release.py                 all systems
    python3 packaging/release.py linux-x86_64    just one

Needs: cargo with the Rust targets, and `pip install cargo-zigbuild ziglang`.
The results are written to dist/.
"""
import os, shutil, subprocess, sys, tarfile, zipfile, pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
DIST = ROOT / "dist"
ZIG_VERSION = "0.17.1"
# name: (Rust target, pip platform of the matching Zig download)
SYSTEMS = {
    "linux-x86_64": ("x86_64-unknown-linux-gnu", "manylinux_2_12_x86_64"),
    "windows-x86_64": ("x86_64-pc-windows-gnu", "win_amd64"),
    "macos-arm64": ("aarch64-apple-darwin", "macosx_13_0_arm64"),
    "macos-x86_64": ("x86_64-apple-darwin", "macosx_13_0_x86_64"),
}


def run(*args, **kw):
    subprocess.run([str(a) for a in args], check=True, **kw)


def fetch_zig(platform, folder):
    """Downloads the Zig build for another system and unpacks it to `folder`."""
    cache = DIST / "cache" / platform
    if not list(cache.glob("*.whl")):
        run(sys.executable, "-m", "pip", "download", "--no-deps", "--only-binary=:all:",
            f"--platform={platform}", f"ziglang=={ZIG_VERSION}", "-d", cache)
    with zipfile.ZipFile(next(cache.glob("*.whl"))) as wheel:
        for info in wheel.infolist():
            name = info.filename
            if not name.startswith("ziglang/") or name.endswith("/") or name.startswith("ziglang/doc/"):
                continue
            out = folder / name[len("ziglang/"):]
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(wheel.read(info))
            if info.external_attr >> 16 & 0o111:
                out.chmod(0o755)


def build(name):
    target, platform = SYSTEMS[name]
    # An old glibc floor lets the Linux build run on older distributions.
    wanted = target + ".2.17" if "linux" in target else target
    run("cargo", "zigbuild", "--release", "--target", wanted, cwd=ROOT)
    exe = "oophaga.exe" if "windows" in name else "oophaga"

    stage = DIST / f"oophaga-{name}"
    shutil.rmtree(stage, ignore_errors=True)
    stage.mkdir(parents=True)
    shutil.copy(ROOT / "target" / target / "release" / exe, stage / exe)
    (stage / exe).chmod(0o755)
    fetch_zig(platform, stage / "zig")
    for script in (["install.ps1", "install.cmd"] if "windows" in name else ["install.sh"]):
        shutil.copy(ROOT / "packaging" / script, stage / script)
        (stage / script).chmod(0o755)
    shutil.copytree(ROOT / "examples", stage / "examples")
    shutil.copytree(ROOT / "docs", stage / "docs")
    shutil.copytree(ROOT / "editor", stage / "editor")
    shutil.copy(ROOT / "packaging" / "THIRD-PARTY.md", stage / "THIRD-PARTY.md")

    if "windows" in name:
        out = shutil.make_archive(str(stage), "zip", DIST, stage.name)
    else:
        out = f"{stage}.tar.xz"
        with tarfile.open(out, "w:xz", preset=6) as tar:
            tar.add(stage, arcname=stage.name)
    print(f"built {out}  ({os.path.getsize(out) // 1_000_000} MB)")


if __name__ == "__main__":
    DIST.mkdir(exist_ok=True)
    for system in sys.argv[1:] or SYSTEMS:
        build(system)
