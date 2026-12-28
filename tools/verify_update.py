#!/usr/bin/env python3
"""Verify downloaded Foxy Noita Co-op release files offline. Run from trusted sources."""
import argparse
from contextlib import contextmanager
import hashlib
from pathlib import Path
import re
import stat
import sys
import zipfile
import zlib

TRUSTED = Path(__file__).resolve().parents[1] / "src/update"
CATALOG = "foxy-release-v2.txt"
STAMP = "FOXY-BUILD.txt"
FIRST = (5, 4, 0)
LIMIT = 128 << 20
INDEX_LIMIT = 512 << 10
TOTAL = 384 << 20
MAX_FILES = 4096
MOD = "Noita/mods/quant.ew/"
ARCHES = {
    "Windows-x64": ("START-WINDOWS.exe", "Windows-x64/noita_proxy.exe"),
    "Linux-x86_64": ("Linux-x86_64/foxy-start", "Linux-x86_64/noita_proxy.x86_64"),
}
BINARY = {"launcher", "proxy", "native"}
PARTS = BINARY | {"stamp", "version", "scripts", "mod", "notices", "docs", "bootstrap"}
VERSION_FILES = {MOD+n for n in ("init.lua", "mod.xml", "FOXY-INTEGRITY.sha256",
                                 "files/system/foxy_version/foxy_version.lua",
                                 "files/system/foxy_version/integrity_bridge.lua")}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def number(text, limit, minimum=1):
    require(re.fullmatch(r"0|[1-9][0-9]{0,8}", text) and minimum <= int(text) <= limit,
            "Invalid size or version number")
    return int(text)


def digest(text):
    require(re.fullmatch("[0-9a-f]{64}", text), "Invalid SHA-256")
    return text


def sha(data):
    return hashlib.sha256(data).hexdigest()


def regular(path, folder=False):
    info = path.lstat()
    kind = stat.S_ISDIR if folder else stat.S_ISREG
    require(kind(info.st_mode) and not getattr(info, "st_file_attributes", 0) & 0x400,
            f"Expected plain {'directory' if folder else 'file'}: {path.name}")
    return info.st_size


def small(path, limit):
    require(regular(path) <= limit, f"Oversized {path.name}")
    with path.open("rb") as stream:
        raw = stream.read(limit+1)
    require(len(raw) <= limit, f"Oversized {path.name}")
    return raw


def hash_file(stream, size):
    h = hashlib.sha256()
    left = size
    while left:
        data = stream.read(min(left, 65536))
        require(data, "Truncated file")
        h.update(data)
        left -= len(data)
    require(not stream.read(1), "Excess file data")
    return h.hexdigest()


@contextmanager
def authenticated(path, record):
    size, expected = record
    require(regular(path) == size, f"Size mismatch: {path.name}")
    with path.open("rb") as stream:
        require(hash_file(stream, size) == expected, f"SHA-256 mismatch: {path.name}")
        stream.seek(0)
        yield stream


def signed_rows(key, raw, count):
    from cryptography.exceptions import InvalidSignature

    require(len(raw) <= 1024 and raw.isascii() and raw.endswith(b"\n"), "Invalid signed record")
    rows = raw[:-1].decode("ascii").split("\n")
    require(len(rows) == count+1 and re.fullmatch("[0-9a-f]{128}", rows[-1]), "Invalid signature encoding")
    try:
        key.verify(bytes.fromhex(rows[-1]), raw[:-129])
    except InvalidSignature:
        raise ValueError("Publisher signature verification failed") from None
    return rows[:-1]


def version_tuple(text):
    fields = text.split(".")
    require(len(fields) == 3, "Invalid release version")
    return tuple(number(item, 65535, 0) for item in fields)


def catalogue(key, raw):
    rows = signed_rows(key, raw, 3)
    kind, version, channel = rows[0].split(" ")
    require(kind == "FOXY-GITHUB-2" and channel in ("stable", "test"), "Unknown catalogue type or channel")
    version_tuple(version)
    records = {}
    for arch, row in zip(ARCHES, rows[1:3]):
        platform, size, outer, inner, length, index = row.split(" ")
        require(platform == arch, "Unexpected or missing platform")
        records[arch] = ((number(size, LIMIT), digest(outer)), digest(inner),
                         (number(length, INDEX_LIMIT), digest(index)))
    return version, channel, records


def group(arch, name):
    """Match the updater's portable paths and closed set of component types."""
    parts = name.split("/")
    require(len(name) <= 300 and len(parts) <= 32, "Oversized path")
    for part in parts:
        require(re.fullmatch(r"[a-zA-Z0-9_-][a-zA-Z0-9_.-]{0,119}", part)
                and not part.endswith(".")
                and not re.fullmatch(r"CON|AUX|PRN|NUL|COM[0-9]|LPT[0-9]", part.split(".")[0].upper()),
                "Unsafe archive path")
    start, proxy = ARCHES[arch]
    if name == STAMP:
        return "stamp"
    if name in (start, proxy, MOD+"ewext.dll"):
        return {start: "launcher", proxy: "proxy", MOD+"ewext.dll": "native"}[name]
    if name in VERSION_FILES:
        return "version"
    if name.startswith(MOD):
        require(not {"tmp", "profile"}.intersection(name.lower().split("/"))
                and (name == MOD+"files/lib/genhex.py" or
                     name.endswith((".lua", ".xml", ".txt", ".csv", ".md", ".sha256", ".png"))),
                "Unexpected mod file")
        return "scripts" if name.endswith(".lua") else "mod"
    if name == "NOTICE.txt" or name.startswith("Licenses/") and name.endswith((".txt", "/LICENSE-MIT", "/LICENSE-APACHE")):
        return "notices"
    if name.endswith(".md") and "/" not in name:
        return "docs"
    if name == "DEPENDENCIES.sha256" or arch == "Linux-x86_64" and name in (
            "START-LINUX.sh", "START-LINUX.desktop", "Linux-x86_64/launch-noita.sh"):
        return "bootstrap"
    raise ValueError("Unexpected platform file")


def sums(records):
    return "".join(f"{h}  {name}\n" for name,h in sorted(records.items())).encode("ascii")


def build_versions(key, raw, arch, version, channel, files):
    line, = signed_rows(key, raw, 1)
    kind, platform, release, track, game, launcher, inventory_sha = line.split(" ")
    require((kind, platform, release, track) == ("FOXY-BUILD-1", arch, version, channel),
            "Build stamp does not match the signed release")
    limit = version_tuple(version)
    require(FIRST <= version_tuple(game) <= limit and FIRST <= version_tuple(launcher) <= limit,
            "Build component version outside supported release range")
    # The full manifest has already matched its canonical encoding byte-for-byte.
    unsigned = sums({name: h for name, (_,h) in files.items() if name != STAMP})
    require(sha(unsigned) == inventory_sha, "Build stamp inventory mismatch")
    return game, launcher


def inventory(path, record, arch, inner=None):
    """Read member bytes in place, after authenticating the whole ZIP. Never extract."""
    prefix = path.stem + "/" if inner else ""
    files, seen = {}, set()
    actual = None
    stamp = b""
    with authenticated(path, record) as stream, zipfile.ZipFile(stream) as archive:
        # zipfile can accept an executable prefix or data appended after the end record.
        stream.seek(-22, 2)
        end = stream.read(22)
        entries = archive.infolist()
        require(0 < len(entries) <= MAX_FILES + bool(inner) and not archive.comment and
                end.startswith(b"PK\x05\x06") and end.endswith(b"\0\0") and
                min(i.header_offset for i in entries) == 0 and sum(i.file_size for i in entries) <= TOTAL,
                "Invalid ZIP framing or inventory size")
        for item in entries:
            require(item.filename == item.orig_filename and item.filename.startswith(prefix)
                    and not item.flag_bits & 1 and item.file_size <= LIMIT
                    and item.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                    and stat.S_ISREG(item.external_attr >> 16), "Unsafe ZIP member")
            name = item.filename[len(prefix):]
            require(name.lower() not in seen, "Duplicate ZIP path")
            seen.add(name.lower())
            if inner and name == "SHA256SUMS":
                require(item.file_size <= 1 << 20, "Oversized inner manifest")
                actual = archive.read(item)
                require(sha(actual) == inner, "Inner manifest digest mismatch")
                continue
            group(arch, name)
            if inner and name == STAMP:
                require(item.file_size <= 1024, "Oversized build stamp")
                stamp = archive.read(item)
                files[name] = (len(stamp), sha(stamp))
                continue
            with archive.open(item) as source:
                files[name] = (item.file_size, hash_file(source, item.file_size))
    if inner:
        require(actual == sums({name: h for name, (_,h) in files.items()}), "ZIP differs from its inner manifest")
        required = {*ARCHES[arch], STAMP, MOD+"ewext.dll", MOD+"FOXY-INTEGRITY.sha256", MOD+"mod.xml",
                    MOD+"init.lua", "NOTICE.txt", "Licenses/THIRD-PARTY.txt", "DEPENDENCIES.sha256"}
        require(required <= files.keys(), "Incomplete platform ZIP")
        pins = small(TRUSTED/"dependencies.sha256", 1 << 20)
        require(files["DEPENDENCIES.sha256"] == (len(pins), sha(pins)), "Unexpected external runtime list")
        for line in pins.decode("ascii").splitlines():
            h, name = line.split("  ", 1)
            digest(h)
            require(name.lower() not in seen, "External runtime bundled in ZIP")
    return files, stamp


def components(root, arch, version, channel, index, files, checked):
    """Bind every component member to its already verified counterpart in the full ZIP."""
    name = f"index-{arch}.txt"
    with authenticated(root/name, index) as stream:
        raw = stream.read(INDEX_LIMIT+1)
    checked[name] = index[1]
    require(raw.isascii() and raw.endswith(b"\n"), "Invalid component index")
    lines = raw[:-1].decode("ascii").split("\n")
    require(lines[0] == f"FNC-COMPONENTS-1 {arch} {version} {channel}", "Component header mismatch")
    packs, members, deltas = {}, {}, {}
    total = 0
    for line in lines[1:]:
        fields = line.split(" ", 6)
        if len(fields) == 4 and fields[0] == "pack":
            _, part, size, h = fields
            require(part in PARTS and part not in packs, "Unknown or duplicate component")
            packs[part] = number(size, LIMIT), digest(h)
            members[part] = {}
            total += packs[part][0]
            require(total <= TOTAL, "Oversized component set")
        elif len(fields) == 5 and fields[0] == "file":
            _, part, size, h, path = fields
            require(part in packs and group(arch, path) == part and path not in members[part],
                    "Duplicate or misplaced component file")
            info = number(size, LIMIT, 0), digest(h)
            require(files.get(path) == info, "Index file differs from full ZIP")
            members[part][path] = info
        elif len(fields) == 6 and fields[0] == "delta":
            _, part, old_len, old_sha, size, h = fields
            require(part in BINARY and part in packs and part not in deltas and len(members[part]) == 1,
                    "Invalid delta target")
            number(old_len, LIMIT)
            digest(old_sha)
            deltas[part] = number(size, packs[part][0]-1), digest(h)
        else:
            raise ValueError("Unknown index record")
    require(all(members.values()) and sum(map(len, members.values())) == len(files)
            and all(len(members[p]) == 1 for p in deltas), "Incomplete component inventory")
    for part, asset in packs.items():
        name = f"part-{arch}-{part}.zip"
        contents, _ = inventory(root/name, asset, arch)
        require(contents == members[part], f"Wrong component contents: {name}")
        checked[name] = asset[1]
    for part, asset in deltas.items():
        name = f"part-{arch}-{part}.delta"
        with authenticated(root/name, asset):
            checked[name] = asset[1]


def verify(root, *, tag=None, all_files=False):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

    regular(root, folder=True)
    raw = small(root/CATALOG, 1024)
    key = Ed25519PublicKey.from_public_bytes(small(TRUSTED/"publisher.pub", 32))
    version, channel, releases = catalogue(key, raw)
    suffix = version + ("-test" if channel == "test" else "")
    require(tag is None or tag == "v"+suffix, "Release does not match the requested tag")
    present = {p.name for p in root.iterdir()}
    checked = {CATALOG: sha(raw)}
    versions = None
    for arch, (archive, inner, index) in releases.items():
        name = f"{arch.split('-')[0]}-Foxy-Noita-Coop-{suffix}.zip"
        if not all_files and name not in present:
            continue
        files, stamp = inventory(root/name, archive, arch, inner)
        pair = build_versions(key, stamp, arch, version, channel, files)
        require(versions is None or pair == versions, "Component versions differ between platforms")
        versions = pair
        checked[name] = archive[1]
        if all_files:
            components(root, arch, version, channel, index, files, checked)
    require(len(checked) > 1, f"No matching Windows or Linux ZIP for v{suffix}")
    if all_files:
        require(present == checked.keys() | {"SHA256SUMS"}, "Unexpected or missing release files")
        require(small(root/"SHA256SUMS", 16384) == sums(checked), "External SHA256SUMS differs from verified files")
    return "v"+suffix, checked


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="Folder containing foxy-release-v2.txt and at least one full ZIP")
    parser.add_argument("--tag", help="Require a specific GitHub tag, e.g. v5.4.0-test or v5.4.0")
    parser.add_argument("--all", action="store_true", help="Require both ZIPs, both indexes, all parts and SHA256SUMS")
    args = parser.parse_args(argv)
    try:
        tag, checked = verify(args.directory, tag=args.tag, all_files=args.all)
    except ImportError:
        parser.exit(2, "Python package 'cryptography' with Ed25519 support is required.\n")
    except (OSError, ValueError, zipfile.BadZipFile, zipfile.LargeZipFile, zlib.error, EOFError, NotImplementedError) as error:
        parser.exit(1, f"Verification failed: {error}\n")
    print(f"Verified publisher signature for {tag}")
    for name in sorted(checked):
        if name != CATALOG:
            print(f"{checked[name]}  {name}")
    if args.all:
        print("Verified complete release including indexes, parts, delta hashes and SHA256SUMS")


if __name__ == "__main__":
    main()
