//! Independent, deliberately scalar description of a Noita rectangle.
//! The wire parser normally enforces exact sizes. Include malformed internal
//! updates here to keep the separate write boundary intact.
use super::*;
use encoding::{Header, RawPixel};

fn scalar(model: &mut WorldModel, update: &NoitaWorldUpdate, recent: &mut FxHashSet<ChunkCoord>) {
    let h = update.header;
    let width = i32::from(h.w) + 1;
    let cap = width * (i32::from(h.h) + 1);
    let mut i = 0;
    let (origin, _) = WorldModel::get_chunk_coords(h.x, h.y);
    model.chunks.entry(origin).or_default();
    for run in &update.runs {
        let pixel = Pixel {
            material: run.data.material,
            flags: if run.data.flags == 0 {
                PixelFlags::Normal
            } else {
                PixelFlags::Fluid
            },
        };
        for _ in 0..run.length {
            if i == cap {
                return;
            }
            let (coord, at) = WorldModel::get_chunk_coords(h.x + i % width, h.y + i / width);
            let dst = model.chunks.entry(coord).or_default();
            if dst.pixel(at) != pixel {
                dst.set_pixel(at, pixel);
                model.updated_chunks.insert(coord);
                recent.remove(&coord);
            }
            i += 1;
        }
    }
}

fn check_models(a: &WorldModel, b: &WorldModel) {
    assert_eq!(a.updated_chunks, b.updated_chunks);
    assert_eq!(a.full_write_chunks, b.full_write_chunks);
    assert_eq!(a.chunks.len(), b.chunks.len());
    for (coord, chunk) in &a.chunks {
        let other = &b.chunks[coord];
        assert!(chunk.same_grid(other), "pixels differ at {coord:?}");
        for offset in 0..CHUNK_AREA {
            assert_eq!(
                chunk.changed(offset),
                other.changed(offset),
                "at {coord:?} cell {offset}"
            );
        }
    }
}

fn fixture(x: i32, y: i32, w: u8, h: u8, stride: usize, variant: usize) -> NoitaWorldUpdate {
    let mut runs = Vec::new();
    let count = (usize::from(w) + 1) * (usize::from(h) + 1);
    for start in (0..count).step_by(stride) {
        let material = ((start / stride * 17 + variant) % 194) as u16;
        runs.push(PixelRun {
            length: stride.min(count - start) as u32,
            data: RawPixel {
                material,
                flags: ((start / stride + variant) % 2) as u8,
            },
        });
    }
    NoitaWorldUpdate {
        header: Header {
            x,
            y,
            w,
            h,
            run_count: runs.len() as u16,
        },
        runs,
    }
}

#[test]
fn observed_pixels_and_change_bits_match_the_scalar_rectangle() {
    for (x, y, w, h) in [
        (0, -128, 127, 127),
        (-256, 256, 127, 127),
        (0, 14, 127, 113),
        (15, 14, 112, 113),
        (96, -18, 47, 17),
        (-257, -257, 255, 255),
        (128, -129, 127, 127),
        (-7, 12, 6, 0),
        (i32::MIN, i32::MAX - 255, 255, 255),
        (i32::MAX - 127, i32::MIN, 127, 127),
    ] {
        let mut a = WorldModel::default();
        let mut b = WorldModel::default();
        let (mut ra, mut rb) = (FxHashSet::default(), FxHashSet::default());
        for (i, stride) in [
            65536, 65536, 128, 3, 1, 16, 15, 17, 31, 32, 33, 255, 129, 512, 512,
        ]
        .into_iter()
        .enumerate()
        {
            if i % 3 != 2 {
                a.reset_change_tracking();
                b.reset_change_tracking();
                ra.extend(a.chunks.keys().copied());
                rb.extend(b.chunks.keys().copied());
            }
            let mut update = fixture(x, y, w, h, stride, i / 2);
            match i {
                2 => update.runs.clear(),
                5 => update.runs[0].length = 0,
                6 => {
                    update.runs.truncate(3);
                }
                7 => update.runs[0].length = u32::MAX,
                8 => update.runs[0].data.flags = u8::MAX,
                9 => update.runs[0].data.material = Pixel::MAX_MATERIAL - 1,
                10 => update.runs[0].data.material = Pixel::MAX_MATERIAL,
                13 | 14 => {
                    for run in &mut update.runs {
                        run.data.material = u16::MAX;
                    }
                }
                _ => {}
            }
            scalar(&mut a, &update, &mut ra);
            b.apply_noita_update(&update, &mut rb);
            assert_eq!(ra, rb);
            check_models(&a, &b);
        }
    }
}

#[test]
#[ignore = "release mode CPU measurement of proxy input only"]
fn observed_rectangle_timing() {
    use std::{hint::black_box, time::Instant};
    const N: usize = 512;
    for (name, x, y, w, h, stride, updates) in [
        ("air", 0, -128, 127, 127, 16384, 1),
        ("layers", 0, -128, 127, 127, 128, 1),
        ("veins", 0, -128, 127, 127, 17, 1),
        ("churning", 0, -128, 127, 127, 17, 2),
        ("fine", 0, -128, 127, 127, 3, 2),
        ("individual", 0, -128, 127, 127, 1, 1),
        ("cross", -2, -130, 127, 127, 31, 2),
        ("patch", 106, -113, 47, 17, 9, 2),
    ] {
        let samples = [
            fixture(x, y, w, h, stride, 0),
            fixture(x, y, w, h, stride, 1),
        ];
        let mut model = WorldModel::default();
        let mut recent = FxHashSet::default();
        model.apply_noita_update(&samples[0], &mut recent);
        model.reset_change_tracking();
        let mut written = 0;
        let start = Instant::now();
        for i in 0..N {
            model.apply_noita_update(black_box(&samples[i % updates]), &mut recent);
            written += model.updated_chunks.len();
            black_box(&model);
            model.reset_change_tracking();
        }
        let ns = start.elapsed().as_nanos();
        let mut planes: Vec<_> = model.chunks.iter().collect();
        planes.sort_by_key(|(c, _)| (c.0, c.1));
        let mut sum = 0u64;
        for (_, chunk) in planes {
            for i in 0..CHUNK_AREA {
                sum = sum
                    .wrapping_mul(31)
                    .wrapping_add(u64::from(chunk.compact_pixel(i).0.get()));
            }
        }
        println!("input profile={name} count={N} changed={written} sum={sum} ns={ns}");
    }
}
