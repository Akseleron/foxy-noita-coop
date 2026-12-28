#!/usr/bin/env python3
"""Generate the portable EW payload manifest only for a complete mod directory."""
from hashlib import sha256
from pathlib import Path, PurePosixPath
import os
import re
import sys
import tempfile

PINS = Path(__file__).resolve().parents[1] / "src/update/dependencies.sha256"
PREFIX = "Noita/mods/quant.ew/"
LIBRARIES = {"Linux-x86_64/libsteam_api.so", "Windows-x64/steam_api64.dll"}


def need(condition, why):
    if not condition:
        raise ValueError(why)


def prerequisites(root, pins):
    need(pins.is_file() and not pins.is_symlink(), "Missing runtime dependency table")
    dependencies = {}
    seen = set()
    for line in pins.read_text(encoding="ascii").splitlines():
        digest, name = line.split("  ", 1)
        need(re.fullmatch(r"[a-f0-9]{64}", digest) and name.casefold() not in seen,
             "Duplicate or invalid runtime hash")
        seen.add(name.casefold())
        if name in LIBRARIES:
            continue
        need(name.startswith(PREFIX), "Unexpected runtime source")
        inner = name[len(PREFIX):]
        parts = PurePosixPath(inner).parts
        need(parts and "/".join(parts) == inner and all(part not in ("..", "/") for part in parts)
             and not any(ch in inner for ch in "\\:\0"), "Unusable dependency path")
        dependencies[root / inner] = digest
    need(len(seen) == 169 and len(dependencies) == 167, "Incomplete runtime dependency table")
    return dependencies


def generate(root, pins=PINS):
    need(root.is_dir() and not root.is_symlink(), "Expected an unpacked mod directory")
    target = root / "FOXY-INTEGRITY.sha256"
    files = set()
    for path in root.rglob("*"):
        need(not path.is_symlink(), f"Unexpected link {path.name}")
        if path.is_dir():
            continue
        need(path.is_file(), f"Non-regular file {path.name}")
        if path != target:
            files.add(path)
    need(all(root / name in files for name in ("init.lua", "mod.xml", "ewext.dll"))
         and (root / "ewext.dll").stat().st_size > 0, "Build and copy ewext.dll first")
    # Earlier private branches use a different unpartitioned tree.
    external = {}
    if "Foxy Noita Co-op" in (root / "mod.xml").read_text(encoding="utf-8"):
        need(root / "files/system/foxy_version/foxy_version.lua" in files, "Missing version logic")
        external = prerequisites(root, pins)
        files.discard(root / "NoitaPatcher/noitapatcher.pdb")
    paths = sorted(files | set(external), key=lambda path: path.relative_to(root).parts)
    need(len(paths) >= 250, "Not a complete EW game-mod payload")
    # 4.15 denotes the verifier ABI. The digest identifies the payload.
    lines = ["FOXY-EW-INTEGRITY-v1 4.15"]
    for path in paths:
        name = path.relative_to(root).as_posix()
        need(not name.startswith("files/system/player/tmp/"), "Remove generated player cosmetics")
        need(not any(c in name for c in "\n\r\\:"), f"Invalid manifest name {name}")
        expected = external.get(path)
        if path in files:
            actual = sha256(path.read_bytes()).hexdigest()
            need(not expected or expected == actual, f"Incorrect prerequisite {name}")
        else:
            need(expected and not path.exists(), f"Missing file {name}")
            actual = expected
        lines.append(actual + "  " + name)
    data = ("\n".join(lines)+"\n").encode("utf-8")
    if target.is_file() and target.read_bytes() == data:
        return len(paths), sha256(data).hexdigest()
    with tempfile.NamedTemporaryFile(dir=root, delete=False) as out:
        temp = Path(out.name)
        try:
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
        except OSError:
            out.close()
            temp.unlink(missing_ok=True)
            raise
    try:
        temp.chmod(0o644)
        os.replace(temp, target)
    finally:
        temp.unlink(missing_ok=True)
    return len(paths), sha256(data).hexdigest()


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Pass the unpacked quant.ew directory")
    print(*generate(Path(sys.argv[1])))
