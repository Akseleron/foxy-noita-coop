use super::*;

type Point = (i32, i32);
const S: i32 = CHUNK_SIZE as i32;

fn original(i: usize) -> Pixel {
    Pixel {
        material: if i % 53 == 18 { 5 } else { 1 },
        flags: PixelFlags::Fluid,
    }
}

pub(super) fn fixture() -> (tempfile::TempDir, WorldManager) {
    let dir = tempfile::tempdir().unwrap();
    let mut world = WorldManager::new(true, OmniPeerId(0), SaveState::new(dir.path()));
    world.materials.insert(1, (1, 1, CellType::Solid, 0));
    world.materials.insert(5, (1, 1, CellType::Gas, 0));
    let mut chunk = Chunk::default();
    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
        chunk.set_pixel(i, original(i));
    }
    let data = chunk.to_chunk_data();
    for x in -2..2 {
        for y in -2..2 {
            world.chunk_storage.insert(ChunkCoord(x, y), data.clone());
        }
    }
    (dir, world)
}

// Original pixel predicate. Preserve the absolute products, reciprocal
// multiplication and truncation, even for points behind the start.
fn legacy_hit((x, y): Point, (lx, ly): Point, r: i32, px: i32, py: i32) -> bool {
    let (dx, dy) = (lx - x, ly - y);
    let (mut a, mut b) = (px - x, py - y);
    let norm = dx * dx + dy * dy;
    if norm != 0 {
        let dot = (a * dx).abs() + (b * dy).abs();
        let t = (f64::from(dot) * f64::from(norm).recip()).min(1.0);
        a -= (t * f64::from(dx)) as i32;
        b -= (t * f64::from(dy)) as i32;
    }
    a * a + b * b <= r * r
}

#[test]
fn drill_matches_full_chunk_scan() {
    let (_dir, mut world) = fixture();
    let initial = world.chunk_storage.clone();
    // None invokes the line path (including its stationary fallback).
    // Some invokes a material-writing circle directly.
    for (a, b, r, fill) in [
        ((-1, 0), (0, 0), 0, None),
        ((0, 0), (0, 0), 0, None),
        ((0, -1), (0, -1), 3, None),
        ((-S - 1, 33), (-S + 1, 33), 3, None),
        ((-1, -S + 6), (-1, -S - 3), 3, None),
        ((-6, 8), (7, -5), 3, None),
        ((7, -5), (-6, 8), 3, None),
        ((-87, 30), (-38, 49), 0, None),
        ((S - 1, -S), (S + 1, -S + 1), 3, None),
        // Interior chunks touched by the line need not contain an endpoint
        // or have any corner in the cut. Exercise both slopes and directions.
        ((-64, -32), (192, 224), 3, None),
        ((192, 224), (-64, -32), 3, None),
        ((-64, 224), (192, -32), 3, None),
        ((-151, -230), (199, 144), 0, None),
        ((-180, 51), (230, -20), 1, None),
        ((-2, 1), (1, -2), S + 3, None),
        ((-S, S - 1), (-S, S - 1), 3, Some(7)),
        ((-4, 2), (-4, 2), S + 5, Some(7)),
    ] {
        for chance in [0, 100] {
            world.chunk_storage.clone_from(&initial);
            if fill.is_some() {
                world.cut_through_world_circle(a.0, a.1, r, fill, chance);
            } else {
                let msg = format!("{} {} {} {} {r}.75 {chance}", a.0, b.0, a.1, b.1);
                world.read_drill_line(msg.split_ascii_whitespace()).unwrap();
            }
            assert_eq!(world.chunk_storage.len(), initial.len());
            for &coord in initial.keys() {
                let ChunkCoord(cx, cy) = coord;
                let mut chunk = Chunk::default();
                world.chunk_storage[&coord].apply_to_chunk(&mut chunk);
                for i in 0..CHUNK_SIZE * CHUNK_SIZE {
                    let x = cx * S + (i % CHUNK_SIZE) as i32;
                    let y = cy * S + (i / CHUNK_SIZE) as i32;
                    let mut expected = original(i);
                    if chance == 100 && expected.material == 1 && legacy_hit(a, b, r, x, y) {
                        expected.material = fill.unwrap_or(0);
                        expected.flags = PixelFlags::Normal;
                    }
                    assert_eq!(
                        chunk.pixel(i),
                        expected,
                        "{a:?} -> {b:?} r={r} fill={fill:?} chance={chance} at {x},{y}"
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "timing only, run with RAYON_NUM_THREADS=1 and --nocapture"]
fn drill_short_steps_timing() {
    let (_dir, mut world) = fixture();
    let limit = 2 * S - 8;
    let start = Instant::now();
    for x in -limit..limit {
        world.cut_through_world_line(x, 31, x + 1, 31, 3, 100);
    }
    let elapsed = start.elapsed();
    for cx in -2..2 {
        let mut chunk = Chunk::default();
        world.chunk_storage[&ChunkCoord(cx, 0)].apply_to_chunk(&mut chunk);
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            let x = cx * S + (i % CHUNK_SIZE) as i32;
            let y = (i / CHUNK_SIZE) as i32;
            let mut expected = original(i);
            let step = x.clamp(-limit, limit - 1);
            if expected.material == 1 && legacy_hit((step, 31), (step + 1, 31), 3, x, y) {
                expected.material = 0;
                expected.flags = PixelFlags::Normal;
            }
            assert_eq!(chunk.pixel(i), expected, "at {x},{y}");
        }
    }
    println!("{} one-pixel cuts: {elapsed:?}", 2 * limit);
}

#[test]
fn drill_wire_defaults_and_invalid_fields() {
    let (_dir, mut world) = fixture();
    for msg in [
        "0 1 2",
        "0 1 2 3 -0.5",
        "0 1 2 3 NaN",
        "0 1 2 3 inf",
        "0 1 2 3 1e90",
        "0 1 2 3 bad",
        "2147483647 0 2 3 3.75",
        "-2147483648 0 2 3 0",
        "-1073741824 1073741823 2 3 1",
    ] {
        assert!(
            world
                .read_drill_line(msg.split_ascii_whitespace())
                .is_none(),
            "{msg}"
        );
    }
    let mut chunk = Chunk::default();
    let at = |x: usize| 42 * CHUNK_SIZE + x;
    world.chunk_storage[&ChunkCoord(0, 0)].apply_to_chunk(&mut chunk);
    assert_eq!(chunk.pixel(at(44)).material, 1);
    world
        .read_drill_line("32 32 42 42".split_ascii_whitespace())
        .unwrap();
    world.chunk_storage[&ChunkCoord(0, 0)].apply_to_chunk(&mut chunk);
    assert_eq!(chunk.pixel(at(44)).material, 0);
    assert_eq!(chunk.pixel(at(45)).material, 1);
}

#[test]
fn drill_last_chunk_coordinates_do_not_overflow() {
    let (_dir, mut world) = fixture();
    let last = i32::MAX.div_euclid(S);
    let initial = world.chunk_storage[&ChunkCoord(0, 0)].clone();
    world.chunk_storage.insert(ChunkCoord(last, 1), initial);
    world
        .read_drill_line("2147483519 2147483520 127 128 1.75 100".split_ascii_whitespace())
        .unwrap();
    let mut chunk = Chunk::default();
    world.chunk_storage[&ChunkCoord(last, 1)].apply_to_chunk(&mut chunk);
    assert_eq!(chunk.pixel(0).material, 0);
    assert_eq!(chunk.pixel(2), original(2));
}

#[test]
fn drill_rle_matches_full_decode_and_random_stream() {
    use rand::{SeedableRng, rngs::StdRng};
    let (_dir, mut world) = fixture();
    let c = ChunkCoord(0, 0);
    let paint = Pixel {
        material: 7,
        flags: PixelFlags::Normal,
    };
    let mut partial = ChunkData::new(1);
    partial.runs[0].length = 63;
    partial.runs.push(partial.runs[0]); // adjacent equal spans, then unknown
    let mut overlong = ChunkData::new(3);
    overlong.runs[0].length = u32::MAX;
    for data in [
        world.chunk_storage[&c].clone(),
        ChunkData::make_random(), // single-pixel runs
        Chunk::default().to_chunk_data(),
        partial,
        overlong,
    ] {
        world.chunk_storage.insert(c, data.clone());
        for (xs, ys, chance) in [
            (0..11, 0..15, 37),
            (36..44, 57..70, 91),
            (121..S, 109..S, 100),
            (0..S, 0..S, 12),
        ] {
            let mut reference = Chunk::default();
            data.apply_to_chunk(&mut reference);
            let mut before = StdRng::seed_from_u64(417);
            let mut after = before.clone();
            let hit = |x: i32, y: i32| (x + 3 * y) % 4 != 1;
            let mut changed = false;
            for x in xs.clone() {
                for y in ys.clone() {
                    let at = (x + S * y) as usize;
                    if hit(x, y)
                        && reference.pixel(at).material != 5
                        && (chance == 100 || before.random_bool(f64::from(chance) / 100.0))
                    {
                        reference.set_pixel(at, paint);
                        changed = true;
                    }
                }
            }
            let result = world.drill_chunk(c, xs, ys, paint, drill::rolls(chance, &mut after), hit);
            assert_eq!(before.random::<u64>(), after.random::<u64>());
            assert_eq!(changed, result.is_some());
            if let Some((coord, encoded, live)) = result {
                assert_eq!(coord, c);
                assert!(!live && encoded.valid());
                assert_eq!(encoded.runs, reference.to_chunk_data().runs);
            }
        }
    }
}

#[test]
fn drill_rle_preserves_source_priority_and_map_notifications() {
    use crate::net::NetMsg;
    let c = ChunkCoord(0, 0);
    for outbound in [true, false] {
        let (_dir, mut world) = fixture();
        world.inbound_model.apply_chunk_data(c, &ChunkData::new(3));
        if outbound {
            world.outbound_model.apply_chunk_data(c, &ChunkData::new(2));
        }
        world.inbound_model.reset_change_tracking();
        world.outbound_model.reset_change_tracking();
        world.map_credit(OmniPeerId(7), 99, 8);
        world.cut_through_world_circle(42, 0, 1, None, 0);
        assert!(world.map.remote(&world.chunk_storage, |_| true).is_none());
        assert!(!world.is_storage_recent.contains(&c));
        // A second identical hit still publishes a map revision. The third
        // cut must retain the first two even though live terrain is stale.
        for step in 0..3 {
            if step == 2 {
                world.cut_through_world_circle(10, 0, 0, Some(7), 100);
            } else {
                world.cut_through_world_line(0, 0, 1, 0, 0, 100);
            }
            assert!(world.is_storage_recent.contains(&c));
            let (_, NetMsg::MapWindow { view: 99, tiles }) =
                world.map.remote(&world.chunk_storage, |_| true).unwrap()
            else {
                panic!("missing map update")
            };
            assert_eq!(tiles.len(), 1);
            assert_eq!(tiles[&c].runs, world.chunk_storage[&c].runs);
            let mut chunk = Chunk::default();
            tiles[&c].apply_to_chunk(&mut chunk);
            let source = if outbound { 2 } else { 3 };
            assert_eq!(chunk.pixel(0).material, 0);
            assert_eq!(chunk.pixel(1).material, 0);
            assert_eq!(chunk.pixel(2).material, source);
            assert_eq!(chunk.pixel(10).material, if step == 2 { 7 } else { source });
        }
        assert!(world.map.remote(&world.chunk_storage, |_| true).is_none());
        assert!(world.outbound_model.updated_chunks().is_empty());
        assert!(world.inbound_model.updated_chunks().is_empty());
        assert_eq!(world.inbound_model.chunk(c).unwrap().pixel(0).material, 3);
        if outbound {
            assert_eq!(world.outbound_model.chunk(c).unwrap().pixel(0).material, 2);
        }
    }
}

#[test]
fn drill_rle_keeps_unseen_terrain_unknown_and_protected_cells_quiet() {
    let (_dir, mut world) = fixture();
    let c = ChunkCoord(0, 0);
    world.chunk_storage.remove(&c);
    world.map_credit(OmniPeerId(7), 99, 8);
    world.nice_terraforming = false;
    world.cut_through_world_line(11, 2, 20, 2, 1, 100);
    world.nice_terraforming = true;
    world.cut_through_world_circle(42, 31, 1, Some(7), 100);
    assert!(!world.chunk_storage.contains_key(&c));
    world.cut_through_world_circle(-S + 18, 0, 0, None, 100); // protected gas
    assert!(world.map.remote(&world.chunk_storage, |_| true).is_none());
    world.cut_through_world_circle(0, 0, 0, None, 100);
    let mut chunk = Chunk::default();
    world.chunk_storage[&c].apply_to_chunk(&mut chunk);
    assert_eq!(chunk.pixel(0).flags, PixelFlags::Normal);
    assert_eq!(chunk.pixel(1).flags, PixelFlags::Unknown);
    assert!(!world.is_storage_recent.contains(&c));
}
