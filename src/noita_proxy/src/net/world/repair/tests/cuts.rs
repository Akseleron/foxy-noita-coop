use super::*;

// Last cell of the actual seam failure. Both masks in this column were
// contiguous. Owner 262016, guest 262080: only (128, -108) differs.
const EDGE: ChunkCoord = ChunkCoord(1, -1);
const CELL: usize = 20 * CHUNK_SIZE;

fn grid(at: Pixel, next: Pixel) -> ChunkData {
    let mut data = Chunk::default();
    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
        let p = if i == CELL {
            at
        } else if i == CELL + 1 {
            next
        } else if (21..32).contains(&(i / CHUNK_SIZE)) && i % CHUNK_SIZE < 24 {
            ROCK
        } else {
            AIR
        };
        data.set_pixel(i, p);
    }
    data.to_chunk_data()
}

fn setup(w: &mut WorldManager, owner: Pixel, local: Pixel) {
    w.chunk_state.insert(
        EDGE,
        ChunkState::Listening {
            authority: HOST,
            priority: 0,
        },
    );
    w.inbound_model.apply_chunk_data(EDGE, &grid(owner, ROCK));
    w.outbound_model.apply_chunk_data(EDGE, &grid(local, ROCK));
    w.inbound_model.reset_change_tracking();
    w.outbound_model.reset_change_tracking();
}

fn sample(w: &mut WorldManager, now: Instant) {
    w.track_body(227, -79, now);
    w.terrain_sampled(EDGE, 0, now);
}

fn cut(w: &mut WorldManager, batched: bool, peer: OmniPeerId, index: usize) {
    let delta = ChunkDelta::sparse_fixture(EDGE, index, 0);
    w.handle_msg(
        peer,
        if batched {
            W::ChunkPacket {
                chunkpacket: vec![(delta, 0)],
            }
        } else {
            W::ListenUpdate {
                delta,
                priority: 0,
                take_auth: false,
            }
        },
    );
}

fn writes(w: &mut WorldManager) -> Vec<(usize, Pixel)> {
    let packets = w.get_noita_updates();
    if packets.is_empty() {
        return Vec::new();
    }
    assert_eq!(packets.len(), 1);
    let area = NoitaWorldUpdate::load(&packets[0]).unwrap();
    assert_eq!((area.header.x, area.header.y), (128, -128));
    area.runs
        .iter()
        .flat_map(|run| std::iter::repeat_n(run.data, run.length as usize))
        .enumerate()
        .filter(|(_, r)| r.material != u16::MAX)
        .map(|(i, r)| {
            (
                i,
                Pixel {
                    material: r.material,
                    flags: if r.flags == 0 {
                        PixelFlags::Normal
                    } else {
                        PixelFlags::Fluid
                    },
                },
            )
        })
        .collect()
}

fn request(w: &mut WorldManager, now: Instant) -> u64 {
    for step in 0..3 {
        sample(w, now + TICK * step);
        assert!(w.get_emitted_msgs().is_empty());
    }
    sample(w, now + TICK * 3);
    let msgs = w.get_emitted_msgs();
    assert_eq!(
        msgs.len(),
        1,
        "a lost owner write needs a targeted confirmation"
    );
    let W::ProbeTerrain {
        chunk: EDGE,
        ticket,
    } = msgs[0].msg
    else {
        panic!()
    };
    ticket
}

fn no_retry(w: &mut WorldManager, now: Instant) {
    for step in 0..7 {
        sample(w, now + TICK * step);
        assert!(w.get_emitted_msgs().is_empty());
        assert!(writes(w).is_empty());
    }
}

fn digest(w: &WorldManager) -> [u8; 16] {
    w.inbound_model.chunk(EDGE).unwrap().fingerprint().unwrap()
}

#[test]
fn retry_exactly_the_omitted_air_once_with_fresh_proof_and_a_last_game_read() {
    for batched in [true, false] {
        let (_dir, mut w) = fixture(false);
        setup(&mut w, ROCK, ROCK);
        sample(&mut w, Instant::now());
        cut(&mut w, batched, HOST, CELL);
        cut(&mut w, batched, HOST, CELL + 1);
        assert_eq!(writes(&mut w), [(CELL, AIR), (CELL + 1, AIR)]);
        // The guest kept one static pixel, but the next removal succeeded.
        w.outbound_model.apply_chunk_data(EDGE, &grid(ROCK, AIR));
        let now = Instant::now();
        sample(&mut w, now);
        // New local stone directly beside the old stone must survive.
        w.outbound_model.apply_chunk_data(EDGE, &grid(ROCK, ROCK));
        let ticket = request(&mut w, now + Duration::from_millis(10));
        let t = now + TICK * 4;
        w.confirm_terrain(EDGE, STRANGER, ticket, digest(&w), t);
        sample(&mut w, t);
        assert!(writes(&mut w).is_empty());
        w.confirm_terrain(EDGE, HOST, ticket, digest(&w), t);
        assert!(writes(&mut w).is_empty());
        sample(&mut w, t);
        assert_eq!(writes(&mut w), [(CELL, AIR)]);
        w.confirm_terrain(EDGE, HOST, ticket, digest(&w), t);
        no_retry(&mut w, t + COOLDOWN);
    }
}

#[test]
fn air_alone_in_a_snapshot_or_repeated_delta_never_authorizes_a_removal() {
    for (old, local) in [
        (AIR, ROCK),
        (Pixel::default(), ROCK),
        (WATER, WATER),
        (ROCK, WATER),
        (
            ROCK,
            Pixel {
                material: 22,
                flags: PixelFlags::Normal,
            },
        ),
        (
            Pixel {
                material: 71,
                flags: PixelFlags::Fluid,
            },
            Pixel {
                material: 71,
                flags: PixelFlags::Fluid,
            },
        ),
    ] {
        let (_dir, mut w) = fixture(false);
        setup(&mut w, old, local);
        sample(&mut w, Instant::now());
        cut(&mut w, true, HOST, CELL);
        assert_eq!(writes(&mut w), [(CELL, AIR)]);
        no_retry(&mut w, Instant::now());
    }
    let (_dir, mut w) = fixture(false);
    setup(&mut w, ROCK, ROCK);
    sample(&mut w, Instant::now());
    cut(&mut w, true, STRANGER, CELL);
    no_retry(&mut w, Instant::now());
}

#[test]
fn incomplete_or_interrupted_observation_chains_cannot_erase_guest_work() {
    for case in 0..11 {
        let (_dir, mut w) = fixture(false);
        setup(&mut w, ROCK, ROCK);
        let before = Instant::now();
        if case != 0 {
            sample(
                &mut w,
                if case == 1 {
                    before - Duration::from_secs(8)
                } else {
                    before
                },
            );
        }
        cut(&mut w, false, HOST, CELL);
        assert_eq!(writes(&mut w), [(CELL, AIR)]);
        let mut now = Instant::now();
        match case {
            0 | 1 => {}
            2 => w.clear_sampling(),
            3 => w.checks.disconnected(HOST),
            4 => w.checks.forget(EDGE),
            5 => {
                w.allow_terrain_checks(false);
                w.allow_terrain_checks(true);
            }
            6 => {
                w.terrain_sampled(EDGE, 3, now);
            }
            7 => {
                w.outbound_model.apply_chunk_data(EDGE, &grid(AIR, ROCK));
                sample(&mut w, now);
                w.outbound_model.apply_chunk_data(EDGE, &grid(ROCK, ROCK));
            }
            8 => {
                // Both changes arrive as partial local samples in one End.
                for pixel in [AIR, ROCK] {
                    let mut r = world_model::encoding::PixelRunner::new();
                    r.put_pixel(pixel.to_raw());
                    w.read_area(&r.into_noita_update(128, -108, 0, 0).save());
                }
                w.read_end(b"\x001:-1:1:-1:0:0");
                w.get_emitted_msgs();
            }
            9 => {
                // A duplicate explicit delta must never renew old evidence.
                cut(&mut w, true, HOST, CELL);
                assert_eq!(writes(&mut w), [(CELL, AIR)]);
                now += Duration::from_secs(14);
            }
            10 => {
                w.track_body(128, -108, now);
                w.terrain_sampled(EDGE, 0, now);
            }
            _ => unreachable!(),
        }
        no_retry(&mut w, now);
    }
}

#[test]
fn confirmation_rechecks_material_owner_fingerprint_and_body_before_retry() {
    for case in 0..6 {
        let (_dir, mut w) = fixture(false);
        setup(&mut w, ROCK, ROCK);
        sample(&mut w, Instant::now());
        cut(&mut w, false, HOST, CELL);
        assert_eq!(writes(&mut w), [(CELL, AIR)]);
        let now = Instant::now();
        let ticket = request(&mut w, now);
        let t = now + TICK * 4;
        let mut proof = digest(&w);
        if case == 0 {
            proof[0] ^= 1;
        }
        w.confirm_terrain(EDGE, HOST, ticket, proof, t);
        match case {
            0 => {}
            1 => {
                w.materials.remove(&22);
            }
            2 => {
                w.outbound_model.apply_chunk_data(EDGE, &grid(WATER, ROCK));
            }
            3 => {
                w.track_body(135, -110, t);
            }
            4 => {
                w.chunk_state.insert(
                    EDGE,
                    ChunkState::Listening {
                        authority: STRANGER,
                        priority: 0,
                    },
                );
            }
            5 => {
                cut(&mut w, false, HOST, CELL + 1);
                assert_eq!(writes(&mut w), [(CELL + 1, AIR)]);
            }
            _ => unreachable!(),
        }
        w.terrain_sampled(EDGE, 0, t);
        assert!(writes(&mut w).is_empty());
    }
}

mod moss;
