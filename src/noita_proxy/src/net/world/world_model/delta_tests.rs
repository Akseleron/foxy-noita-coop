//! Independent, per-cell encoder retained as the byte-for-byte reference.
use super::*;
use std::hint::black_box;

const AT: ChunkCoord = ChunkCoord(-13, 61);
const PROFILES: [&str; 9] = [
    "none", "last", "sparse", "snow", "row", "stripe", "holes", "mixed", "full",
];

fn scalar(chunk: &Chunk, all: bool) -> ChunkDelta {
    let mut runner = PixelRunner::new();
    for i in 0..CHUNK_AREA {
        runner.put_pixel((all || chunk.changed(i)).then(|| chunk.compact_pixel(i)));
    }
    ChunkDelta {
        chunk_coord: AT,
        runs: runner.build().into(),
    }
}

fn expected(chunk: &Chunk) -> ChunkData {
    let mut runner = PixelRunner::new();
    for i in 0..CHUNK_AREA {
        runner.put_pixel(chunk.compact_pixel(i));
    }
    ChunkData {
        runs: runner.build(),
    }
}

fn exercise(model: &WorldModel) {
    let chunk = &model.chunks[&AT];
    let full = chunk.to_chunk_data();
    let reference = expected(chunk);
    assert_eq!(full.runs, reference.runs);
    assert_eq!(bitcode::encode(&full), bitcode::encode(&reference));
    for all in [false, true] {
        let d = model.get_chunk_delta(AT, all).unwrap();
        let correct = scalar(chunk, all);
        assert!(d.valid());
        assert_eq!(d.chunk_coord, AT);
        assert_eq!(d.runs.len(), correct.runs.len());
        assert_eq!(d.runs, correct.runs);
        assert_eq!(bitcode::encode(&d), bitcode::encode(&correct));
    }
}

fn next(s: &mut u32) -> u32 {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    *s
}

fn fixture(name: &str, seed: u32) -> WorldModel {
    let mut model = WorldModel::default();
    let c = model.chunks.entry(AT).or_default();
    let mut s = seed;
    for i in 0..CHUNK_AREA {
        let r = next(&mut s);
        let y = i / CHUNK_SIZE;
        let x = i % CHUNK_SIZE;
        let (flags, material) = match name {
            "none" | "last" => (PixelFlags::Unknown, 0),
            "snow" => (PixelFlags::Normal, u16::from(y > 63 + (x / 8) % 4)),
            "full" | "row" => (PixelFlags::Normal, (y / 24) as u16),
            "mixed" => (
                if r & 1 == 0 {
                    PixelFlags::Fluid
                } else {
                    PixelFlags::Normal
                },
                (r >> 8) as u16 % 2046,
            ),
            "holes" | "stripe" | "sparse" => (PixelFlags::Fluid, 31),
            _ => panic!("missing profile {name}"),
        };
        c.set_pixel(i, Pixel { flags, material });
    }
    c.clear_changed();
    for i in 0..CHUNK_AREA {
        let (x, y) = (i % CHUNK_SIZE, i / CHUNK_SIZE);
        if match name {
            "none" => false,
            "last" => i + 1 == CHUNK_AREA,
            "sparse" => next(&mut s) % 1000 < 2,
            "snow" => y.abs_diff(63 + (x / 8) % 4) <= 1,
            "row" => (CHUNK_SIZE - 1..CHUNK_SIZE * 2 + 1).contains(&i),
            "stripe" => x > 40 && x < 97,
            "holes" => next(&mut s) % 9 != 0,
            "mixed" => next(&mut s) % 5 != 0,
            "full" => true,
            _ => unreachable!(),
        } {
            c.mark_changed(i);
        }
    }
    model
}

#[test]
fn outbound_delta_matches_scalar_spans_and_serialization() {
    assert!(WorldModel::default().get_chunk_delta(AT, true).is_none());
    for name in PROFILES {
        exercise(&fixture(name, 417005));
    }
    let mut model = WorldModel::default();
    for i in [
        0, 1, 7, 8, 14, 15, 16, 17, 30, 31, 32, 33, 62, 63, 64, 126, 127, 128, 255, 256, 8191,
        8192, 16382, 16383,
    ] {
        let c = model.chunks.entry(AT).or_default();
        c.clear_changed();
        c.mark_changed(i);
        exercise(&model);
        let c = model.chunks.get_mut(&AT).unwrap();
        c.set_pixel(
            i,
            Pixel {
                flags: PixelFlags::Fluid,
                material: Pixel::MAX_MATERIAL - 1,
            },
        );
        exercise(&model);
    }
}

#[test]
fn outbound_delta_matches_sparse_dense_alternating_and_random_materials() {
    let mut s = 417005;
    for case in 0..96 {
        let mut model = WorldModel::default();
        let c = model.chunks.entry(AT).or_default();
        let mut material = 0;
        for i in 0..CHUNK_AREA {
            let r = next(&mut s);
            if i == 0 || (r & 127) <= case {
                material = match (r >> 7) % 5 {
                    0 => 0,
                    1 => Pixel::MAX_MATERIAL - 1,
                    2 => Pixel::MAX_MATERIAL,
                    3 => u16::MAX,
                    _ => (r >> 12) as u16 % 2047,
                };
            }
            let flags = match (r >> 8) % 4 {
                0 => PixelFlags::Unknown,
                1 => PixelFlags::Fluid,
                _ => PixelFlags::Normal,
            };
            c.set_pixel(i, Pixel { flags, material });
        }
        c.clear_changed();
        for i in 0..CHUNK_AREA {
            let dirty = match case % 8 {
                0 => i % 2 == 0,
                1 => i % 2 == 1,
                2 => i % 32 == 31,
                3 => i % 31 != 0,
                4 => (i / 16) % 2 == 0,
                _ => next(&mut s) % 96 < case,
            };
            if dirty {
                c.mark_changed(i);
            }
        }
        exercise(&model);
        model.chunks.get_mut(&AT).unwrap().clear_changed();
        exercise(&model);
    }
}

#[test]
#[ignore = "release microbenchmark; no I/O, transport or game FPS"]
fn outbound_delta_timing() {
    for name in PROFILES {
        let all = name == "full";
        let model = fixture(name, 417005);
        let chunk = &model.chunks[&AT];
        let first = model.get_chunk_delta(AT, all).unwrap();
        assert_eq!(first.runs, scalar(chunk, all).runs);
        let checksum = bitcode::encode(&first).iter().fold(0u64, |acc, &v| {
            acc.wrapping_mul(257).wrapping_add(u64::from(v))
        });
        let changed = (0..CHUNK_AREA).filter(|&i| all || chunk.changed(i)).count();
        let count = 500;
        for _ in 0..20 {
            black_box(
                black_box(&model)
                    .get_chunk_delta(AT, black_box(all))
                    .unwrap(),
            );
        }
        let start = std::time::Instant::now();
        for _ in 0..count {
            black_box(
                black_box(&model)
                    .get_chunk_delta(AT, black_box(all))
                    .unwrap(),
            );
        }
        let elapsed = start.elapsed().as_nanos();
        println!(
            "input profile={name} count={count} changed={changed} sum={checksum} ns={elapsed}"
        );
    }
}
