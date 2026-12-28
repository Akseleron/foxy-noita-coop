#!/usr/bin/env python3
"""Build a local developer kit from the public source tree. No publisher key or game install."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "artifacts"
MOD = "Noita/mods/quant.ew/"
TABLE = ROOT / "src/update/dependencies.sha256"
DLL = "i686-pc-windows-gnu"
WIN = "x86_64-pc-windows-gnu"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def compiler(prefix, suffix):
    for name in (prefix + "-" + suffix, prefix + "-" + suffix + "-posix"):
        result = shutil.which(name)
        if result:
            return result
    raise FileNotFoundError(f"Missing {prefix}-{suffix}")


def build(src, package, target, args):
    kind = {DLL:"NATIVE", WIN:"WINDOWS", None:"LINUX"}[target]
    env = dict(os.environ)
    env.setdefault("CMAKE_POLICY_VERSION_MINIMUM", "3.5")
    env.setdefault("SOURCE_DATE_EPOCH", "1792454400")
    env["RUSTC"] = env.get("FOXY_" + kind + "_RUSTC", env.get("RUSTC", "rustc"))
    if package == "noita_proxy":
        env.update(CARGO_PROFILE_RELEASE_LTO="false", CARGO_PROFILE_RELEASE_OPT_LEVEL="2")
    cargo_home = Path(env.get("CARGO_HOME",Path.home()/".cargo")).resolve()
    flags = [f"--remap-path-prefix={ROOT}=/foxy", f"--remap-path-prefix={src}=/foxy",
             f"--remap-path-prefix={cargo_home}=/foxy/artifacts/cargo"]
    for var in ("TARGET_CFLAGS", "TARGET_CXXFLAGS"):
        env.setdefault(var, f"-ffile-prefix-map={cargo_home}=/foxy/artifacts/cargo -ffile-prefix-map={ROOT}=/foxy")
    cache = OUT / "cargo-target" / package
    cmd = ["cargo", "build", "--release", "--locked", "--manifest-path", src/"src"/package/"Cargo.toml",
           "--target-dir", cache]
    if args.offline:
        cmd.append("--offline")
    if target:
        cmd.extend(["--target", target])
        cache /= target
        flags.extend(["-C", "link-arg=-Wl,--no-insert-timestamp"])
        triplet = "i686-w64-mingw32" if target == DLL else "x86_64-w64-mingw32"
        suffix = target.replace("-", "_")
        for variable, tool in (("CC","gcc"),("AR","ar"),("RANLIB","ranlib")):
            name = variable+"_"+suffix
            if name not in env:
                env[name] = compiler(triplet, tool)
        env.setdefault("CARGO_TARGET_" + suffix.upper() + "_LINKER", env["CC_"+suffix])
        if target == WIN:
            if "CXX_"+suffix not in env:
                env["CXX_"+suffix] = compiler(triplet, "g++")
            if "WINDRES" not in env:
                env["WINDRES"] = compiler(triplet, "windres")
            env["LIBOPUS_STATIC"] = "1"
        if target == DLL and env.get("FOXY_NATIVE_SYSROOT"):
            flags.append("--sysroot=" + env["FOXY_NATIVE_SYSROOT"])
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    subprocess.run(cmd, check=True, cwd=src, env=env)
    return cache/"release"


def copy(source, target, executable=False):
    require(source.is_file() and not source.is_symlink() and not target.exists(), f"Unexpected path {source.name}")
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)
    target.chmod(0o755 if executable else 0o644)


def clean_source(destination):
    for folder in ("src", "tests"):
        # Never use developer build products or previously imported runtimes as public source.
        shutil.copytree(ROOT/folder, destination/folder, symlinks=True,
                        ignore=shutil.ignore_patterns("target",".git","__pycache__","*.pdb","*.dll","*.so"))
    mod = ROOT / MOD
    pins = {line.split("  ",1)[1] for line in TABLE.read_text(encoding="ascii").splitlines()}
    # A generated integrity file is always rebuilt after compiling the 32-bit bridge.
    for source in mod.rglob("*"):
        rel = source.relative_to(ROOT).as_posix()
        require(not source.is_symlink(), "Mod source contains a symlink")
        if source.is_dir() or rel in pins or rel in (MOD+"ewext.dll", MOD+"FOXY-INTEGRITY.sha256"):
            continue
        if source.suffix.lower() == ".pdb":
            continue
        require(source.suffix.lower() not in (".dll",".so",".exe",".log",".key",".ron"),
                f"Unexpected file in mod source {rel}")
        copy(source, destination/rel)
    require(not any(p.is_symlink() for p in destination.rglob("*")), "Source contains symlinks")


def stage(src, kit, side, args):
    proxy = build(src, "noita_proxy", WIN if side=="Windows" else None, args)
    launcher = build(src, "launcher", WIN if side=="Windows" else None, args)
    kit.mkdir()
    shutil.copytree(src/MOD, kit/MOD)
    copy(TABLE, kit/"DEPENDENCIES.sha256")
    for name in ["LICENSE-MIT", "LICENSE-APACHE", "NOTICE.txt"]:
        copy(ROOT/name, kit/name)
    if side == "Linux":
        copy(launcher/"foxy-start", kit/"Linux-x86_64/foxy-start", True)
        copy(proxy/"noita_proxy", kit/"Linux-x86_64/noita_proxy.x86_64", True)
        for f in ["START-LINUX.sh", "START-LINUX.desktop"]:
            copy(ROOT/"tools"/f,kit/f,True)
        copy(ROOT/"tools/launch-noita.sh",kit/"Linux-x86_64/launch-noita.sh",True)
    else:
        copy(launcher/"foxy-start.exe",kit/"START-WINDOWS.exe",True)
        copy(proxy/"noita_proxy.exe",kit/"Windows-x64/noita_proxy.exe",True)
    for locale in ("RU","EN"):
        copy(ROOT/"docs"/f"INSTALL_{locale}.md",kit/f"README-{locale}.md")
    sums = "".join(f"{digest(p)}  {p.relative_to(kit).as_posix()}\n"
                   for p in sorted(kit.rglob("*"),key=lambda p:p.as_posix()) if p.is_file())
    (kit/"SHA256SUMS").write_bytes(sums.encode("ascii"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("side", choices=["Linux","Windows","both","native"])
    parser.add_argument("--offline", action="store_true", help="use cached crates only")
    args = parser.parse_args()
    require(sys.platform.startswith("linux") and os.uname().machine == "x86_64", "Use an x86-64 Linux build host")
    OUT.mkdir(exist_ok=True)
    require(OUT.resolve() == OUT and shutil.disk_usage(OUT).free >= 3 * 1024**3, "Check build folder and free space")
    sides = ["Windows", "Linux"] if args.side == "both" else ([args.side] if args.side != "native" else [])
    names = [name+"-Foxy-Noita-Coop-dev" for name in sides] or ["native-dev"]
    for name in names:
        require(not (OUT/name).exists() and not (OUT/name).is_symlink(), f"Move the previous {name} aside first")
    with tempfile.TemporaryDirectory(dir=OUT, prefix="source-") as work:
        area = Path(work)
        src = area/"source"
        clean_source(src)
        native = build(src, "ewext", DLL, args)/"ewext.dll"
        copy(native, src/MOD/"ewext.dll")
        subprocess.run([sys.executable,"-B",ROOT/"reference/generate_integrity_manifest.py",src/MOD],check=True)
        for side, name in zip(sides, names):
            stage(src,area/name,side,args)
        if not sides:
            for name in ("ewext.dll","FOXY-INTEGRITY.sha256"):
                copy(src/MOD/name,area/"native-dev"/name)
        for name in names:
            require(not (OUT/name).exists() and not (OUT/name).is_symlink(), "Output appeared during build")
            (area/name).rename(OUT/name)
            print("Local developer output", OUT/name)


if __name__ == "__main__":
    main()
