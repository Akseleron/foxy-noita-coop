"""Contract tests for the standalone FXD1 codec. No package or network required."""
import random
import unittest
from unittest.mock import patch
import zlib

import update_delta as delta
from update_delta import BLOCK, HEADER, LITERAL, SHIFT, decode, encode

BASE = b"zero"+b"0"*508+b"hero"+b"a"*508
TARGET = BASE[512:-1]+b"A"+BASE[:512]+b"xyz"
# Also decoded by the Rust tests. +512, -512, then literal.
VECTOR = bytes.fromhex("465844310004000003040000d2b84ff63fff4f03"
                       "789c6360621805231b2830fcfbff7fa01d310a061c34545456010065b4050a")


class UpdateDelta(unittest.TestCase):
    def test_interoperable_vector(self):
        self.assertEqual(decode(BASE, VECTOR, len(TARGET)), TARGET)
        actual = encode(BASE, TARGET)
        self.assertEqual(actual[:HEADER.size], VECTOR[:HEADER.size])
        self.assertEqual(zlib.decompress(actual[HEADER.size:]), zlib.decompress(VECTOR[HEADER.size:]))

    def test_empty_short_unrelated_and_stream_boundaries(self):
        rng = random.Random(64)
        for size in (0, 1, BLOCK-1, BLOCK, BLOCK+1, 32768, 65535, 65536, 65537, 131077):
            data = rng.randbytes(size)
            for base, target in ((b"", data), (data, b""), (data, data),
                                 (rng.randbytes(size), data), (data, data[:-7]+b"x")):
                with self.subTest(size=size, old=len(base), new=len(target)):
                    self.assertEqual(decode(base, encode(base, target), len(target)), target)

    def test_small_insertions_and_moved_segments_stay_small(self):
        base = random.Random(8).randbytes(1 << 20)
        target = b"new"+base[65536:]+base[:65536]+b"tail"
        payload = encode(base, target)
        self.assertLess(len(payload), len(zlib.compress(target))//100)
        self.assertEqual(decode(base, payload, len(target)), target)
        self.assertEqual(encode(base, target), payload)

    def test_metadata_wrong_base_and_exact_eof(self):
        for size in range(len(VECTOR)):
            with self.assertRaises(ValueError):
                decode(BASE, VECTOR[:size], len(TARGET))
        for i in [*range(HEADER.size), -1]:
            data = bytearray(VECTOR)
            data[i] ^= 1
            with self.assertRaises(ValueError):
                decode(BASE, bytes(data), len(TARGET))
        for tail in (b"\x00", zlib.compress(b""), VECTOR):
            with self.assertRaises(ValueError):
                decode(BASE, VECTOR+tail, len(TARGET))
        with self.assertRaises(ValueError):
            decode(BASE[::-1], VECTOR, len(TARGET))

    def test_second_update_needs_the_first_result(self):
        template = random.Random(12).randbytes(1 << 20)
        a, b, c = (template[:123] + version + template[128:] for version in (b"5.4.0", b"5.4.1", b"5.4.2"))
        first, second = encode(a, b), encode(b, c)
        self.assertEqual(decode(decode(a, first, len(b)), second, len(c)), c)
        with self.assertRaises(ValueError):
            decode(a, second, len(c))

    def test_invalid_records_and_bounded_inflation(self):
        raw = zlib.decompress(VECTOR[HEADER.size:])
        for broken in (b"", raw[:-1], raw+b"x", raw+b"\0"*1048576,
                       SHIFT.pack(-1)+raw[4:], SHIFT.pack(513)+raw[4:],
                       SHIFT.pack(LITERAL+1)+raw[4:], SHIFT.pack(2147483647)+raw[4:],
                       raw[:-1]+b"X"):
            with self.assertRaises(ValueError):
                decode(BASE, VECTOR[:HEADER.size]+zlib.compress(broken), len(TARGET))

    def test_limits_and_unprofitable_encoding(self):
        for bad in (True, -1, 0, len(TARGET)+1, delta.LIMIT+1, 1 << 64):
            with self.assertRaises(ValueError):
                decode(BASE, VECTOR, bad)
        with patch.object(delta, "LIMIT", 1024):
            self.assertEqual(decode(BASE, encode(BASE, BASE), 1024), BASE)
            for old, new in ((TARGET, BASE), (BASE, TARGET), (b"", random.Random(7).randbytes(1024))):
                with self.assertRaises(ValueError):
                    encode(old, new)
            with self.assertRaises(ValueError):
                decode(BASE, b"\x00"*1025, 0)


if __name__ == "__main__":
    unittest.main()
