use super::*;
use WorldNetMessage as W;

const HERE: ChunkCoord = ChunkCoord(0, -1);
const HOST: OmniPeerId = OmniPeerId(0);
const GUEST: OmniPeerId = OmniPeerId(7);
const STRANGER: OmniPeerId = OmniPeerId(8);
const ROCK: Pixel = Pixel {
    material: 22,
    flags: PixelFlags::Fluid,
};
const AIR: Pixel = Pixel {
    material: 0,
    flags: PixelFlags::Normal,
};
const WATER: Pixel = Pixel {
    material: 5,
    flags: PixelFlags::Fluid,
};

fn terrain(hole: bool) -> ChunkData {
    let mut chunk = Chunk::default();
    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
        let p = match i {
            0..=23 if !hole => ROCK,
            24 if hole => WATER,
            25 if !hole => WATER,
            _ => AIR,
        };
        chunk.set_pixel(i, p);
    }
    chunk.to_chunk_data()
}

fn fixture(host: bool) -> (tempfile::TempDir, WorldManager) {
    let dir = tempfile::tempdir().unwrap();
    let mut w = WorldManager::new(
        host,
        if host { HOST } else { GUEST },
        SaveState::new(dir.path()),
    );
    w.allow_terrain_checks(true);
    w.materials
        .insert(22, (10, 100000, CellType::Liquid(LiquidType::Static), 0));
    w.materials
        .insert(5, (1, 1, CellType::Liquid(LiquidType::Liquid), 0));
    if host {
        w.authority_map.insert(HERE, (HOST, 1));
        w.chunk_state.insert(
            HERE,
            ChunkState::Authority {
                listeners: [GUEST].into_iter().collect(),
                priority: 1,
                new_authority: None,
                invited: false,
            },
        );
    } else {
        w.inbound_model.apply_chunk_data(HERE, &terrain(false));
        w.inbound_model.reset_change_tracking();
        w.chunk_state.insert(
            HERE,
            ChunkState::Listening {
                authority: HOST,
                priority: 1,
            },
        );
    }
    w.outbound_model.apply_chunk_data(HERE, &terrain(!host));
    w.outbound_model.reset_change_tracking();
    (dir, w)
}
fn observe(w: &mut WorldManager, now: Instant) {
    w.track_body(227, -79, now);
    w.terrain_sampled(HERE, 1, now);
}
fn ask(w: &mut WorldManager, now: Instant) -> u64 {
    for t in [
        now - TICK * 2,
        now - TICK * 2,
        now - TICK,
        now - Duration::from_millis(1),
    ] {
        observe(w, t);
        assert!(w.get_emitted_msgs().is_empty());
    }
    observe(w, now);
    let msgs = w.get_emitted_msgs();
    assert_eq!(msgs.len(), 1);
    let W::ProbeTerrain {
        chunk: HERE,
        ticket,
    } = msgs[0].msg
    else {
        panic!()
    };
    assert!(ticket != 0);
    ticket
}
fn sign(w: &WorldManager) -> [u8; 16] {
    w.inbound_model.chunk(HERE).unwrap().fingerprint().unwrap()
}

#[test]
fn fresh_owner_sample_and_final_local_read_repair_only_the_missing_static_cells() {
    let (_d, mut g) = fixture(false);
    let (_e, mut h) = fixture(true);
    let now = Instant::now();
    let ticket = ask(&mut g, now);
    h.handle_msg(
        GUEST,
        W::ProbeTerrain {
            chunk: HERE,
            ticket,
        },
    );
    assert_eq!(h.next_sample(now).as_deref(), Some("0:-1:0"));
    assert!(
        h.get_emitted_msgs().is_empty(),
        "did not re-read the owner's game"
    );
    let mut game = WorldModel::default();
    game.apply_chunk_data(HERE, &terrain(false));
    h.read_area(&game.get_all_noita_updates()[0]);
    h.read_end(b"\x011:-1:1:-1:0:0");
    let mut outgoing = h.get_emitted_msgs();
    assert_eq!(outgoing.len(), 1);
    assert!(matches!(outgoing[0].msg,W::ConfirmTerrain{chunk:HERE,ticket:t,..} if ticket==t));
    g.handle_msg(HOST, outgoing.pop().unwrap().msg);
    assert!(g.get_noita_updates().is_empty());
    g.checks.poll(&mut g.early_samples, now + TICK);
    assert_eq!(g.next_sample(now + TICK).as_deref(), Some("0:-1:0"));
    observe(&mut g, now + TICK);
    let updates = g.get_noita_updates();
    assert_eq!(updates.len(), 1);
    let area = NoitaWorldUpdate::load(&updates[0]).unwrap();
    let pixels = area
        .runs
        .iter()
        .flat_map(|r| std::iter::repeat_n(r.data.material, r.length as usize))
        .collect::<Vec<_>>();
    assert_eq!(pixels.len(), CHUNK_SIZE * CHUNK_SIZE);
    assert!(pixels[..24].iter().all(|m| *m == ROCK.material));
    assert!(
        pixels[24..].iter().all(|m| *m == u16::MAX),
        "must not disturb water or unrelated changes"
    );
    // A replay and a hole which survived the local write cannot start a loop.
    g.confirm_terrain(HERE, HOST, ticket, sign(&g), now + TICK * 2);
    for step in 1..13 {
        observe(&mut g, now + TICK * step);
        assert!(g.get_noita_updates().is_empty() && g.get_emitted_msgs().is_empty());
    }
}

#[test]
fn owner_emits_new_deltas_before_the_fingerprint_and_declines_partial_or_unknown_reads() {
    let (_e, mut h) = fixture(true);
    let now = Instant::now();
    h.request_terrain_check(HERE, GUEST, 1, now);
    // Empty metadata is not evidence that the game sampled the chunk.
    h.read_end(b"\x011:-1:1:-1:0:0");
    assert!(h.get_emitted_msgs().is_empty());
    let mut game = WorldModel::default();
    game.apply_chunk_data(HERE, &terrain(true));
    h.read_area(&game.get_all_noita_updates()[0]);
    h.read_end(b"\x011:-1:1:-1:0:0");
    let out = h.get_emitted_msgs();
    assert_eq!(out.len(), 2);
    assert!(matches!(out[0].msg, W::ChunkPacket { .. }));
    let W::ConfirmTerrain { digest, .. } = out[1].msg else {
        panic!()
    };
    assert_eq!(Some(digest), game.chunk(HERE).unwrap().fingerprint());
    assert_eq!(Chunk::default().fingerprint(), None);
    let mut incomplete = Chunk::default();
    incomplete.set_pixel(0, ROCK);
    assert_eq!(incomplete.fingerprint(), None);
}

#[test]
fn stale_missing_replayed_or_wrong_peer_receipts_are_inert() {
    for case in 0..10 {
        let (_d, mut g) = fixture(false);
        let now = Instant::now();
        let id = ask(&mut g, now);
        let mut digest = sign(&g);
        let mut source = HOST;
        let mut ticket = id;
        let mut t = now;
        match case {
            0 => source = STRANGER,
            1 => ticket += 1,
            2 => digest[0] ^= 1,
            3 => t += MAX_WAIT,
            4 => g.allow_terrain_checks(false),
            5 => g.checks.disconnected(HOST),
            6 => {
                g.is_storage_recent.insert(HERE);
            }
            7 => {
                g.chunk_state.insert(
                    HERE,
                    ChunkState::Listening {
                        authority: STRANGER,
                        priority: 1,
                    },
                );
            }
            8 => {
                g.pending_authority_transfers.insert(HERE, HOST);
            }
            _ => g.checks.forget(HERE),
        }
        g.confirm_terrain(HERE, source, ticket, digest, t);
        observe(&mut g, t + TICK);
        assert!(g.get_noita_updates().is_empty(), "case {case}");
    }
}

#[test]
fn material_rules_body_proximity_and_causes_of_recent_change_stop_a_confirmed_write() {
    for case in 0..8 {
        let (_d, mut g) = fixture(false);
        let now = Instant::now();
        let ticket = ask(&mut g, now);
        g.confirm_terrain(HERE, HOST, ticket, sign(&g), now);
        g.track_body(227, -79, now);
        let mut t = now + TICK;
        match case {
            0 => g.track_body(17, -120, now),
            1 => t += Duration::from_secs(2),
            2 => {
                g.materials.remove(&22);
            }
            3 => {
                g.materials
                    .insert(22, (0, 1, CellType::Liquid(LiquidType::Sand), 0));
            }
            4 => g.is_notplayer = true,
            5 => g.outbound_model.apply_chunk_data(HERE, &terrain(false)),
            6 => {
                let mut other = Chunk::default();
                terrain(false).apply_to_chunk(&mut other);
                other.set_pixel(400, WATER);
                g.inbound_model
                    .apply_chunk_data(HERE, &other.to_chunk_data());
                g.inbound_model.reset_change_tracking();
            }
            _ => g.allow_terrain_checks(false),
        }
        g.terrain_sampled(HERE, 1, t);
        assert!(g.get_noita_updates().is_empty(), "case {case}");
    }
}

#[test]
fn owner_only_prompts_once_for_current_subscribers_under_load() {
    let (_e, mut h) = fixture(true);
    let now = Instant::now();
    for source in [HOST, STRANGER] {
        h.request_terrain_check(HERE, source, 1, now);
        assert!(h.next_sample(now).is_none());
    }
    for i in 1..900 {
        h.request_terrain_check(HERE, GUEST, i, now);
    }
    assert_eq!(h.checks.responding.len(), 1);
    assert_eq!(h.next_sample(now).as_deref(), Some("0:-1:0"));
    assert!(h.next_sample(now + TICK).is_none());
    h.handle_msg(GUEST, W::ListenStopRequest { chunk: HERE });
    h.terrain_sampled(HERE, 1, now + TICK);
    assert!(h.get_emitted_msgs().is_empty());
    assert!(h.checks.responding.is_empty());
    for x in 0..100 {
        let chunk = ChunkCoord(x, 0);
        let peer = OmniPeerId(7 + x as u64);
        h.chunk_state.insert(
            chunk,
            ChunkState::Authority {
                listeners: [peer].into_iter().collect(),
                priority: 1,
                new_authority: None,
                invited: false,
            },
        );
        h.authority_map.insert(chunk, (HOST, 1));
        h.request_terrain_check(chunk, peer, 1, now + TICK * x as u32);
    }
    assert_eq!(h.checks.responding.len(), LIMIT);
    h.checks.poll(&mut h.early_samples, now + TICK * 110);
    assert!(h.checks.responding.is_empty());
    assert!(h.next_sample(now + TICK * 110).is_none());
}

#[test]
fn persistent_drill_scar_spanning_two_chunks_is_certified_one_chunk_at_a_time() {
    // Missing rock in columns x=120..131, low bit y=-114. These are the
    // final two masks observed in the 23-card seam run. Model gaps as air.
    let owner = [11u8, 27, 63, 63, 63, 63, 63, 31, 63, 15, 11, 0];
    let local = [11u8, 63, 127, 63, 255, 63, 255, 255, 255, 255, 127, 34];
    let sample = |chunk: ChunkCoord, cuts: &[u8; 12]| {
        let mut data = Chunk::default();
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            let x = chunk.0 as usize * CHUNK_SIZE + i % CHUNK_SIZE;
            let y = i / CHUNK_SIZE;
            let solid = (104..152).contains(&x)
                && (14..32).contains(&y)
                && (!(120..132).contains(&x) || y >= 22 || cuts[x - 120] & (1 << (y - 14)) == 0);
            data.set_pixel(i, if solid { ROCK } else { AIR });
        }
        data
    };
    let (_d, mut g) = fixture(false);
    let right = ChunkCoord(1, -1);
    let now = Instant::now();
    for (chunk, priority) in [(HERE, 1), (right, 0)] {
        g.chunk_state.insert(
            chunk,
            ChunkState::Listening {
                authority: HOST,
                priority,
            },
        );
        g.inbound_model
            .apply_chunk_data(chunk, &sample(chunk, &owner).to_chunk_data());
        g.outbound_model
            .apply_chunk_data(chunk, &sample(chunk, &local).to_chunk_data());
    }
    g.inbound_model.reset_change_tracking();
    for step in 0..3 {
        let t = now + TICK * step;
        observe(&mut g, t);
        g.terrain_sampled(right, 0, t);
        assert!(g.get_emitted_msgs().is_empty());
    }
    for (chunk, priority, step, count) in [(HERE, 1, 3, 10), (right, 0, 4, 12)] {
        let t = now + TICK * step;
        g.track_body(227, -78, t);
        g.terrain_sampled(chunk, priority, t);
        if chunk == HERE {
            g.terrain_sampled(right, 0, t); // global control interval still applies
        }
        let probes = g.get_emitted_msgs();
        assert_eq!(probes.len(), 1);
        let W::ProbeTerrain {
            chunk: requested,
            ticket,
        } = probes[0].msg
        else {
            panic!()
        };
        assert_eq!(requested, chunk);
        let authoritative = sample(chunk, &owner);
        let digest = authoritative.fingerprint().unwrap();
        g.confirm_terrain(chunk, STRANGER, ticket, digest, t);
        g.terrain_sampled(chunk, priority, t);
        assert!(g.get_noita_updates().is_empty());
        g.confirm_terrain(chunk, HOST, ticket, digest, t);
        assert!(g.get_noita_updates().is_empty());
        g.terrain_sampled(chunk, priority, t + Duration::from_millis(1));
        let updates = g.get_noita_updates();
        assert_eq!(updates.len(), 1);
        let update = NoitaWorldUpdate::load(&updates[0]).unwrap();
        assert_eq!((update.header.x, update.header.y), (chunk.0 * 128, -128));
        let original = sample(chunk, &local);
        let mut changed = 0;
        for (i, p) in update
            .runs
            .iter()
            .flat_map(|r| std::iter::repeat_n(r.data, r.length as usize))
            .enumerate()
        {
            if authoritative.pixel(i) == original.pixel(i) {
                assert_eq!(p.material, u16::MAX);
            } else {
                assert_eq!(p, ROCK.to_raw());
                changed += 1;
            }
        }
        assert_eq!(changed, count);
    }
}

#[test]
fn pinhole_must_stay_at_the_same_cell_and_still_be_air_after_confirmation() {
    let (_d, mut g) = fixture(false);
    let now = Instant::now();
    // Keep a water cell in local solid terrain throughout the observations.
    let mut local = Chunk::default();
    terrain(false).apply_to_chunk(&mut local);
    local.set_pixel(0, AIR);
    local.set_pixel(1, WATER);
    g.outbound_model
        .apply_chunk_data(HERE, &local.to_chunk_data());
    for step in 0..3 {
        observe(&mut g, now + TICK * step);
    }
    local.set_pixel(0, ROCK);
    local.set_pixel(2, AIR);
    g.outbound_model
        .apply_chunk_data(HERE, &local.to_chunk_data());
    for step in 3..6 {
        observe(&mut g, now + TICK * step);
    }
    assert!(g.get_emitted_msgs().is_empty());
    let t = now + TICK * 6;
    observe(&mut g, t);
    let probes = g.get_emitted_msgs();
    assert_eq!(probes.len(), 1);
    let W::ProbeTerrain { ticket, .. } = probes[0].msg else {
        panic!()
    };
    g.confirm_terrain(HERE, HOST, ticket, sign(&g), t);
    local.set_pixel(2, WATER);
    g.outbound_model
        .apply_chunk_data(HERE, &local.to_chunk_data());
    observe(&mut g, t + TICK);
    assert!(g.get_noita_updates().is_empty());
    assert!(g.checks.candidates.is_empty());

    local.set_pixel(2, AIR);
    g.outbound_model
        .apply_chunk_data(HERE, &local.to_chunk_data());
    for step in 2..8 {
        let at = t + TICK * step;
        g.track_body(34, -128, at); // exactly 32 pixels away from the pinhole
        g.terrain_sampled(HERE, 1, at);
    }
    assert!(g.checks.candidates.is_empty() && g.get_emitted_msgs().is_empty());
}

#[test]
fn no_requests_for_identical_or_remote_cells_or_holes_outside_the_budget() {
    let (_d, mut g) = fixture(false);
    let now = Instant::now();
    g.track_body(227, -79, now);
    for count in [
        0,
        1,
        REGULAR_CELLS - 1,
        REGULAR_CELLS,
        MAX_CELLS,
        MAX_CELLS + 1,
        MAX_CELLS + 2,
    ] {
        let mut chunk = Chunk::default();
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            chunk.set_pixel(i, if i < count { ROCK } else { AIR });
        }
        g.outbound_model.apply_chunk_data(HERE, &terrain(true));
        g.inbound_model
            .apply_chunk_data(HERE, &chunk.to_chunk_data());
        let present = g.missing(HERE, now);
        // Pixel 24 in the local sample contains water and must be excluded.
        let adjusted = count - usize::from(count > 24);
        assert_eq!(
            present.map(|(m, _)| m.len()),
            (1..=MAX_CELLS).contains(&adjusted).then_some(adjusted)
        );
        g.outbound_model
            .apply_chunk_data(HERE, &chunk.to_chunk_data());
        assert!(g.missing(HERE, now).is_none());
    }
    g.outbound_model.apply_chunk_data(HERE, &terrain(true));
    g.track_body(-700, -79, now);
    assert!(g.missing(HERE, now).is_none());
    assert!(
        !W::ProbeTerrain {
            chunk: HERE,
            ticket: 0
        }
        .valid()
    );
    assert!(
        !W::ConfirmTerrain {
            chunk: ChunkCoord(i32::MAX, 0),
            ticket: 1,
            digest: [0; 16]
        }
        .valid()
    );
}

#[test]
fn detach_and_world_reset_never_reuse_the_ticket() {
    let (_d, mut g) = fixture(false);
    let now = Instant::now();
    let ticket = ask(&mut g, now);
    g.game_closed();
    assert!(g.checks.candidates.is_empty());
    assert!(g.checks.position.is_none());
    assert_eq!(g.checks.last_ticket, ticket);
    g.reset_for_run(7);
    assert_eq!(g.checks.last_ticket, ticket);
    assert!(g.next_sample(now + TICK).is_none());
}

#[test]
fn pending_check_is_not_inherited_by_the_next_owner() {
    let (_d, mut g) = fixture(false);
    let now = Instant::now();
    let t = ask(&mut g, now);
    g.owner_changed(HERE, HOST, STRANGER);
    assert!(!g.checks.candidates.contains_key(&HERE));
    g.confirm_terrain(HERE, HOST, t, sign(&g), now);
    assert!(g.get_noita_updates().is_empty());
    let (_e, mut h) = fixture(true);
    h.request_terrain_check(HERE, GUEST, t, now);
    assert!(h.checks.responding.contains_key(&HERE));
    h.begin_handoff(HERE, HOST, GUEST, 0);
    assert!(h.checks.responding.is_empty());
}

#[test]
fn quiet_and_moving_terrain_check_perf() {
    use std::hint::black_box;
    // Time only the additional listener-side check, on full, previously
    // observed planes. No network or terrain writes are expected here.
    let (_d, mut g) = fixture(false);
    let mut terrain = Chunk::default();
    let now = Instant::now();
    const N: usize = 8192;
    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
        terrain.set_pixel(i, if i % 3 == 0 { AIR } else { ROCK });
    }
    g.inbound_model
        .apply_chunk_data(HERE, &terrain.to_chunk_data());
    g.outbound_model
        .apply_chunk_data(HERE, &terrain.to_chunk_data());
    g.inbound_model.reset_change_tracking();
    for variant in ["same", "fluid"] {
        if variant == "fluid" {
            for i in (0..CHUNK_SIZE * CHUNK_SIZE).step_by(9) {
                terrain.set_pixel(i, WATER);
            }
            g.inbound_model
                .apply_chunk_data(HERE, &terrain.to_chunk_data());
            g.inbound_model.reset_change_tracking();
        }
        let start = Instant::now();
        for _ in 0..N {
            observe(black_box(&mut g), now);
        }
        let elapsed = start.elapsed();
        println!(
            "terrain {variant}: {N} observations, {elapsed:?}, {} ns/sample",
            elapsed.as_nanos() / N as u128
        );
        assert!(g.checks.candidates.is_empty());
        assert!(g.get_emitted_msgs().is_empty() && g.get_noita_updates().is_empty());
    }
}

mod cuts;

#[test]
#[ignore = "release proxy benchmark, separate from gameplay"]
fn missing_cells_timing() {
    use std::hint::black_box;

    let (_dir, mut world) = fixture(false);
    let now = Instant::now();
    world.track_body(227, -79, now);
    world
        .materials
        .insert(1, (1, 1, CellType::Liquid(LiquidType::Sand), 0));
    let names = format!("3:air4:moss{}11:rock_static", "1:x".repeat(20));
    world.material_order(names.as_bytes());
    assert!(world.surface_types().is_some());
    const N: usize = 2048;
    for (name, stride, fluid, expected) in [
        ("same", 0, false, 0),
        ("last", 16384, false, 1),
        ("pinholes", 128, false, 128),
        ("pockets", 15, false, 1092),
        ("limit", 4, false, 4096),
        ("overflow", 1, false, 0),
        ("mist", 257, true, 0),
        ("water", 9, true, 0),
        ("flood", 1, true, 0),
    ] {
        let mut local = Chunk::default();
        let mut owner = Chunk::default();
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            let damaged = stride != 0 && (i + 1) % stride == 0;
            let block = if i % 3 == 0 { AIR } else { ROCK };
            local.set_pixel(i, if damaged { AIR } else { block });
            owner.set_pixel(
                i,
                if damaged {
                    if fluid { WATER } else { ROCK }
                } else {
                    block
                },
            );
        }
        world
            .inbound_model
            .apply_chunk_data(HERE, &owner.to_chunk_data());
        world
            .outbound_model
            .apply_chunk_data(HERE, &local.to_chunk_data());
        world.inbound_model.reset_change_tracking();
        world.outbound_model.reset_change_tracking();
        world.observe_view(HERE, HOST, now);
        let reference = world.missing(HERE, now);
        let mask = reference
            .as_ref()
            .map(|(cells, moss)| {
                assert!(!moss);
                cells.as_slice()
            })
            .unwrap_or_default();
        assert_eq!(mask.len(), expected, "{name}");
        let mut sum = 0u64;
        for (j, &(at, pixel)) in mask.iter().enumerate() {
            assert_eq!(usize::from(at) + 1, (j + 1) * stride);
            assert_eq!(pixel, ROCK.to_compact());
            sum = sum.wrapping_mul(65599).wrapping_add(u64::from(at));
        }
        let start = Instant::now();
        for _ in 0..N {
            let found = black_box(&world).missing(HERE, now);
            black_box(found);
        }
        println!(
            "input profile={name} count={N} changed={expected} sum={sum} ns={}",
            start.elapsed().as_nanos()
        );
    }
}

#[test]
fn classification_uses_exact_pixels_within_one_scan_and_tracks_material_changes() {
    let (_dir, mut world) = fixture(false);
    let now = Instant::now();
    world.track_body(227, -79, now);
    let mut local = Chunk::default();
    let mut owner = Chunk::default();
    let mut expected = Vec::new();
    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
        let p = match i % 16 {
            0 | 1 | 15 => ROCK,
            2 | 4 => Pixel {
                flags: PixelFlags::Normal,
                ..ROCK
            },
            3 | 5 => WATER,
            6 => Pixel::default(),
            _ => AIR,
        };
        if p == ROCK {
            expected.push((i as u16, ROCK.to_compact()));
        }
        local.set_pixel(i, AIR);
        owner.set_pixel(i, p);
    }
    // Unknown runs deliberately leave old cells in place. Start with an
    // empty model so the fixture's previous rocks cannot fill offsets 6/22.
    world.inbound_model.forget_chunk(HERE);
    world
        .inbound_model
        .apply_chunk_data(HERE, &owner.to_chunk_data());
    world
        .outbound_model
        .apply_chunk_data(HERE, &local.to_chunk_data());
    world.inbound_model.reset_change_tracking();
    world.outbound_model.reset_change_tracking();
    world.observe_view(HERE, HOST, now);
    let compare = |world: &WorldManager| {
        let (actual, moss) = world.missing(HERE, now).unwrap();
        assert!(!moss);
        assert_eq!(actual.len(), expected.len());
        for (got, want) in actual.iter().zip(&expected) {
            assert_eq!(got, want);
        }
    };
    compare(&world);

    // No remembered type across samples or an invisible change to the player guard.
    let rock = world.materials.remove(&22).unwrap();
    assert!(world.missing(HERE, now).is_none());
    world.materials.insert(22, rock);
    compare(&world);
    world.track_body(126, -128, now);
    assert!(world.missing(HERE, now).is_none());
}
