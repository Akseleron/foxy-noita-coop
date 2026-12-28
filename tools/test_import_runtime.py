"""Synthetic local fixtures only. No installed copy or game is used."""
import contextlib
import io
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

if __package__:
    from . import import_runtime as runtime
else:
    import import_runtime as runtime


class ImportRuntimeTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.root, self.source = self.base / "checkout", self.base / "upstream"
        self.root.mkdir()
        self.source.mkdir()
        self.table = self.root / runtime.TABLE
        self.table.parent.mkdir(parents=True)
        self.names = [runtime.MOD + f"files/test{i}.lua" for i in range(167)]
        self.payload = {p: ("fixture-" + str(i)).encode()
                        for i, p in enumerate([*self.names, *runtime.LIBS.values()])}
        data = "".join(f"{runtime.digest(b)}  {p}\n" for p, b in self.payload.items()).encode()
        self.table.write_bytes(data)
        for obj, value in (("TABLE_SHA256", runtime.digest(data)), ("ROOT", self.root)):
            patch = mock.patch.object(runtime, obj, value)
            patch.start()
            self.addCleanup(patch.stop)

    def invoke(self, *args):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(buf):
            result = runtime.main(list(map(str, args)))
        self.assertNotIn(str(self.base), buf.getvalue())
        return result

    def populate(self, upstream=True):
        for p, b in self.payload.items():
            dest = self.source / (list(runtime.candidates(p))[-2] if upstream else p)
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(b)

    def test_upstream_both_platforms_and_repeat(self):
        self.populate()
        (self.source / "quant.ew/extra.lua").write_text("extra")
        (self.source / "quant.ew/ewext.dll").write_text("excluded")
        self.assertEqual(self.invoke("--source", self.source, "--platform", "both"), 0)
        self.assertEqual(runtime.run(self.root, [self.source], "both"), (0, 169))
        self.assertEqual(self.invoke("--check", "--platform", "both"), 0)
        for p, data in self.payload.items():
            self.assertEqual((self.root / p).read_bytes(), data)
        self.assertFalse((self.root / runtime.MOD / "extra.lua").exists())
        self.assertFalse((self.root / runtime.MOD / "ewext.dll").exists())

    def test_explicit_import_only_and_platform_selection(self):
        self.populate(upstream=False)
        self.assertEqual(self.invoke(), 1)
        self.assertEqual(self.invoke("--check"), 1)
        self.assertEqual(self.invoke("--source", self.source, "--check"), 1)
        self.assertFalse((self.root / runtime.MOD).exists())
        self.assertEqual(self.invoke("--source", self.source), 0)
        self.assertEqual(self.invoke("--check"), 0)
        self.assertEqual(self.invoke("--check", "--platform", "linux"), 1)
        self.assertEqual(self.invoke("--source", self.source, "--platform", "linux"), 0)
        self.assertTrue((self.root / runtime.LIBS["linux"]).is_file())
        self.assertFalse((self.root / runtime.LIBS["windows"]).exists())

    def test_missing_late_input_or_bad_hash_writes_nothing(self):
        self.populate(upstream=False)
        end = self.source / self.names[-1]
        end.unlink()
        self.assertEqual(self.invoke("--source", self.source), 1)
        end.write_bytes(b"bad")
        self.assertEqual(self.invoke("--source", self.source), 1)
        self.assertFalse((self.root / runtime.MOD).exists())
        end.write_bytes(self.payload[self.names[-1]])
        target = self.root / self.names[-1]
        target.parent.mkdir(parents=True)
        target.write_bytes(b"mine")
        self.assertEqual(self.invoke("--source", self.source), 1)
        self.assertEqual(target.read_bytes(), b"mine")
        self.assertFalse((self.root / self.names[0]).exists())

    def test_pins_reject_mutation_traversal_alias_and_incomplete_set(self):
        table = self.table.read_bytes()
        self.table.write_bytes(table + b"\n")
        self.assertEqual(self.invoke("--check"), 1)
        for invalid in (b"../outside", b"/absolute", b"ewext.dll", b"bad.pdb", b"X:bad", b"files/Test1.lua"):
            bad = table.replace(b"files/test0.lua", invalid)
            with mock.patch.object(runtime, "TABLE_SHA256", runtime.digest(bad)), self.assertRaises(ValueError):
                runtime.pins(bad)
        empty = b""
        with mock.patch.object(runtime, "TABLE_SHA256", runtime.digest(empty)), self.assertRaises(ValueError):
            runtime.pins(empty)

    @unittest.skipIf(os.name == "nt", "symlink creation requires Windows privileges")
    def test_links_and_rollback(self):
        self.populate(upstream=False)
        source = self.source / self.names[-1]
        source.rename(self.source / "elsewhere")
        source.symlink_to(self.source / "elsewhere")
        self.assertEqual(self.invoke("--source", self.source), 1)
        source.unlink()
        (self.source / "elsewhere").rename(source)
        (self.root / "Noita").symlink_to(self.base)
        self.assertEqual(self.invoke("--source", self.source), 1)
        (self.root / "Noita").unlink()
        old_open = Path.open

        def interrupted(path, *args, **kwargs):
            if path == self.root / self.names[5] and args == ("xb",):
                raise OSError("test fault")
            return old_open(path, *args, **kwargs)

        with mock.patch.object(Path, "open", interrupted):
            self.assertEqual(self.invoke("--source", self.source), 1)
        self.assertFalse((self.root / "Noita").exists())


if __name__ == "__main__":
    unittest.main()
