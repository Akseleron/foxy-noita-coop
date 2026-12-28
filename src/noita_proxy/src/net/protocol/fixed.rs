//! Independent, byte-exact player states. Omitted fields use constants
//! or earlier bytes of THIS packet. Missing/reordered packets do not
//! change the interpretation of a slot, aim, gamepad, button or clock.
use super::{Fault, NetMsg, player_frame_valid};

// LZ4 prepends uncompressed size as LE u32. A valid 16 MiB record
// can never set its high byte to this value.
pub(super) const TAG: u8 = 0xf5;
const LEN: usize = 104;
const LIMIT: usize = 68;
const BASE: [u8; LEN] = {
    let mut b = [0; LEN];
    // +100.0f32 and +60.0f32 little-endian. No float arithmetic.
    b[22] = 0xc8;
    b[23] = 0x42;
    b[101] = 0x70;
    b[102] = 0x42;
    b[103] = 1;
    b
};
// Each bit means a literal span. Zero means the default in BASE,
// except for the two repeated mouse pairs. Span order is the wire ABI.
const START: [usize; 17] = [
    1, 4, 12, 20, 28, 36, 44, 52, 60, 68, 76, 80, 83, 87, 95, 99, LEN,
];

pub(super) fn pack(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() != LEN || data[0] == 0 || !player_frame_valid(data) {
        return None;
    }
    let mut out = Vec::with_capacity(LIMIT);
    out.extend_from_slice(&[data[0], 0, 0, TAG]);
    let mut mask = 0u16;
    for i in 0..16 {
        let (lo, hi) = (START[i], START[i + 1]);
        let default = match lo {
            36 | 52 => &data[lo - 8..lo],
            _ => &BASE[lo..hi],
        };
        if &data[lo..hi] != default {
            if out.len() + hi - lo > LIMIT {
                return None;
            }
            mask |= 1 << i;
            out.extend_from_slice(&data[lo..hi]);
        }
    }
    out[1..3].copy_from_slice(&mask.to_le_bytes());
    Some(out)
}

pub(super) fn unpack(body: &[u8]) -> Result<NetMsg, Fault> {
    if !(4..=LIMIT).contains(&body.len()) || body[3] != TAG || body[0] == 0 {
        return Err(Fault::Malformed);
    }
    let mut data = BASE.to_vec();
    data[0] = body[0];
    let mask = u16::from_le_bytes([body[1], body[2]]);
    let mut remaining = &body[4..];
    for i in 0..16 {
        let (lo, hi) = (START[i], START[i + 1]);
        if mask & (1 << i) != 0 {
            let (field, tail) = remaining
                .split_at_checked(hi - lo)
                .ok_or(Fault::Malformed)?;
            data[lo..hi].copy_from_slice(field);
            remaining = tail;
        } else if lo == 36 || lo == 52 {
            data.copy_within(lo - 8..lo, lo);
        }
    }
    if !remaining.is_empty() || !player_frame_valid(&data) {
        return Err(Fault::Malformed);
    }
    Ok(NetMsg::PlayerFrame { data })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, time::Instant};

    fn base() -> [u8; LEN] {
        let mut data = BASE;
        data[0] = 0x87;
        data
    }

    fn eq_frame(wire: &[u8], expected: &[u8]) {
        let NetMsg::PlayerFrame { data } = unpack(wire).unwrap() else {
            panic!()
        };
        assert_eq!(data, expected);
    }

    #[test]
    fn each_field_and_every_truncation_are_checked_even_at_the_first_frame() {
        let plain = base();
        assert_eq!(pack(&plain).unwrap(), [0x87, 0, 0, TAG]);
        assert_eq!(plain[20..24], 100f32.to_le_bytes());
        assert_eq!(plain[99..103], 60f32.to_le_bytes());
        for pos in 1..LEN {
            let mut raw = plain;
            raw[pos] ^= 1;
            let wire = pack(&raw).unwrap();
            eq_frame(&wire, &raw);
            for end in 0..wire.len() {
                assert!(unpack(&wire[..end]).is_err());
            }
            let mut long = wire;
            long.push(1);
            assert!(unpack(&long).is_err());
        }
        let mut both = plain;
        both[28..36].copy_from_slice(&0x80000000fffe0000u64.to_le_bytes());
        both.copy_within(28..36, 36);
        both[44..52].copy_from_slice(&0x8000000000000000u64.to_le_bytes());
        both.copy_within(44..52, 52);
        let wire = pack(&both).unwrap();
        assert_eq!(&wire[..4], &[0x87, 0x50, 0, TAG]);
        assert_eq!(wire.len(), 20);
        eq_frame(&wire, &both);
        eq_frame(&pack(&plain).unwrap(), &plain);
        assert!(pack(&[0; LEN]).is_none());
        assert!(pack(&[0x87; LEN - 1]).is_none());
        let mut noise = [123; LEN];
        noise[0] = 0x87;
        noise[80] = 1;
        assert!(pack(&noise).is_none());
        for flags in [0, 0x7f, 0x82, 0x90] {
            assert!(unpack(&[flags, 0, 0, TAG]).is_err());
        }
        assert!(unpack(&[0x80, 1, 0, TAG, 1, 0, 0]).is_err());
        assert!(unpack(&[0x87, 0, 8, TAG, 2, 0, 0]).is_err());
    }

    #[test]
    fn decode_masks_are_bounded_and_round_trip_without_prior_frames() {
        for mask in 0..=u16::MAX {
            let mut data = base();
            let mut wire = vec![data[0], mask as u8, (mask >> 8) as u8, TAG];
            for i in 0..16 {
                let (lo, hi) = (START[i], START[i + 1]);
                if mask & (1 << i) != 0 {
                    data[lo..hi].fill((i + 1) as u8);
                    if lo == 80 {
                        data[lo] = 1;
                    }
                    wire.extend_from_slice(&data[lo..hi]);
                } else if lo == 36 || lo == 52 {
                    data.copy_within(lo - 8..lo, lo);
                }
            }
            if wire.len() > LIMIT {
                assert!(pack(&data).is_none() && unpack(&wire).is_err());
            } else {
                assert_eq!(pack(&data).unwrap(), wire);
                eq_frame(&wire, &data);
            }
        }
    }

    #[test]
    fn public_codec_preserves_input_changes_lost_predecessors_and_extended_states() {
        use super::super::{decode, encode};
        let mut first = base();
        first[0] = 0x8f;
        first[1..4].copy_from_slice(&[3, 0xff, 0xff]);
        first[76..80].copy_from_slice(&417005i32.to_le_bytes());
        first[80..83].copy_from_slice(&[1, 0xff, 0x3f]);
        first[83..87].copy_from_slice(&(-3i32).to_le_bytes());
        first[87..91].copy_from_slice(&(-0.0f32).to_le_bytes());
        let next = base();
        let mut noisy = [0x77; LEN];
        noisy[0] = 0x87;
        noisy[80] = 1;
        let mut extended = noisy;
        extended[0] = 0;
        for (frame, compact) in [
            (first, true),
            (noisy, false),
            (extended, false),
            (next, true),
            (first, true),
            (next, true),
        ] {
            let msg = NetMsg::PlayerFrame {
                data: frame.to_vec(),
            };
            let wire = encode(&msg);
            assert_eq!(wire[3] == TAG, compact);
            let NetMsg::PlayerFrame { data } = decode(&wire).unwrap() else {
                panic!()
            };
            assert_eq!(data, frame);
            if compact {
                for end in 0..wire.len() {
                    assert!(decode(&wire[..end]).is_err());
                }
            }
        }
        let mut invalid = base();
        invalid[0] = 0x82;
        assert!(
            decode(&encode(&NetMsg::PlayerFrame {
                data: invalid.to_vec()
            }))
            .is_err()
        );
        assert!(decode(&[0x87, 0, 0, TAG, 0]).is_err());
        assert!(decode(&[0x87, 0xff, 0xff, TAG]).is_err());
        assert!(decode(&[0x87, 0, 0, TAG - 1]).is_err());
    }

    #[test]
    #[ignore = "only scripted fixtures from private Linux Direct rooms"]
    fn measure_fixed_corpus() {
        for (index, path) in
            env::split_paths(&env::var_os("FOXY_FRAME_SAMPLE").unwrap()).enumerate()
        {
            let raw = fs::read(path).unwrap();
            assert!(raw.len() % (LEN * 64) == 0 && (1..=192 * 64 * LEN).contains(&raw.len()));
            let frames: Vec<_> = raw.chunks_exact(LEN).collect();
            let start = Instant::now();
            let old: Vec<_> = frames
                .iter()
                .map(|frame| {
                    assert!(player_frame_valid(frame));
                    lz4_flex::compress_prepend_size(&bitcode::encode(&NetMsg::PlayerFrame {
                        data: frame.to_vec(),
                    }))
                    .len()
                })
                .collect();
            let old_time = start.elapsed().as_micros();
            let start = Instant::now();
            let new: Vec<_> = frames.iter().map(|frame| pack(frame)).collect();
            let new_time = start.elapsed().as_micros();
            let mut groups = [[0usize; 5]; 2];
            for ((frame, old), encoded) in frames.iter().zip(old).zip(new) {
                let group = &mut groups[usize::from(frame[0] >= 0x88)];
                group[0] += 1;
                group[1] += old;
                group[2] += encoded.as_deref().map_or(old, |s| s.len());
                if let Some(wire) = encoded {
                    eq_frame(&wire, frame);
                    group[4] += usize::from(wire.len() > old);
                } else {
                    group[3] += 1;
                }
            }
            println!("CORPUS {index} {groups:?} {old_time} {new_time}");
        }
    }
}
