use super::drill_tests::fixture;
use super::*;

const S: i32 = CHUNK_SIZE as i32;

#[test]
fn explosion_material_is_unused_only_at_zero_chance_including_delayed_chunk() {
    fn edge(material: u16, probability: u8, delayed: bool) -> (Chunk, Chunk) {
        let (_dir, mut world) = fixture();
        let left = ChunkCoord(0, 0);
        let right = ChunkCoord(1, 0);
        let unloaded = delayed.then(|| world.chunk_storage.remove(&right).unwrap());
        world.cut_through_world_explosion(vec![ExplosionData::new(
            S - 3,
            32,
            18,
            12,
            100_000,
            true,
            true,
            material,
            probability,
        )]);
        if let Some(data) = unloaded {
            assert!(world.has_pending_blast(right));
            world.chunk_storage.insert(right, data);
            world.cut_through_world_explosion_chunk(right);
        }
        let read = |coord| {
            let mut chunk = Chunk::default();
            world.chunk_storage[&coord].apply_to_chunk(&mut chunk);
            chunk
        };
        (read(left), read(right))
    }

    for delayed in [false, true] {
        let a = edge(0, 0, delayed);
        let b = edge(35, 0, delayed);
        let c = edge(35, 100, delayed);
        for (original, no_material, always) in [(&a.0, &b.0, &c.0), (&a.1, &b.1, &c.1)] {
            let mut filled = 0;
            for i in 0..CHUNK_SIZE * CHUNK_SIZE {
                let pixel = original.pixel(i);
                assert_eq!(no_material.pixel(i), pixel);
                if pixel.material == 0 {
                    filled += 1;
                    assert_eq!(always.pixel(i).material, 35);
                } else {
                    assert_eq!(always.pixel(i), pixel);
                }
            }
            assert!(filled > 10, "missing cut, delayed={delayed}");
        }
    }
}

fn loaded_volley(world: &mut WorldManager, radius: u64) {
    // 75 flushes, four overlapping projectiles each, including signed
    // coordinates and several crossings of storage boundaries.
    for step in 0..75i32 {
        let shots = (0..4)
            .map(|bolt| {
                let x = (step * 37 + bolt * 5).rem_euclid(320) - 160;
                let y = (step * 97 + bolt * 7).rem_euclid(320) - 160;
                ExplosionData::new(x, y, radius, 12, 100_000, true, true, 0, 0)
            })
            .collect();
        world.cut_through_world_explosion(shots);
    }
}

fn full_grid(world: &WorldManager) -> String {
    use ring::digest::{Context, SHA256};
    let mut digest = Context::new(&SHA256);
    for x in -2..2 {
        for y in -2..2 {
            let mut chunk = Chunk::default();
            world.chunk_storage[&ChunkCoord(x, y)].apply_to_chunk(&mut chunk);
            digest.update(&chunk.fingerprint().unwrap());
        }
    }
    digest
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
#[ignore = "timing only, run with RAYON_NUM_THREADS=1 and --release --nocapture"]
fn loaded_volley_timing() {
    // Frozen results from the unoptimized full-grid implementation.
    for (radius, expected) in [
        (
            8,
            "5cebae1fb914c20fb140ee8d5e68ec2ce552ab06ad8e33bfc59c94b2bec42710",
        ),
        (
            18,
            "37d5dc96c0c1f0cec85d64b2fc91be23740af57d65c8ea31aee1153f3e00bf5f",
        ),
        (
            48,
            "dfc653a026cbb33a19be65fe43da0cd6faa77fe976da43416ae1453e774c5f25",
        ),
    ] {
        for trial in 0..6 {
            let (_dir, mut world) = fixture();
            let start = Instant::now();
            loaded_volley(&mut world, radius);
            let elapsed = start.elapsed().as_micros();
            let hash = full_grid(&world);
            assert_eq!(expected, hash);
            println!("blast_radius={radius} n=300 trial={trial} us={elapsed} grid={hash}");
        }
    }
}

#[test]
fn small_blast_reaches_delayed_cardinal_edges_like_resident_terrain() {
    let mut failures = Vec::new();
    for radius in [6, 8, 18, 24, 48] {
        for (x, y, later) in [
            (S - 3, 32, ChunkCoord(1, 0)),
            (2, 32, ChunkCoord(-1, 0)),
            (33, S - 3, ChunkCoord(0, 1)),
            (33, 2, ChunkCoord(0, -1)),
        ] {
            let (_dir, mut world) = fixture();
            let saved = world.chunk_storage.clone();
            let shot = ExplosionData::new(x, y, radius, 12, 100_000, true, true, 0, 0);
            world.cut_through_world_explosion(vec![shot]);
            let mut expected = Chunk::default();
            world.chunk_storage[&later].apply_to_chunk(&mut expected);
            world.chunk_storage = saved;
            world.is_storage_recent.clear();
            let copy = world.chunk_storage.remove(&later).unwrap();
            world.cut_through_world_explosion(vec![shot]);
            let pending = world.has_pending_blast(later);
            world.chunk_storage.insert(later, copy);
            world.cut_through_world_explosion_chunk(later);
            let mut actual = Chunk::default();
            world.chunk_storage[&later].apply_to_chunk(&mut actual);
            let difference = (0..CHUNK_SIZE * CHUNK_SIZE)
                .filter(|&p| actual.pixel(p) != expected.pixel(p))
                .count();
            if !pending || difference > 0 {
                failures.push((radius, later, pending, difference));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "radius/chunk/queued/incorrect pixels: {failures:?}"
    );
}

fn compare_delayed(
    x: i32,
    y: i32,
    radius: u64,
    energy: u64,
    barrier: Option<i32>,
    later: &[ChunkCoord],
) -> Vec<(ChunkCoord, usize)> {
    let (_dir, mut world) = fixture();
    if let Some(ix) = barrier {
        world
            .materials
            .insert(77, (20, 200_000, CellType::Solid, 0));
        let coord = ChunkCoord(1, 0);
        let mut chunk = Chunk::default();
        world.chunk_storage[&coord].apply_to_chunk(&mut chunk);
        for row in 0..CHUNK_SIZE {
            chunk.set_pixel(
                row * CHUNK_SIZE + ix as usize,
                Pixel {
                    material: 77,
                    flags: PixelFlags::Normal,
                },
            );
        }
        world.chunk_storage.insert(coord, chunk.to_chunk_data());
    }
    let saved = world.chunk_storage.clone();
    let shot = ExplosionData::new(x, y, radius, 12, energy, true, true, 0, 0);
    // Independent Bresenham walker for the fully resident reference.
    world.nice_terraforming = false;
    world.cut_through_world_explosion(vec![shot]);
    world.nice_terraforming = true;
    let expected = std::mem::replace(&mut world.chunk_storage, saved);
    world.is_storage_recent.clear();
    let removed: Vec<_> = later
        .iter()
        .map(|coord| world.chunk_storage.remove(coord).unwrap())
        .collect();
    world.cut_through_world_explosion(vec![shot]);
    for (&coord, copy) in later.iter().zip(removed) {
        world.chunk_storage.insert(coord, copy);
        world.cut_through_world_explosion_chunk(coord);
    }
    let mut bad = Vec::new();
    for (&coord, data) in &expected {
        if data.runs == world.chunk_storage[&coord].runs {
            continue;
        }
        let mut got = Chunk::default();
        let mut want = Chunk::default();
        world.chunk_storage[&coord].apply_to_chunk(&mut got);
        data.apply_to_chunk(&mut want);
        let diff = (0..CHUNK_SIZE * CHUNK_SIZE)
            .filter(|&p| got.pixel(p) != want.pixel(p))
            .count();
        if diff > 0 {
            bad.push((coord, diff));
        }
    }
    bad
}

#[test]
fn short_blast_corners_and_unloaded_origin_match_resident_cells() {
    let mut failed = Vec::new();
    let a = ChunkCoord(1, 1);
    let b = ChunkCoord(0, 1);
    let c = ChunkCoord(1, 0);
    let origin = ChunkCoord(0, 0);
    for list in [
        &[a][..],
        &[b],
        &[c],
        &[a, b, c],
        &[c, b, a],
        &[origin],
        &[origin, c, b, a],
    ] {
        for r in [6, 18, 40] {
            let diff = compare_delayed(S - 4, S - 3, r, 100_000, None, list);
            if !diff.is_empty() {
                failed.push((list.to_vec(), r, diff));
            }
        }
    }
    assert!(failed.is_empty(), "corner failures: {failed:?}");
}

#[test]
fn delayed_blast_respects_real_durability_and_remaining_energy_at_a_wall() {
    let mut failed = Vec::new();
    for (barrier, energy) in [
        (Some(0), 100_000),
        (Some(1), 100_000),
        (Some(5), 100_000),
        (None, 2),
        (None, 4),
        (None, 7),
        (None, 16),
    ] {
        let diff = compare_delayed(S - 3, 32, 18, energy, barrier, &[ChunkCoord(1, 0)]);
        if !diff.is_empty() {
            failed.push((barrier, energy, diff));
        }
    }
    assert!(failed.is_empty(), "barrier failures: {failed:?}");
}

#[test]
fn returning_owner_receives_the_cut_once_after_an_authenticated_snapshot() {
    let (_dir, mut world) = fixture();
    let coord = ChunkCoord(1, 0);
    let owner = OmniPeerId(7);
    let saved = world.chunk_storage.remove(&coord).unwrap();
    world.authority_map.insert(coord, (owner, 7));
    world.cut_through_world_explosion(vec![ExplosionData::new(
        S - 3,
        32,
        8,
        12,
        100_000,
        true,
        true,
        0,
        0,
    )]);
    assert_eq!(world.partial.counts(), (1, 1));
    world.cut_through_world_explosion_chunk(coord);
    assert_eq!(world.partial.counts(), (1, 1));
    world.emit_got_authority(coord, owner, 7);
    assert!(matches!(world.get_emitted_msgs().as_slice(),
        [MessageRequest {msg:WorldNetMessage::GetChunk {chunk, priority:7}, ..}] if *chunk==coord
    ));
    let reply = |world_num| WorldNetMessage::UpdateStorage {
        chunk: coord,
        chunk_data: Some(saved.clone()),
        world_num,
        priority: Some(7),
    };
    world.handle_msg(OmniPeerId(8), reply(world.world_num));
    world.handle_msg(owner, reply(world.world_num + 1));
    assert_eq!(world.partial.counts(), (1, 1));
    assert!(!world.chunk_storage.contains_key(&coord));
    world.handle_msg(owner, reply(world.world_num));
    let out = world.get_emitted_msgs();
    let [
        MessageRequest {
            msg:
                WorldNetMessage::GotAuthority {
                    chunk_data: Some(payload),
                    ..
                },
            ..
        },
    ] = out.as_slice()
    else {
        panic!("missing cut in the owner's acknowledgement")
    };
    assert_ne!(saved.runs, payload.runs);
    assert_eq!(world.partial.counts(), (0, 0));
    world.handle_msg(owner, reply(world.world_num));
    world.cut_through_world_explosion_chunk(coord);
    assert!(world.get_emitted_msgs().is_empty());
    assert_eq!(payload.runs, world.chunk_storage[&coord].runs);
}

#[test]
fn unresolved_blast_does_not_repeat_a_resolved_pixel_or_leak_into_a_new_world() {
    let (_dir, mut world) = fixture();
    let left = ChunkCoord(0, 0);
    let right = ChunkCoord(1, 0);
    let saved = world.chunk_storage.remove(&right).unwrap();
    let shot = ExplosionData::new(S - 3, 32, 8, 12, 100_000, true, true, 0, 0);
    world.cut_through_world_explosion(vec![shot]);
    let center = 32 * CHUNK_SIZE + CHUNK_SIZE - 3;
    let mut chunk = Chunk::default();
    world.chunk_storage[&left].apply_to_chunk(&mut chunk);
    assert_eq!(chunk.pixel(center).material, 0);
    chunk.set_pixel(
        center,
        Pixel {
            material: 9,
            flags: PixelFlags::Normal,
        },
    );
    world.chunk_storage.insert(left, chunk.to_chunk_data());
    world.chunk_storage.insert(right, saved);
    world.cut_through_world_explosion_chunk(right);
    let mut after = Chunk::default();
    world.chunk_storage[&left].apply_to_chunk(&mut after);
    assert_eq!(after.pixel(center).material, 9);
    assert_eq!(world.partial.counts(), (0, 0));
    world.chunk_storage.remove(&right);
    world.cut_through_world_explosion(vec![shot; 80]);
    assert_eq!(world.partial.counts(), (1, 80));
    world.reset();
    assert_eq!(world.partial.counts(), (0, 0));
}

#[test]
fn wide_blast_crosses_positive_axis_and_respects_first_unbreakable_pixel() {
    let c = ChunkCoord(1, 0);
    let b = ChunkCoord(0, 0);
    let below = ChunkCoord(0, 1);
    let corner = ChunkCoord(1, 1);
    let mut failures = Vec::new();
    for (x, y, r, power, wall, order) in [
        (S - 26, 32, 150, 100_000, None, vec![c]),
        (S - 26, 32, 150, 100_000, Some(0), vec![c]),
        (S - 26, 32, 150, 100_000, Some(3), vec![c]),
        (S - 26, 32, 150, 29, None, vec![c]),
        (10, 12, 240, 100_000, None, vec![b, c, below, corner]),
        (10, 12, 240, 100_000, None, vec![corner, c, below, b]),
        (10, 12, 240, 180, Some(4), vec![below, c, corner, b]),
    ] {
        let diff = compare_delayed(x, y, r, power, wall, &order);
        if !diff.is_empty() {
            failures.push((order, r, power, wall, diff));
        }
    }
    assert!(failures.is_empty(), "wide blast mismatch {failures:?}");
}

#[test]
fn wide_blast_releases_completed_work_and_preserves_order() {
    let (_dir, mut world) = fixture();
    let c = ChunkCoord(1, 0);
    let old = world.chunk_storage.remove(&c).unwrap();
    let cast = |mat| ExplosionData::new(S - 26, 32, 150, 12, 100_000, true, true, mat, 100);
    world.cut_through_world_explosion(vec![cast(2), cast(3)]);
    assert!(world.has_pending_blast(c));
    let mut before = Chunk::default();
    old.apply_to_chunk(&mut before);
    world.chunk_storage.insert(c, old);
    world.cut_through_world_explosion_chunk(c);
    assert!(!world.has_pending_blast(c));
    assert_eq!(world.partial.counts(), (0, 0));
    let mut got = Chunk::default();
    world.chunk_storage[&c].apply_to_chunk(&mut got);
    for x in 0..80 {
        let px = 32 * CHUNK_SIZE + x;
        let expected = match before.pixel(px).material {
            5 => 5, // Gas must remain unchanged.
            1 => 3, // Both writes reach the dirt, the later cast wins.
            id => panic!("unexpected initial material {id}"),
        };
        assert_eq!(got.pixel(px).material, expected, "x={x}");
    }
}

#[test]
fn mixed_flushes_apply_in_order_and_sample_together_at_the_delayed_tile() {
    let c = ChunkCoord(1, 0);
    let at = 32 * CHUNK_SIZE + 2;
    for delayed in [false, true] {
        for split in [false, true] {
            for radii in [(8, 8), (8, 129), (129, 8), (129, 129)] {
                let (_dir, mut world) = fixture();
                // 129 from 125 still fits inside the fixture on every side.
                let saved = delayed.then(|| world.chunk_storage.remove(&c).unwrap());
                world.materials.insert(77, (99, 10_000, CellType::Solid, 0));
                let shot =
                    |r, mat| ExplosionData::new(S - 3, 32, r, 12, 100_000, true, true, mat, 100);
                if split {
                    world.cut_through_world_explosion(vec![shot(radii.0, 77)]);
                    world.cut_through_world_explosion(vec![shot(radii.1, 12)]);
                } else {
                    world.cut_through_world_explosion(vec![shot(radii.0, 77), shot(radii.1, 12)]);
                }
                if let Some(copy) = saved {
                    world.chunk_storage.insert(c, copy);
                    world.cut_through_world_explosion_chunk(c);
                }
                let mut got = Chunk::default();
                world.chunk_storage[&c].apply_to_chunk(&mut got);
                assert_eq!(
                    got.pixel(at).material,
                    if split { 77 } else { 12 },
                    "delayed={delayed} split={split} radii={radii:?}"
                );
                assert_eq!(world.partial.counts(), (0, 0));
            }
        }
    }
}

#[test]
fn huge_sparse_blast_waits_only_for_real_tiles_and_can_stop_at_origin() {
    let (_dir, mut world) = fixture();
    world.chunk_storage.clear();
    let center = ChunkCoord(0, 0);
    world.materials.insert(77, (99, 10_000, CellType::Solid, 0));
    // The full bounding rectangle contains over 244 million chunks.
    let shot = ExplosionData::new(40, 40, 1_000_000, 12, 999_999, true, true, 0, 0);
    world.cut_through_world_explosion(vec![shot]);
    assert!(world.has_pending_blast(center));
    assert!(world.has_pending_blast(ChunkCoord(-300, 700)));
    assert!(!world.has_pending_blast(ChunkCoord(7000, 7000)));
    assert_eq!(world.partial.counts(), (1, 1));
    let remote = ChunkCoord(10, 0);
    world.chunk_storage.insert(remote, ChunkData::new(1));
    world.cut_through_world_explosion_chunk(remote);
    assert!(!world.has_pending_blast(remote));
    world.chunk_storage.insert(center, ChunkData::new(77));
    world.cut_through_world_explosion_chunk(center);
    assert_eq!(world.partial.counts(), (0, 0));
    assert_eq!(world.chunk_storage[&center].runs, ChunkData::new(77).runs);
    assert_eq!(world.chunk_storage[&remote].runs, ChunkData::new(1).runs);
}

#[test]
fn small_blocked_rays_can_retire_before_unrelated_tiles_load() {
    let (_dir, mut world) = fixture();
    world.chunk_storage.clear();
    world.materials.insert(77, (99, 10_000, CellType::Solid, 0));
    let shot = ExplosionData::new(0, 0, 96, 12, 100, true, true, 0, 0);
    world.cut_through_world_explosion(vec![shot; 20]);
    assert_eq!(world.partial.counts(), (4, 20));
    let c = ChunkCoord(0, 0);
    world.chunk_storage.insert(c, ChunkData::new(77));
    world.cut_through_world_explosion_chunk(c);
    assert_eq!(world.partial.counts(), (0, 0));
}

#[test]
fn a_new_wall_at_an_earlier_sample_does_not_change_frozen_ray_costs() {
    let (_dir, mut world) = fixture();
    let center = ChunkCoord(0, 0);
    let target = ChunkCoord(1, 0);
    let saved = world.chunk_storage.remove(&center).unwrap();
    let ex = ExplosionData::new(85, 31, 166, 12, 500_000, true, true, 0, 0);
    world.cut_through_world_explosion(vec![ex]);
    // The target tile was present at cast time. The barrier has since
    // appeared and must survive the cut, but must not block an older shot.
    world.materials.insert(77, (99, 10_000, CellType::Solid, 0));
    let mut tile = Chunk::default();
    world.chunk_storage[&target].apply_to_chunk(&mut tile);
    for y in 0..CHUNK_SIZE {
        tile.set_pixel(
            y * CHUNK_SIZE + 2,
            Pixel {
                material: 77,
                flags: PixelFlags::Normal,
            },
        );
    }
    world.chunk_storage.insert(target, tile.to_chunk_data());
    world.chunk_storage.insert(center, saved);
    world.cut_through_world_explosion_chunk(center);
    let mut after = Chunk::default();
    world.chunk_storage[&target].apply_to_chunk(&mut after);
    assert_eq!(after.pixel(31 * CHUNK_SIZE + 2).material, 77);
    assert_eq!(after.pixel(31 * CHUNK_SIZE + 8).material, 0);
    assert_eq!(world.partial.counts(), (0, 0));
}

// High-volume differential check. Use a second walker without deferred
// terrain to establish the resident result, including unknown and gas pixels.
#[test]
#[ignore = "release stress, run explicitly with --release --ignored"]
fn streamed_grid_stress() {
    use rand::SeedableRng;
    use rand::seq::SliceRandom;
    let mut random = rand::rngs::StdRng::seed_from_u64(417_005);
    let (_dir, mut world) = fixture();
    world.materials.insert(77, (99, 50_000, CellType::Solid, 0));
    world.materials.insert(78, (2, 9, CellType::Solid, 0));
    let mut compared = 0;
    let mut cases = 0;
    for radius in [
        1u64, 5, 8, 18, 47, 63, 127, 128, 129, 150, 240, 380, 512, 1024,
    ] {
        let w = ((radius as i32 + 180) / S) + 1;
        let mut original = FxHashMap::default();
        for x in -w..w {
            for y in -w..w {
                let code = match (x * 29 + y * 17).rem_euclid(19) {
                    3 => 77,
                    9 => 78,
                    12 => 5,
                    _ => 1,
                };
                let data = if x == 0 || y == 0 {
                    let mut tile = Chunk::default();
                    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
                        let j = (i as i32 + x * 7 + y * 13).rem_euclid(541);
                        if j != 15 {
                            tile.set_pixel(
                                i,
                                Pixel {
                                    material: match j {
                                        1..=4 => 77,
                                        17..=37 => 78,
                                        38..=80 => 5,
                                        _ => code,
                                    },
                                    flags: PixelFlags::Fluid,
                                },
                            );
                        }
                    }
                    tile.to_chunk_data()
                } else {
                    ChunkData::new(code)
                };
                original.insert(ChunkCoord(x, y), data);
            }
        }
        let mut coords: Vec<_> = original.keys().copied().collect();
        coords.sort_by_key(|c| (c.0, c.1));
        for (x, y, fuel) in [
            (0, 0, 100_000),
            (-1, 37, 500),
            (S - 1, -S, 100_000),
            (9, 18, 0),
        ] {
            let shot = ExplosionData::new(x, y, radius, 12, fuel, true, true, 22, 100);
            world.chunk_storage = original.clone();
            world.is_storage_recent.clear();
            world.nice_terraforming = false;
            world.cut_through_world_explosion(vec![shot]);
            let expected = std::mem::take(&mut world.chunk_storage);
            world.nice_terraforming = true;
            for fraction in [0, 2, 7] {
                world.chunk_storage.clear();
                world.is_storage_recent.clear();
                coords.shuffle(&mut random);
                let first = coords.len() * fraction / 10;
                for c in &coords[..first] {
                    world.chunk_storage.insert(*c, original[c].clone());
                }
                world.cut_through_world_explosion(vec![shot]);
                for c in &coords[first..] {
                    world.chunk_storage.insert(*c, original[c].clone());
                    if world.has_pending_blast(*c) {
                        world.cut_through_world_explosion_chunk(*c);
                        world.cut_through_world_explosion_chunk(*c);
                    }
                }
                assert_eq!(
                    world.partial.counts(),
                    (0, 0),
                    "r={radius} x={x} y={y} initial={fraction}"
                );
                for (coord, chunk) in &expected {
                    assert!(
                        chunk.runs == world.chunk_storage[coord].runs,
                        "r={radius} x={x} y={y} initial={fraction} c={coord:?}"
                    );
                    compared += CHUNK_SIZE * CHUNK_SIZE;
                }
                cases += 1;
            }
        }
    }
    println!("seed=417005 compared_cases={cases} cells={compared}");
}

#[test]
#[ignore = "timing only, run with RAYON_NUM_THREADS=1 and --release --nocapture"]
fn late_volley_timing() {
    use rand::SeedableRng;
    use rand::seq::SliceRandom;
    use ring::digest::{Context, SHA256};
    let mut random = rand::rngs::StdRng::seed_from_u64(417_005);
    let dirt = ChunkData::new(1);
    let hard = ChunkData::new(2);
    let mut late = Vec::new();
    for x in -8..8 {
        for y in -8..8 {
            if !(-4..4).contains(&x) || !(-4..4).contains(&y) {
                let tile = if random.random_bool(0.2) {
                    &hard
                } else {
                    &dirt
                };
                late.push((ChunkCoord(x, y), tile));
            }
        }
    }
    late.shuffle(&mut random);
    let mut expected = None;
    for trial in 0..6 {
        let (_dir, mut world) = fixture();
        world.materials.insert(1, (6, 2000, CellType::Solid, 0));
        world
            .materials
            .insert(2, (14, 1_000_000, CellType::Solid, 0));
        for x in -4..4 {
            for y in -4..4 {
                world.chunk_storage.insert(ChunkCoord(x, y), hard.clone());
            }
        }
        let start = Instant::now();
        world.cut_through_world_explosion(vec![ExplosionData::new(
            0,
            0,
            1024,
            14,
            2_000_000_000,
            true,
            true,
            0,
            0,
        )]);
        let initial = start.elapsed().as_micros();
        let mut times = Vec::new();
        for &(c, tile) in &late {
            world.chunk_storage.insert(c, tile.clone());
            if world.has_pending_blast(c) {
                let t = Instant::now();
                world.cut_through_world_explosion_chunk(c);
                times.push(t.elapsed().as_micros());
            }
        }
        assert_eq!(world.partial.counts(), (0, 0));
        let mut digest = Context::new(&SHA256);
        for x in -8..8 {
            for y in -8..8 {
                let mut tile = Chunk::default();
                world.chunk_storage[&ChunkCoord(x, y)].apply_to_chunk(&mut tile);
                digest.update(&tile.fingerprint().unwrap());
            }
        }
        let hash = digest
            .finish()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        assert_eq!(expected.get_or_insert(hash.clone()), &hash);
        times.sort_unstable();
        let n = times.len();
        let total = times.iter().sum::<u128>();
        let p95 = times[(n * 95).div_ceil(100) - 1];
        let max = times[n - 1];
        println!(
            "late_radius=1024 n={n} trial={trial} initial={initial} total={total} p95={p95} max={max} grid={hash}"
        );
    }
}
