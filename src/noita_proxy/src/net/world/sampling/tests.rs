use super::*;
use WorldNetMessage as W;
use world_model::encoding::{Header, PixelRun, RawPixel};

const CELL: ChunkCoord = ChunkCoord(0, -1);
const HOST: OmniPeerId = OmniPeerId(0);
const GUEST: OmniPeerId = OmniPeerId(7);
fn fixture(host: bool) -> (tempfile::TempDir, WorldManager) {
    let dir = tempfile::tempdir().unwrap();
    let world = WorldManager::new(
        host,
        if host { HOST } else { GUEST },
        SaveState::new(dir.path()),
    );
    (dir, world)
}
fn area(material: u16) -> NoitaWorldUpdate {
    NoitaWorldUpdate {
        header: Header {
            x: 0,
            y: -128,
            w: 127,
            h: 127,
            run_count: 1,
        },
        runs: vec![PixelRun {
            length: 128 * 128,
            data: RawPixel { material, flags: 1 },
        }],
    }
}
fn sample(world: &mut WorldManager, priority: u8) {
    world.add_update(area(8));
    world.add_end(priority, &[1, -1, 1, -1, 0, 0]);
    world.update();
}
fn forward(from: &mut WorldManager, to: &mut WorldManager) -> usize {
    let msgs = from.get_emitted_msgs();
    let count = msgs.len();
    for m in msgs {
        assert!(m.msg.valid());
        to.handle_msg(from.my_peer_id, m.msg);
    }
    count
}
#[test]
fn static_chunks_can_transfer_to_the_closer_player_without_pixel_changes() {
    let (_d, mut host) = fixture(true);
    let (_e, mut guest) = fixture(false);
    sample(&mut host, 1);
    sample(&mut guest, 1);
    for _ in 0..2 {
        assert_eq!(forward(&mut guest, &mut host), 1);
        assert_eq!(forward(&mut host, &mut guest), 1);
    }
    assert!(matches!(
        guest.chunk_state[&CELL],
        ChunkState::Listening {
            authority: HOST,
            ..
        }
    ));
    for _ in 0..10 {
        sample(&mut host, 1);
        sample(&mut guest, 1);
        assert!(host.get_emitted_msgs().is_empty() && guest.get_emitted_msgs().is_empty());
    }
    sample(&mut guest, 0);
    assert_eq!(
        forward(&mut guest, &mut host),
        1,
        "static listener failed to request a closer chunk"
    );
    sample(&mut host, 1);
    assert_eq!(
        forward(&mut host, &mut guest),
        1,
        "static owner failed to confirm a handoff"
    );
    assert_eq!(forward(&mut guest, &mut host), 1);
    assert_eq!(forward(&mut host, &mut guest), 1);
    assert!(matches!(
        guest.chunk_state[&CELL],
        ChunkState::Authority { priority: 0, .. }
    ));
    assert_eq!(host.authority_map[&CELL].0, GUEST);
    let data = guest.outbound_model.get_chunk_data(CELL).unwrap();
    assert_eq!(data.runs.len(), 1);
    assert_eq!(
        data.runs[0].data,
        Pixel {
            material: 8,
            flags: world_model::chunk::PixelFlags::Fluid
        }
        .to_compact()
    );
}

#[test]
fn empty_frame_keeps_player_camera_and_unloads_distant_stationary_chunks() {
    let (_d, mut host) = fixture(true);
    sample(&mut host, 0);
    assert!(host.owns(CELL, HOST));
    host.add_end(1, &[-9, -1, -9, -1, 1, 0]);
    host.update();
    assert_eq!(host.my_pos, (-9, -1));
    assert_eq!(host.cam_pos, (-9, -1));
    assert!(host.is_notplayer);
    assert!(!host.chunk_state.contains_key(&CELL));
    assert!(!host.chunk_last_update.contains_key(&CELL));
    assert!(!host.owns(CELL, HOST));
    assert!(host.chunk_storage.contains_key(&CELL));
}

#[test]
fn end_tag_cannot_override_the_run_chosen_by_the_host() {
    let (_d, mut host) = fixture(true);
    host.reset_for_run(1);
    host.add_update(area(71));
    host.add_end(1, &[1, -1, 1, -1, 0, 1]);
    host.update();
    assert_eq!(host.world_num, 1);
    host.add_update(area(55));
    host.add_end(1, &[-9, -9, -9, -9, 0, 0]);
    assert_eq!(
        host.world_num, 1,
        "an older local game cannot rewind host terrain"
    );
    assert_eq!(host.my_pos, (1, -1));
    assert!(host.owns(CELL, HOST));
    assert_eq!(
        host.outbound_model
            .get_chunk_data(CELL)
            .expect("lost first update")
            .runs[0]
            .data,
        Pixel {
            material: 71,
            flags: world_model::chunk::PixelFlags::Fluid
        }
        .to_compact()
    );
}

#[test]
fn a_priority_change_without_pixel_edits_notifies_listeners_once() {
    let (_d, mut host) = fixture(true);
    sample(&mut host, 0);
    host.handle_msg(GUEST, W::ListenRequest { chunk: CELL });
    host.get_emitted_msgs();
    sample(&mut host, 1);
    assert_eq!(host.authority_map[&CELL].1, 1);
    let messages = host.get_emitted_msgs();
    assert_eq!(messages.len(), 1);
    let W::ChunkPacket { chunkpacket } = &messages[0].msg else {
        panic!("expected priority update")
    };
    assert_eq!(chunkpacket[0].1, 1);
    let mut model = WorldModel::default();
    model.apply_chunk_delta(&chunkpacket[0].0);
    assert!(model.get_all_noita_updates().is_empty());
    sample(&mut host, 1);
    assert!(host.get_emitted_msgs().is_empty());
}
#[test]
fn malformed_groups_abort_atomically_and_never_poison_the_next_end() {
    let (_d, mut host) = fixture(true);
    let wire = area(15).save();
    for bad in [
        b"".as_slice(),
        b"\x00",
        b"\x000:0",
        b"\x000:1:0:1:0:0:0",
        b"\x000:0:0:0:2:0",
        b"\x000:0:0:-2147483648:0:0",
        b"\x000:0:0:0:1:bad",
        b"\x110",
        b"\x00\xfd",
        b"\x001",
    ] {
        host.read_area(&wire);
        host.read_end(bad);
        assert!(host.outbound_model.get_chunk_data(CELL).is_none());
    }
    host.read_area(&wire);
    host.read_area(&wire[1..]);
    host.read_area(&wire);
    host.read_end(b"\x000");
    assert!(host.outbound_model.get_chunk_data(CELL).is_none());
    for _ in 0..=MAX_AREAS {
        host.read_area(&wire);
    }
    host.read_end(b"\x000");
    assert!(host.outbound_model.get_chunk_data(CELL).is_none());
    host.read_area(&wire);
    host.read_end(b"\x000:-1:0:-1:0:0");
    assert!(host.outbound_model.get_chunk_data(CELL).is_some());
    assert_eq!(host.my_pos, (0, -1));
}

#[test]
fn missing_initial_coordinates_do_not_evict_spawn_until_the_first_known_location() {
    let (_d, mut host) = fixture(true);
    host.read_area(&area(8).save());
    host.read_end(b"\x000");
    for _ in 0..6 {
        host.update();
    }
    assert!(host.owns(CELL, HOST));
    host.read_end(b"\x000:-1:0:-1:0:0");
    host.update();
    assert!(host.owns(CELL, HOST));
    host.add_update(area(14));
    host.game_closed();
    host.read_end(b"\x000");
    assert!(host.outbound_model.get_chunk_data(CELL).is_none());
    assert_eq!(host.my_pos, NO_POSITION);
}

#[test]
fn offer_in_flight_or_cancelled_does_not_hide_edits_from_either_listener() {
    let (_d, mut host) = fixture(true);
    let other = OmniPeerId(11);
    sample(&mut host, 1);
    for id in [GUEST, other] {
        host.handle_msg(id, W::ListenRequest { chunk: CELL });
    }
    host.get_emitted_msgs();
    host.handle_msg(
        GUEST,
        W::LoseAuthority {
            chunk: CELL,
            new_priority: 0,
            new_authority: GUEST,
        },
    );
    sample(&mut host, 1);
    let offered = host.get_emitted_msgs();
    assert_eq!(offered.len(), 1);
    assert!(matches!(
        offered[0].msg,
        W::ListenUpdate {
            take_auth: true,
            ..
        }
    ));
    for material in [14, 15] {
        host.add_update(area(material));
        host.add_end(1, &[0]);
        let messages = host.get_emitted_msgs();
        assert_eq!(messages.len(), 2, "a tentative handoff suppressed terrain");
        for id in [GUEST, other] {
            let sent = messages
                .iter()
                .find(|msg| matches!(msg.dst,Destination::Peer(peer) if peer==id))
                .unwrap();
            let W::ChunkPacket { chunkpacket } = &sent.msg else {
                panic!("repeated invitation")
            };
            assert_eq!(chunkpacket.len(), 1);
            let mut model = WorldModel::default();
            model.apply_chunk_delta(&chunkpacket[0].0);
            assert_eq!(
                model.get_chunk_data(CELL).unwrap().runs[0].data,
                Pixel {
                    material,
                    flags: world_model::chunk::PixelFlags::Fluid
                }
                .to_compact()
            );
        }
        host.handle_msg(
            GUEST,
            W::LoseAuthority {
                chunk: CELL,
                new_priority: 1,
                new_authority: HOST,
            },
        );
    }
}

#[test]
fn only_a_current_listener_can_accelerate_one_local_sample() {
    let (_d, mut host) = fixture(true);
    sample(&mut host, 1);
    let now = Instant::now();
    let ask = |id| W::LoseAuthority {
        chunk: CELL,
        new_priority: 0,
        new_authority: id,
    };
    host.handle_msg(GUEST, ask(GUEST));
    assert!(host.next_sample(now).is_none());
    host.handle_msg(GUEST, W::ListenRequest { chunk: CELL });
    host.handle_msg(GUEST, ask(OmniPeerId(800)));
    assert!(host.next_sample(now).is_none());
    for _ in 0..512 {
        host.handle_msg(GUEST, ask(GUEST));
    }
    assert_eq!(host.next_sample(now).as_deref(), Some("0:-1:0"));
    let later = now + Duration::from_secs(2);
    assert!(host.next_sample(later).is_none());
    host.handle_msg(GUEST, ask(HOST));
    host.handle_msg(GUEST, ask(GUEST));
    assert!(host.next_sample(now).is_none());
    host.handle_msg(GUEST, W::ListenStopRequest { chunk: CELL });
    assert!(host.next_sample(later).is_none());
    for i in 0..1200 {
        host.early_samples.request(ChunkCoord(i, -1));
    }
    assert_eq!(host.early_samples.pending.len(), 16);
    host.reset();
    assert!(host.early_samples.pending.is_empty());
}

fn at_edge() -> (tempfile::TempDir, WorldManager) {
    let (dir, mut world) = fixture(true);
    world.allow_terrain_checks(true);
    world.track_body(110, -118, Instant::now());
    world.add_update(area(8));
    world.add_end(0, &[0, -1, 0, -1, 0, 0]);
    world.update();
    world.handle_msg(GUEST, W::ListenRequest { chunk: CELL });
    world.get_emitted_msgs();
    assert_eq!(world.authority_map[&CELL], (HOST, 0));
    (dir, world)
}

#[test]
fn short_boundary_crossing_keeps_owner_and_delivers_the_cut_now() {
    let (_dir, mut world) = at_edge();
    world.add_end(0, &[0, -2, 0, -2, 0, 0]);
    world.add_update(area(9));
    world.add_end(1, &[0, -2, 0, -2, 0, 0]);
    let messages = world.get_emitted_msgs();
    assert_eq!(messages.len(), 1);
    let W::ChunkPacket { chunkpacket } = &messages[0].msg else {
        panic!("the local cut must go to the listener immediately")
    };
    assert_eq!(chunkpacket.len(), 1);
    assert_eq!(chunkpacket[0].1, 0);
    assert!(chunkpacket[0].0.has_pixels());
    assert_eq!(world.authority_map[&CELL], (HOST, 0));
    world.add_update(area(9));
    world.add_end(0, &[0, -1, 0, -1, 0, 0]);
    assert!(world.get_emitted_msgs().is_empty());
    assert_eq!(
        world.next_sample(Instant::now() + Duration::from_secs(1)),
        None
    );
}

#[test]
fn sustained_boundary_crossing_needs_one_fresh_observation() {
    let (_dir, mut world) = at_edge();
    world.add_update(area(8));
    world.add_end(1, &[0, -2, 0, -2, 0, 0]);
    assert!(world.get_emitted_msgs().is_empty());
    assert_eq!(world.authority_map[&CELL], (HOST, 0));
    assert_eq!(world.next_sample(Instant::now()), None);
    let later = Instant::now() + Duration::from_millis(300);
    assert_eq!(world.next_sample(later).as_deref(), Some("0:-1:0"));
    assert_eq!(world.next_sample(later + Duration::from_millis(70)), None);
    assert!(world.get_emitted_msgs().is_empty());
    world.add_update(area(8));
    world.add_end(1, &[0, -2, 0, -2, 0, 0]);
    assert_eq!(world.authority_map[&CELL], (HOST, 1));
    assert_eq!(world.get_emitted_msgs().len(), 1);
}

#[test]
fn boundary_never_postpones_a_handoff_or_a_non_local_observation() {
    for case in 0..10 {
        let (_dir, mut world) = at_edge();
        let mut pos = vec![0, -2, 0, -2, 0, 0];
        let mut priority = 1;
        match case {
            0 => pos[4] = 1,                     // spectating
            1 => pos = vec![0, -3, 0, -3, 0, 0], // teleport
            2 => world.allow_terrain_checks(false),
            3 => world.track_body(110, -118, Instant::now() - Duration::from_secs(3)),
            4 => pos = vec![0], // old End
            5 => pos[2] = 3,    // detached camera
            6 => priority = 2,
            7 => world.handle_msg(GUEST, W::ListenStopRequest { chunk: CELL }),
            8 => world.handle_msg(
                GUEST,
                W::LoseAuthority {
                    chunk: CELL,
                    new_priority: 0,
                    new_authority: GUEST,
                },
            ),
            9 => {
                world.add_update(area(8));
                world.add_end(1, &pos);
                world.handle_msg(
                    GUEST,
                    W::LoseAuthority {
                        chunk: CELL,
                        new_priority: 0,
                        new_authority: GUEST,
                    },
                );
            }
            _ => unreachable!(),
        }
        world.add_update(area(8));
        world.add_end(priority, &pos);
        assert_eq!(world.authority_map[&CELL], (HOST, priority), "case {case}");
        let messages = world.get_emitted_msgs();
        if case >= 8 {
            assert!(
                messages.iter().any(|m| matches!(
                    &m.msg,
                    W::ListenUpdate {
                        take_auth: true,
                        priority: 1,
                        ..
                    }
                )),
                "case {case}"
            );
        }
        assert_eq!(
            world.next_sample(Instant::now() + Duration::from_millis(300)),
            None
        );
    }
}

#[test]
fn boundary_does_not_extend_through_a_second_step_or_cross_runs() {
    let (_dir, mut world) = at_edge();
    let now = Instant::now();
    world.observe_center((0, -2), true, now);
    world.my_pos = (0, -2);
    assert_eq!(world.ground_priority(CELL, 1, now), 0);
    world.observe_center((1, -2), true, now + Duration::from_millis(150));
    world.my_pos = (1, -2);
    assert_eq!(
        world.ground_priority(CELL, 1, now + Duration::from_millis(199)),
        0
    );
    assert_eq!(
        world.ground_priority(CELL, 1, now + Duration::from_millis(200)),
        1
    );
    assert_eq!(world.next_sample(now + Duration::from_millis(210)), None);
    let (_dir, mut world) = at_edge();
    world.add_update(area(8));
    world.add_end(1, &[0, -2, 0, -2, 0, 0]);
    world.reset_for_run(1);
    assert_eq!(
        world.next_sample(Instant::now() + Duration::from_secs(1)),
        None
    );
}
