"""Offline release verification using an ephemeral Ed25519 test identity."""
import hashlib
import io
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

if __package__:
    from . import verify_update as verifier
else:
    import verify_update as verifier

MOD = "Noita/mods/quant.ew/"
CATALOG = "foxy-release-v2.txt"
INDEX = "index-Windows-x64.txt"
WINDOWS = "Windows-Foxy-Noita-Coop-5.4.0-test.zip"
LINUX = "Linux-Foxy-Noita-Coop-5.4.0-test.zip"
PROXY = "part-Windows-x64-proxy"
PINS = (b"a"*64+b"  "+MOD.encode()+b"files/local.xml\n")


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def record(raw):
    return f"{len(raw)} {sha(raw)}"


def archive(files, prefix="", link=None):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as z:
        for name, content in sorted(files.items()):
            item = zipfile.ZipInfo(prefix+name)
            item.create_system = 3
            mode = stat.S_IFLNK if name == link else stat.S_IFREG
            item.external_attr = (mode | 0o644) << 16
            z.writestr(item, content, compress_type=zipfile.ZIP_DEFLATED)
    return data.getvalue()


def sums(files):
    return "".join(f"{sha(data)}  {name}\n" for name,data in sorted(files.items())).encode("ascii")


class VerifyUpdate(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        home = Path(temp.name)
        self.root = home/"downloads"
        self.root.mkdir()
        self.trusted = home/"src/update"
        self.trusted.mkdir(parents=True)
        self.script = home/"tools/verify_update.py"
        self.script.parent.mkdir()
        shutil.copyfile(verifier.__file__, self.script)
        self.key = Ed25519PrivateKey.generate()
        public = self.key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
        (self.trusted/"publisher.pub").write_bytes(public)
        (self.trusted/"dependencies.sha256").write_bytes(PINS)
        override = patch.object(verifier, "TRUSTED", self.trusted)
        override.start()
        self.addCleanup(override.stop)

    def publish(self, *, channel="test", extra=None, link=None, bad_part=False, index_edit=None,
                catalog_edit=None, version="5.4.0", versions=None, stamp_edit=None, signed_edit=None, stale=False):
        for path in self.root.iterdir():
            path.unlink()
        suffix = "-test" if channel == "test" else ""
        catalog = f"FOXY-GITHUB-2 {version} {channel}\n"
        assets = {}
        for arch in ("Windows-x64", "Linux-x86_64"):
            side = arch.split("-")[0]
            filename = f"{side}-Foxy-Noita-Coop-{version}{suffix}.zip"
            launcher = "START-WINDOWS.exe" if side == "Windows" else "Linux-x86_64/foxy-start"
            proxy = arch+("/noita_proxy.exe" if side == "Windows" else "/noita_proxy.x86_64")
            groups = {
                "launcher": {launcher: b"launcher"}, "proxy": {proxy: b"proxy"},
                "native": {MOD+"ewext.dll": b"native"},
                "version": {MOD+n: b"version" for n in ("FOXY-INTEGRITY.sha256", "init.lua", "mod.xml",
                            "files/system/foxy_version/foxy_version.lua", "files/system/foxy_version/integrity_bridge.lua")},
                "docs": {"README-EN.md": b""}, "bootstrap": {"DEPENDENCIES.sha256": PINS},
                "scripts": {MOD+"settings.lua": b"settings"}, "mod": {MOD+"data/x.png": b"image"},
                "notices": {"NOTICE.txt": b"notice", "Licenses/THIRD-PARTY.txt": b"licenses"},
            }
            if side == "Linux":
                groups["bootstrap"]["START-LINUX.sh"] = b"start"
            files = {path:data for group in groups.values() for path,data in group.items()}
            files.update(extra or {})
            game, launcher = versions or (version, version)
            line = f"FOXY-BUILD-1 {arch} {version} {channel} {game} {launcher} {sha(sums(files))}\n"
            if stamp_edit and side == "Windows":
                line = stamp_edit(line)
            raw = line.encode("ascii")
            stamp = raw+self.key.sign(raw).hex().encode("ascii")+b"\n"
            if signed_edit and side == "Windows":
                stamp = signed_edit(stamp)
            if stamp is not None:
                files["FOXY-BUILD.txt"] = stamp
                groups["stamp"] = {"FOXY-BUILD.txt": stamp}
            if stale and side == "Windows":
                files["README-EN.md"] = groups["docs"]["README-EN.md"] = b"changed after stamping"
            inventory = sums(files)
            files["SHA256SUMS"] = inventory
            full = archive(files, filename[:-4]+"/", link)
            assets[filename] = full
            index = f"FNC-COMPONENTS-1 {arch} {version} {channel}\n"
            for part, entries in sorted(groups.items()):
                name = f"part-{arch}-{part}"
                data = archive({proxy:b"other"} if bad_part and part=="proxy" else entries)
                assets[name+".zip"] = data
                index += f"pack {part} {record(data)}\n"
                for path, content in sorted(entries.items()):
                    index += f"file {part} {record(content)} {path}\n"
                if part == "proxy":
                    delta = b"opaque patch"
                    assets[name+".delta"] = delta
                    index += f"delta proxy {record(b'prior')} {record(delta)}\n"
            if index_edit and side == "Windows":
                index = index_edit(index)
            assets[f"index-{arch}.txt"] = index.encode("ascii")
            catalog += f"{arch} {record(full)} {sha(inventory)} {record(index.encode('ascii'))}\n"
        raw = (catalog_edit(catalog) if catalog_edit else catalog).encode("ascii")
        assets[CATALOG] = raw+self.key.sign(raw).hex().encode("ascii")+b"\n"
        assets["SHA256SUMS"] = sums(assets)
        for name, content in assets.items():
            (self.root/name).write_bytes(content)

    def cli(self, *args):
        return subprocess.run([sys.executable, "-B", self.script, self.root, *args],
                              capture_output=True, text=True, timeout=15)

    def test_standalone_cli_exact_tag_and_partial_download(self):
        self.publish()
        before = {p.name:p.read_bytes() for p in self.root.iterdir()}
        run = self.cli("--tag", "v5.4.0-test", "--all")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn(PROXY+".delta", run.stdout)
        self.assertEqual(before, {p.name:p.read_bytes() for p in self.root.iterdir()})
        for path in self.root.iterdir():
            if path.name not in (CATALOG, WINDOWS, LINUX):
                path.unlink()
        self.assertEqual(len(verifier.verify(self.root)[1]), 3)
        (self.root/LINUX).unlink()
        run = self.cli()
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn(WINDOWS, run.stdout)
        self.assertNotIn(LINUX, run.stdout)
        self.assertNotEqual(self.cli("--all").returncode, 0)
        self.assertNotEqual(self.cli("--tag", "v5.4.0").returncode, 0)
        (self.root/WINDOWS).unlink()
        with self.assertRaises(ValueError):
            verifier.verify(self.root)
        (self.root/LINUX).write_bytes(before[LINUX])
        self.assertIn(LINUX, verifier.verify(self.root)[1])

    def test_stable_channel_and_untrusted_downloaded_key(self):
        self.publish(channel="stable")
        self.assertEqual(verifier.verify(self.root, all_files=True)[0], "v5.4.0")
        with self.assertRaises(ValueError):
            verifier.verify(self.root, tag="v5.4.0-test")
        (self.trusted/"publisher.pub").rename(self.root/"publisher.pub")
        with self.assertRaises(OSError):
            verifier.verify(self.root)

    def test_only_launcher_or_only_game_can_change(self):
        for release, game, launcher in (("5.4.1", "5.4.0", "5.4.1"), ("5.4.2", "5.4.2", "5.4.1"),
                                        ("5.4.10", "5.4.8", "5.4.9")):
            self.publish(version=release, versions=(game, launcher))
            expected = f"v{release}-test"
            tag, checked = verifier.verify(self.root, tag=expected, all_files=True)
            self.assertEqual(tag, expected)
            self.assertIn("part-Windows-x64-stamp.zip", checked)
            self.assertIn("part-Linux-x86_64-stamp.zip", checked)

    def test_build_stamp_required_and_independently_signed(self):
        # All outer hashes, the component index and the catalogue are freshly signed.
        for change in (lambda s: None, lambda s: s+b"\n", lambda s: s[:-1],
                       lambda s: s[:-129]+b"0"*128+b"\n", lambda s: s[:-129]+b"A"+s[-128:]):
            self.publish(signed_edit=change)
            with self.assertRaises(ValueError):
                verifier.verify(self.root)
        self.publish(stale=True)
        with self.assertRaisesRegex(ValueError, "inventory mismatch"):
            verifier.verify(self.root, all_files=True)

    def test_build_stamp_versions_platform_and_channel_are_bound(self):
        for versions in (("5.4.1", "5.4.0"), ("5.4.0", "5.10.0"), ("5.04.0", "5.4.0"),
                         ("5.4.0", "5.3.65536"), ("5.4", "5.4.0"), ("5.4.0", "v5.4.0"),
                         ("5.3.9", "5.4.0"), ("5.4.0", "5.3.9")):
            self.publish(versions=versions)
            with self.subTest(versions=versions), self.assertRaises(ValueError):
                verifier.verify(self.root)
        for old, new in (("Windows-x64", "Linux-x86_64"), (" test ", " stable "),
                         ("5.4.0 test", "5.4.1 test"), ("FOXY-BUILD-1", "FOXY-BUILD-2")):
            self.publish(stamp_edit=lambda line:line.replace(old, new))
            with self.subTest(new=new), self.assertRaisesRegex(ValueError, "signed release"):
                verifier.verify(self.root)
        for new in ("test 5.4.0 5.4.1", "test 5.4.1 5.4.0"):
            self.publish(version="5.4.1", stamp_edit=lambda line:line.replace("test 5.4.1 5.4.1", new))
            with self.assertRaisesRegex(ValueError, "differ between platforms"):
                verifier.verify(self.root, all_files=True)

    def test_tampering_and_regenerated_unsigned_checksums_fail(self):
        self.publish()
        for name in (WINDOWS, LINUX, INDEX, PROXY+".zip", PROXY+".delta", CATALOG):
            path = self.root/name
            original = path.read_bytes()
            path.write_bytes(bytes([original[0]^1])+original[1:])
            files = {p.name:p.read_bytes() for p in self.root.iterdir() if p.name != "SHA256SUMS"}
            (self.root/"SHA256SUMS").write_bytes(sums(files))
            with self.subTest(name=name), self.assertRaises(ValueError):
                verifier.verify(self.root, all_files=name not in (WINDOWS, LINUX, CATALOG))
            path.write_bytes(original)

    def test_reject_unexpected_files_and_bad_outer_sums_in_strict_mode(self):
        self.publish()
        extra = self.root/"extra.zip"
        extra.write_bytes(b"unexpected")
        with self.assertRaises(ValueError):
            verifier.verify(self.root, all_files=True)
        extra.unlink()
        (self.root/"SHA256SUMS").write_text("wrong")
        with self.assertRaises(ValueError):
            verifier.verify(self.root, all_files=True)
        self.assertEqual(verifier.verify(self.root)[0], "v5.4.0-test")

    def test_links_do_not_redirect_the_verifier(self):
        self.publish()
        for name in (CATALOG, WINDOWS, INDEX, PROXY+".delta"):
            path = self.root/name
            storage = self.root.parent/name
            path.rename(storage)
            try:
                path.symlink_to(storage)
            except OSError:
                self.skipTest("Local system does not permit test symlinks")
            with self.subTest(name=name), self.assertRaises(ValueError):
                verifier.verify(self.root, all_files=True)
            path.unlink()
            storage.rename(path)

    def test_signed_noncanonical_catalogue_and_invalid_other_platform(self):
        for old,new in (("5.4.0", "05.4.0"), ("5.4.0", "5.4.65536"), (" test", " preview"),
                        ("Linux-x86_64", "Windows-x64"), ("Windows-x64 ", "Windows-x64 0"),
                        ("Linux-x86_64 ", "Linux-x86_64 134217729 "), ("\n", "\r\n")):
            self.publish(catalog_edit=lambda s:s.replace(old,new))
            with self.subTest(new=new), self.assertRaises(ValueError):
                verifier.verify(self.root)
        self.publish()
        path = self.root/CATALOG
        path.write_bytes(path.read_bytes()+b"\n")
        with self.assertRaises(ValueError):
            verifier.verify(self.root)

    def test_even_signed_archives_must_meet_runtime_rules(self):
        for name in ("../escape", MOD+"x/../y.lua", "NUL.md", MOD+"tmp/x.lua", "Windows-x64/steam_api64.dll",
                     MOD+"files/local.xml", MOD+"files/LOCAL.xml", MOD+"INIT.lua",
                     MOD+"untrusted.dll", "DEPENDENCIES.sha256"):
            self.publish(extra={name:b"extra"})
            with self.subTest(name=name), self.assertRaises(ValueError):
                verifier.verify(self.root)
        self.publish(link=MOD+"mod.xml")
        with self.assertRaises(ValueError):
            verifier.verify(self.root)
        self.publish(bad_part=True)
        with self.assertRaises(ValueError):
            verifier.verify(self.root, all_files=True)

    def test_signed_index_requires_correct_files_and_delta_target(self):
        for old,new in ((" 5.4.0 test", " 5.4.1 test"), (" 5.4.0 test", " 5.4.0 stable"),
                        ("Windows-x64 ", "Linux-x86_64 "), ("file version ", "file scripts "),
                        ("file stamp ", "file bootstrap "),
                        ("file proxy 5 ", "file proxy 4 "), ("delta proxy ", "delta scripts "),
                        ("delta proxy 5 ", "delta proxy 0 "), (" 12 ", " 134217729 ")):
            self.publish(index_edit=lambda s:s.replace(old,new,1))
            with self.subTest(new=new), self.assertRaises(ValueError):
                verifier.verify(self.root, all_files=True)
        self.publish(index_edit=lambda s:s+s.splitlines()[-1]+"\n")
        with self.assertRaises(ValueError):
            verifier.verify(self.root, all_files=True)


if __name__ == "__main__":
    unittest.main()
