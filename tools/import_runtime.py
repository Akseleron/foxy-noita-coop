#!/usr/bin/env python3
"""Import only matching dependencies from a local, lawfully obtained EW copy.

No download, installation or execution. Run in a private development checkout.
This command never replaces files. Run with --check to verify without writing.
"""
import argparse
import hashlib
import os
from pathlib import Path
import re
import stat
import sys

ROOT = Path(__file__).resolve().parents[1]
TABLE = "src/update/dependencies.sha256"
TABLE_SHA256 = "7f1c8f04982fd5f1a7c8fab8fa24124f5e0af5f509dcd7c501d8a210ca57b1fa"
MOD = "Noita/mods/quant.ew/"
LIBS = {"linux": "Linux-x86_64/libsteam_api.so", "windows": "Windows-x64/steam_api64.dll"}
MAX_FILE = 16 << 20


def digest(b):
    return hashlib.sha256(b).hexdigest()


def require(ok, category):
    if not ok:
        raise ValueError(category)


def regular(path, *, folder=False):
    st = path.lstat()
    require(not (getattr(st, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT), "reparse point")
    if folder:
        require(stat.S_ISDIR(st.st_mode), "non-directory")
    else:
        require(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and st.st_size <= MAX_FILE, "unsafe file")
    return st


def directory(path):
    path = Path(path).absolute()
    require(".." not in path.parts, "ambiguous path")
    for d in reversed([path, *path.parents]):
        regular(d, folder=True)
    return path


def read_checked(root, rel):
    """Missing paths are handled by the caller. Reject links and special files."""
    path = root / rel
    for part in reversed(path.parents):
        if part.is_relative_to(root):
            regular(part, folder=True)
    before = regular(path)
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
    with os.fdopen(os.open(path, flags), "rb") as f:
        data = f.read(MAX_FILE + 1)
        after = os.fstat(f.fileno())
    require(os.path.samestat(before, after) and len(data) == before.st_size == after.st_size
            and before.st_mtime_ns == after.st_mtime_ns, "changed file")
    return data


def pins(table):
    require(digest(table) == TABLE_SHA256, "dependency table digest")
    result, seen = {}, set()
    for line in table.decode("ascii").splitlines():
        sha, _, rel = line.partition("  ")
        require(re.fullmatch(r"[a-f0-9]{64}", sha) and re.fullmatch(r"[\w./-]+", rel, re.ASCII),
                "malformed dependency")
        require((rel.startswith(MOD) or rel in LIBS.values())
                and all(part not in ("", ".", "..") and not part.endswith(".") for part in rel.split("/"))
                and rel.lower() not in seen and not rel.lower().endswith((".pdb", "/ewext.dll")), "dependency path")
        seen.add(rel.lower())
        result[rel] = sha
    require(len(result) == 169 and set(LIBS.values()) <= set(result), "dependency count")
    return result


def candidates(rel):
    yield rel
    if rel.startswith(MOD):
        tail = rel[len(MOD):]
        for base in ("mods/quant.ew/", "quant.ew/", ""):
            yield base + tail
    else:
        yield "redist/" + Path(rel).name
        yield Path(rel).name


def locate(roots, rel, expected):
    for source in roots:
        for alt in candidates(rel):
            try:
                data = read_checked(source, alt)
            except FileNotFoundError:
                continue
            if digest(data) == expected:
                return data
    raise ValueError("missing or mismatched local dependency")


def transfer(root, roots, expected, check=False):
    """Preflight every input before creating anything. Existing files are immutable."""
    root = directory(root)
    roots = [directory(d) for d in roots]
    pending = {}
    for rel, sha in expected.items():
        try:
            current = read_checked(root, rel)
        except FileNotFoundError:
            require(not check, "dependency absent")
            pending[rel] = locate(roots, rel, sha)
        else:
            require(digest(current) == sha, "existing dependency mismatch")
    created, folders = [], []
    try:
        for rel, data in pending.items():
            dest = root / rel
            for d in reversed(dest.parents):
                if d == root or not d.is_relative_to(root):
                    continue
                try:
                    d.mkdir(mode=0o700)
                    folders.append(d)
                except FileExistsError:
                    pass
                regular(d, folder=True)
            with dest.open("xb") as f:
                created.append((dest, os.fstat(f.fileno())))
                f.write(data)
            require(digest(read_checked(root, rel)) == expected[rel], "post-copy verification")
    except BaseException:
        for dest, old in reversed(created):
            try:
                if os.path.samestat(dest.lstat(), old):
                    dest.unlink()
            except OSError:
                pass
        for d in reversed(folders):
            try:
                d.rmdir()
            except OSError:
                pass
        raise
    return len(pending)


def run(root, sources, platform="mod", check=False):
    root = directory(root)
    require(bool(sources) != check, "specify --source or --check")
    table = pins(read_checked(root, TABLE))
    selected = {v for k, v in LIBS.items() if platform in ("both", k)}
    expected = {p: sha for p, sha in table.items() if p.startswith(MOD) or p in selected}
    return transfer(root, sources, expected, check), len(expected)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, action="append", default=[], help="unpacked local EW or runtime directory")
    parser.add_argument("--platform", choices=("mod", "linux", "windows", "both"), default="mod")
    parser.add_argument("--check", action="store_true", help="verify the selected dependencies without importing")
    args = parser.parse_args(argv)
    try:
        copied, total = run(ROOT, args.source, args.platform, args.check)
    except (OSError, ValueError):
        print("Runtime check failed. Verify the pinned version, paths and existing files.", file=sys.stderr)
        return 1
    print(f"Verified {total} dependencies, copied {copied}.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
