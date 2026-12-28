"""FXD1 file deltas. Verify all signed file hashes outside this codec."""
from io import BytesIO
import struct
import zlib

LIMIT = 128 << 20
MAGIC = b"FXD1"
HEADER = struct.Struct("<4sIIII")
SHIFT = struct.Struct("<i")
LITERAL = -(1 << 31)
BLOCK = 512
ANCHOR = 12
STEP = 128
# Compiled code is often aligned. Still search arbitrary byte offsets.
_ORDER = sorted(range(BLOCK - ANCHOR + 1), key=lambda offset: offset % 8 != 0)


def _require(ok, message):
    if not ok:
        raise ValueError(message)


def _file(data):
    _require(isinstance(data, bytes) and len(data) <= LIMIT, "Expected bytes up to 128 MiB")


def _positions(index, chunk, pos, last):
    yield pos + last
    if last:
        yield pos
    if not index or len(chunk) < ANCHOR:
        return
    attempts = 0
    for j in _ORDER:
        hit = index.get(chunk[j:j+ANCHOR])
        if hit is None:
            continue
        start = hit - j
        if start in (pos + last, pos):
            continue
        yield start
        attempts += 1
        if attempts == 8:
            break


def _xor(value, data):
    return (value ^ int.from_bytes(data, "little")).to_bytes(len(data), "little")


def encode(base: bytes, target: bytes) -> bytes:
    """Encode one file. Use the complete component if the delta is too large."""
    _file(base)
    _file(target)
    index = {base[i:i+ANCHOR]: i for i in range(0, len(base)-ANCHOR+1, STEP)}
    coder = zlib.compressobj(6)
    out = BytesIO()

    def write(piece):
        _require(len(piece) <= LIMIT-out.tell(), "Delta exceeds 128 MiB")
        out.write(piece)

    write(HEADER.pack(MAGIC, len(base), len(target), zlib.crc32(base), zlib.crc32(target)))
    last = 0
    for pos in range(0, len(target), BLOCK):
        chunk = target[pos:pos+BLOCK]
        size = len(chunk)
        value = int.from_bytes(chunk, "little")
        best, shift, data = size // 3, LITERAL, chunk
        for start in _positions(index, chunk, pos, last):
            if not 0 <= start <= len(base) - size:
                continue
            mask = _xor(value, base[start:start+size])
            score = mask.count(0)
            if score > best:
                best, shift, data = score, start - pos, mask
                if best * 5 >= size * 4:
                    break
        if shift != LITERAL:
            last = shift
        compressed = coder.compress(SHIFT.pack(shift) + data)
        if compressed:
            write(compressed)
    write(coder.flush())
    return out.getvalue()


def _inflate(payload):
    """Bound both output and unconsumed_tail. Demand one complete zlib stream."""
    stream = zlib.decompressobj()
    pos = HEADER.size
    while not stream.eof:
        part = payload[pos:pos+65536]
        try:
            raw = stream.decompress(part, 65536)
        except zlib.error as exc:
            raise ValueError("Invalid zlib stream") from exc
        consumed = len(part) - len(stream.unconsumed_tail)
        _require(consumed or raw or stream.eof, "Truncated zlib stream")
        _require(not stream.unused_data, "Trailing data in delta")
        pos += consumed
        yield raw
    _require(pos == len(payload), "Trailing data in delta")


def decode(base: bytes, payload: bytes, expected: int) -> bytes:
    """Reconstruct exactly the requested output or raise ValueError."""
    _file(base)
    _file(payload)
    _require(type(expected) is int and 0 <= expected <= LIMIT, "Invalid target size")
    _require(len(payload) >= HEADER.size, "Truncated delta")
    magic, old, size, base_crc, target_crc = HEADER.unpack_from(payload)
    _require(magic == MAGIC and old == len(base) and size == expected, "Wrong delta header")
    _require(zlib.crc32(base) == base_crc, "Wrong delta base")
    out = BytesIO()
    tail = b""
    for raw in _inflate(payload):
        batch = tail + raw
        offset = 0
        while offset < len(batch):
            pos = out.tell()
            n = min(BLOCK, expected-pos)
            _require(n > 0, "Excess delta data")
            end = offset + SHIFT.size + n
            if end > len(batch):
                break
            shift, = SHIFT.unpack_from(batch, offset)
            data = batch[offset+SHIFT.size:end]
            if shift != LITERAL:
                start = pos + shift
                _require(0 <= start <= len(base)-n, "Delta source outside base")
                data = _xor(int.from_bytes(data, "little"), base[start:start+n])
            out.write(data)
            offset = end
        tail = batch[offset:]
    _require(not tail and out.tell() == expected, "Incomplete delta")
    result = out.getvalue()
    _require(zlib.crc32(result) == target_crc, "Bad reconstructed data")
    return result
