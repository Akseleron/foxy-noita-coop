//! FXD1, one bounded zlib stream of shifted XOR or literal blocks.
//! The caller authenticates the base, delta and result against the signed index.
use eyre::{Result, ensure, eyre};
use flate2::{Crc, Decompress, FlushDecompress, Status};

const LIMIT: usize = 128 << 20;
const HEADER: usize = 20;
const BLOCK: usize = 512;
const LITERAL: i32 = i32::MIN;

fn crc(bytes: &[u8]) -> u32 {
    let mut crc = Crc::new();
    crc.update(bytes);
    crc.sum()
}

fn append(base: &[u8], out: &mut Vec<u8>, batch: &[u8], expected: usize) -> Result<()> {
    for record in batch.chunks(BLOCK + 4) {
        let n = BLOCK.min(expected - out.len());
        ensure!(
            n > 0 && record.len() == n + 4,
            "Invalid delta record length"
        );
        let shift = i32::from_le_bytes(record[..4].try_into()?);
        let data = &record[4..];
        if shift == LITERAL {
            out.extend_from_slice(data);
        } else {
            // The bounded output position plus any i32 shift fits i64, also on i686.
            let start = usize::try_from(out.len() as i64 + i64::from(shift))?;
            let src = base
                .get(start..)
                .and_then(|s| s.get(..n))
                .ok_or_else(|| eyre!("Delta source outside base"))?;
            out.extend(src.iter().zip(data).map(|(a, b)| a ^ b));
        }
    }
    Ok(())
}

pub(super) fn decode(base: &[u8], payload: &[u8], expected: usize) -> Result<Vec<u8>> {
    ensure!(
        expected <= LIMIT && base.len() <= LIMIT && (HEADER..=LIMIT).contains(&payload.len()),
        "Invalid delta size"
    );
    let (header, data) = payload.split_at(HEADER);
    ensure!(
        &header[..4] == b"FXD1"
            && header[4..8] == (base.len() as u32).to_le_bytes()
            && header[8..12] == (expected as u32).to_le_bytes(),
        "Wrong delta header"
    );
    ensure!(
        header[12..16] == crc(base).to_le_bytes(),
        "Wrong delta base"
    );
    let mut out = Vec::new();
    out.try_reserve_exact(expected)?;
    // Only whole records are processed except for the final partial block.
    // read_exact alone cannot distinguish an absent zlib trailer from a valid EOF.
    let mut batch = [0u8; (BLOCK + 4) * 64];
    let mut filled = 0;
    let mut z = Decompress::new(true);
    loop {
        let before = z.total_in();
        let written = z.total_out();
        let status = z.decompress(
            &data[before as usize..],
            &mut batch[filled..],
            FlushDecompress::None,
        )?;
        let produced = (z.total_out() - written) as usize;
        filled += produced;
        if filled == batch.len() || status == Status::StreamEnd {
            append(base, &mut out, &batch[..filled], expected)?;
            filled = 0;
        }
        if status == Status::StreamEnd {
            ensure!(z.total_in() == data.len() as u64, "Trailing delta data");
            break;
        }
        ensure!(z.total_in() > before || produced > 0, "Truncated delta");
    }
    ensure!(out.len() == expected, "Incomplete delta");
    ensure!(
        header[16..20] == crc(&out).to_le_bytes(),
        "Bad reconstructed data"
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    // tools/test_update_delta.py: positive and negative shifts, XOR and literal.
    const VECTOR: &[u8] = &[
        0x46, 0x58, 0x44, 0x31, 0x00, 0x04, 0x00, 0x00, 0x03, 0x04, 0x00, 0x00, 0xd2, 0xb8, 0x4f,
        0xf6, 0x3f, 0xff, 0x4f, 0x03, 0x78, 0x9c, 0x63, 0x60, 0x62, 0x18, 0x05, 0x23, 0x1b, 0x28,
        0x30, 0xfc, 0xfb, 0xff, 0x7f, 0xa0, 0x1d, 0x31, 0x0a, 0x06, 0x1c, 0x34, 0x54, 0x54, 0x56,
        0x01, 0x00, 0x65, 0xb4, 0x05, 0x0a,
    ];

    fn base() -> Vec<u8> {
        [b"zero".as_slice(), &[b'0'; 508], b"hero", &[b'a'; 508]].concat()
    }

    fn packet(source: &[u8], target: &[u8], records: &[u8]) -> Vec<u8> {
        let mut bytes = b"FXD1".to_vec();
        for word in [
            source.len() as u32,
            target.len() as u32,
            crc(source),
            crc(target),
        ] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let mut z = ZlibEncoder::new(bytes, Compression::fast());
        z.write_all(records).unwrap();
        z.finish().unwrap()
    }

    #[test]
    fn reads_python_delta_and_checks_base_and_result() {
        let base = base();
        let wanted = [&base[512..1023], b"A", &base[..512], b"xyz"].concat();
        assert_eq!(decode(&base, VECTOR, wanted.len()).unwrap(), wanted);
        assert!(decode(&vec![0; 1024], VECTOR, wanted.len()).is_err());
        for len in [0, wanted.len() - 1, wanted.len() + 1, LIMIT + 1, usize::MAX] {
            assert!(decode(&base, VECTOR, len).is_err());
        }
        for i in (0..HEADER).chain([VECTOR.len() - 1]) {
            let mut bad = VECTOR.to_vec();
            bad[i] ^= 1;
            assert!(decode(&base, &bad, wanted.len()).is_err());
        }
    }

    #[test]
    fn rejects_every_truncation_and_trailing_input() {
        let base = base();
        for end in 0..VECTOR.len() {
            assert!(decode(&base, &VECTOR[..end], 1027).is_err(), "end {end}");
        }
        for tail in [
            b"\0".as_slice(),
            &VECTOR[HEADER..],
            &packet(&[], &[], &[])[HEADER..],
        ] {
            assert!(decode(&base, &[VECTOR, tail].concat(), 1027).is_err());
        }
    }

    #[test]
    fn rejects_out_of_range_shifts_and_wrong_record_lengths() {
        let source = [0; BLOCK];
        for shift in [-1, 1, LITERAL + 1, i32::MAX] {
            let raw = [shift.to_le_bytes().as_slice(), &source].concat();
            assert!(decode(&source, &packet(&source, &source, &raw), BLOCK).is_err());
        }
        for n in [0, 1, 3, BLOCK + 3, BLOCK + 5, 1 << 20] {
            let bad = packet(&source, &source, &vec![0; n]);
            assert!(decode(&source, &bad, BLOCK).is_err());
        }
    }

    #[test]
    fn variable_tail_including_an_exact_batch_and_empty_output() {
        for n in [
            0,
            1,
            BLOCK - 1,
            BLOCK,
            BLOCK * 64 - 1,
            BLOCK * 64,
            BLOCK * 64 + 1,
            BLOCK * 256,
        ] {
            let data = vec![0; n];
            let encoded = packet(&data, &data, &vec![0; n + n.div_ceil(BLOCK) * 4]);
            assert_eq!(decode(&data, &encoded, n).unwrap(), data);
            assert!(decode(&data, &encoded[..encoded.len() - 1], n).is_err());
        }
    }
}
