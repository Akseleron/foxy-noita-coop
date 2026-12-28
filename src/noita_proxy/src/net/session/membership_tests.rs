use super::*;

const O: OmniPeerId = OmniPeerId(11);

fn mesh_frame(data: &[u8], src: OmniPeerId, dst: OmniPeerId) -> Result<(Header, &[u8]), Fault> {
    let identity = |id| match id {
        H => 100,
        G => 200,
        O => 300,
        _ => unreachable!(),
    };
    Header::parse_record(
        data,
        Run {
            session: 777,
            epoch: 1,
        },
        identity(src),
        identity(dst),
    )
}

fn outgoing(s: &mut Session, t: Instant) -> Vec<(OmniPeerId, Vec<u8>)> {
    let mut list = Vec::new();
    assert!(
        s.poll(t, |dest, wire, _, _| {
            list.push((dest, wire));
            true
        })
        .is_empty()
    );
    list
}

fn mesh(start: Instant) -> (Session, Session, Session, Vec<u8>) {
    let (mut h, mut g) = pair(start);
    let mut other = Session::new(H, false, 300, 0);
    let now = start + Duration::from_secs(1);
    for id in [H, G] {
        other.connected(id, now);
    }
    g.connected(O, now);
    h.connected(O, now);
    let forged = Header {
        kind: Kind::Hello,
        run: g.run,
        features: SUPPORT,
        sender: 300,
        target: g.local,
        sequence: 1,
        ack: 0,
    };
    assert!(g.receive(O, &forged.write(&[]), now).is_empty());
    assert_eq!(g.peers[&O.0].remote, 0);
    assert!(outgoing(&mut g, now).iter().all(|(id, _)| *id != O));
    let mut missed_first = false;
    let mut previous = Vec::new();
    let mut joined = 0;
    for i in 0..50 {
        let t = now + Duration::from_millis(i * 50);
        for (src, frames) in [
            (H, outgoing(&mut h, t)),
            (G, outgoing(&mut g, t)),
            (O, outgoing(&mut other, t)),
        ] {
            for (dest, bytes) in frames {
                if dest == G && mesh_frame(&bytes, src, dest).unwrap().0.kind == Kind::Roster {
                    previous = bytes.clone();
                    if !missed_first {
                        missed_first = true;
                        continue;
                    }
                }
                let s = match dest {
                    H => &mut h,
                    G => &mut g,
                    O => &mut other,
                    _ => panic!(),
                };
                for event in s.receive(src, &bytes, t) {
                    assert!(matches!(event, Event::Connected(_)), "{event:?}");
                    joined += 1;
                }
            }
        }
    }
    assert!(missed_first);
    assert_eq!(joined, 4);
    assert!(g.peers[&O.0].ready && other.peers[&G.0].ready);
    assert!(h.peers[&G.0].roster_ack > 0);
    (h, g, other, previous)
}

#[test]
fn removal_retries_bypass_backlog_and_revoke_old_mesh_without_duplicate_leave() {
    let start = Instant::now();
    let (mut h, mut g, mut other, stale) = mesh(start);
    let now = start + Duration::from_secs(4);
    enqueue(&mut h, 77, now);
    enqueue(&mut other, 5, now);
    let stale_action = outgoing(&mut other, now)
        .into_iter()
        .find(|(id, bytes)| *id == G && mesh_frame(bytes, O, *id).unwrap().0.kind == Kind::Reliable)
        .unwrap()
        .1;
    assert_eq!(h.moderate(&[O], &[], false, now), [(O, true)]);
    assert!(h.moderate(&[O], &[], false, now).is_empty());
    assert!(!h.connected(O, now));
    assert!(h.receive(O, &stale_action, now).is_empty());
    for first in [true, false] {
        let t = if first { now } else { now + HEARTBEAT };
        let frames = outgoing(&mut h, t);
        let mut got = (false, false);
        for (id, bytes) in frames {
            let frame = mesh_frame(&bytes, H, id).unwrap().0;
            if id == O {
                assert_eq!(frame.kind, Kind::Removed);
                got.0 = true;
                if !first {
                    assert!(matches!(&other.receive(H, &bytes, t)[..], [Event::Removed]));
                    assert!(other.receive(H, &bytes, t).is_empty());
                    assert!(outgoing(&mut other, t).is_empty());
                }
            } else if frame.kind == Kind::Roster {
                got.1 = true;
                assert_eq!(id, G);
                if !first {
                    assert!(matches!(
                        &g.receive(H, &bytes, t)[..],
                        [Event::Withdrawn(O)]
                    ));
                    assert!(g.receive(H, &bytes, t).is_empty());
                }
            }
        }
        assert_eq!(got, (true, true));
    }
    let t = now + HEARTBEAT;
    assert!(g.receive(H, &stale, t).is_empty());
    assert!(g.receive(O, &stale_action, t).is_empty());
    assert!(!g.disconnected(O));
    assert!(!h.disconnected(O));
    assert!(h.connected(O, t));
}

#[test]
fn host_only_roster_and_removed_cannot_be_forged_or_replayed_across_epochs() {
    let start = Instant::now();
    let (mut h, mut g, mut other, stale) = mesh(start);
    let now = start + Duration::from_secs(4);
    let (mut hdr, body) = Header::parse(&stale).unwrap();
    hdr.sequence += 100;
    hdr.sender = other.local;
    assert!(g.receive(O, &hdr.write(&body[..16]), now).is_empty());
    hdr.kind = Kind::Removed;
    hdr.sequence = 0;
    assert!(g.receive(O, &hdr.write(&[]), now).is_empty());
    assert!(!g.members.evicted);
    hdr.sender = h.local;
    let stale_removal = hdr.write(&[]);
    h.new_run(now);
    let mut resumed = 0;
    for i in 0..40 {
        let t = now + Duration::from_millis(50 * i);
        for (src, frames) in [
            (H, outgoing(&mut h, t)),
            (G, outgoing(&mut g, t)),
            (O, outgoing(&mut other, t)),
        ] {
            for (dest, bytes) in frames {
                let s = match dest {
                    H => &mut h,
                    G => &mut g,
                    O => &mut other,
                    _ => panic!(),
                };
                for event in s.receive(src, &bytes, t) {
                    match event {
                        Event::NewRun => {}
                        Event::Resumed(_) => resumed += 1,
                        _ => panic!("unexpected re-join {event:?}"),
                    }
                }
            }
        }
    }
    let t = now + Duration::from_secs(3);
    assert_eq!(resumed, 6);
    assert!(g.receive(H, &stale, t).is_empty());
    assert!(g.receive(H, &stale_removal, t).is_empty());
    assert!(!g.members.evicted);
    assert!(g.peers[&O.0].ready);
}

#[test]
fn closed_lobby_preserves_suspension_but_ban_survives_leave() {
    let now = Instant::now();
    let (mut h, _) = pair(now);
    h.suspend(G);
    assert!(h.moderate(&[], &[], true, now).is_empty());
    assert!(h.connected(G, now));
    assert!(!h.connected(O, now));
    assert!(h.disconnected(G));
    assert!(!h.connected(G, now));
    assert!(h.moderate(&[], &[G], false, now).is_empty());
    assert!(h.connected(O, now));
    assert!(!h.connected(G, now));
    assert!(!h.disconnected(G));
    assert!(!h.connected(G, now));
    assert!(h.moderate(&[], &[], false, now).is_empty());
    assert!(h.connected(G, now));
}

#[test]
fn banned_first_hello_gets_instance_bound_denial_and_malformed_rosters_are_ignored() {
    let now = Instant::now();
    let mut h = Session::new(H, true, 100, 777);
    let mut g = Session::new(H, false, 200, 0);
    h.moderate(&[], &[G], false, now);
    assert!(!h.connected(G, now));
    g.connected(H, now);
    let hello = packets(&mut g, now).remove(0);
    assert!(h.receive(G, &hello, now).is_empty());
    let reply = packets(&mut h, now).remove(0);
    let (mut hdr, _) = Header::parse(&reply).unwrap();
    assert_eq!(hdr.kind, Kind::Removed);
    hdr.target += 1;
    assert!(g.receive(H, &hdr.write(&[]), now).is_empty());
    assert!(matches!(&g.receive(H, &reply, now)[..], [Event::Removed]));
    hdr.kind = Kind::Roster;
    hdr.sequence = 1;
    for len in [0, 1, 15, 17, 4016] {
        assert!(Header::parse(&hdr.write(&vec![1; len])).is_err());
    }
}

#[test]
fn traffic_from_an_approved_guest_cannot_refresh_the_host_for_a_new_bridge() {
    let start = Instant::now();
    let (mut h, mut g, mut other, _) = mesh(start);
    let now = start + Duration::from_secs(600);
    assert!(!g.can_attach_at(now));
    enqueue(&mut other, 17, now);
    let mut delivered = Vec::new();
    for (dest, bytes) in outgoing(&mut other, now) {
        if dest == G {
            delivered.extend(application(g.receive(O, &bytes, now)));
        }
    }
    assert_eq!(delivered, [17]);
    assert_eq!(g.peers[&O.0].last_receive, now);
    assert!(!g.can_attach_at(now));
    // The host can be idle in a menu. Its heartbeat is sufficient.
    for (dest, bytes) in outgoing(&mut h, now) {
        if dest == G {
            g.receive(H, &bytes, now);
        }
    }
    assert!(g.can_attach_at(now));
}

#[test]
fn first_action_waits_for_approved_direct_transport_even_before_discovery() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let mut other = Session::new(H, false, 300, 0);
    h.connected(O, now);
    other.connected(H, now);
    assert!(!other.can_attach_at(now));
    let mut sent = false;
    let mut delivered = Vec::new();
    for i in 0..70 {
        let t = now + Duration::from_millis(i * 50 + 500);
        if i == 30 {
            assert!(sent);
            assert!(other.peers[&G.0].placeholder);
            assert!(g.peers[&O.0].placeholder);
            assert_eq!(other.peers[&G.0].pending.len(), 1);
            other.connected(G, t);
            g.connected(O, t);
        }
        for (src, frames) in [
            (H, outgoing(&mut h, t)),
            (G, outgoing(&mut g, t)),
            (O, outgoing(&mut other, t)),
        ] {
            for (dest, bytes) in frames {
                if i < 30 {
                    assert!(src == H || dest == H);
                }
                let s = match dest {
                    H => &mut h,
                    G => &mut g,
                    O => &mut other,
                    _ => panic!(),
                };
                let applied = application(s.receive(src, &bytes, t));
                if dest == G {
                    delivered.extend(applied);
                }
            }
        }
        if !sent && other.can_attach_at(t) {
            enqueue(&mut other, 42, t);
            sent = true;
        }
    }
    assert_eq!(delivered, [42]);
    assert!(other.peers[&G.0].flight.is_empty());
}

#[test]
fn shared_hop_rotates_the_first_recipient_on_group_input() {
    let start = Instant::now();
    let (_, mut guest, _, _) = mesh(start);
    let mut admitted = Vec::new();
    for tick in 0..20u8 {
        let t = start + Duration::from_secs(4) + Duration::from_millis(tick as u64 * 40);
        live(&mut guest, player_frame(tick, true), t);
        let mut available = true;
        guest.poll(t, |id, wire, _, _| {
            let (h, body) = mesh_frame(&wire, G, id).unwrap();
            if h.kind != Kind::Realtime {
                return true;
            }
            let NetMsg::PlayerFrame { data } = protocol::decode(body).unwrap() else {
                unreachable!()
            };
            assert_eq!(data[76], tick);
            if available {
                available = false;
                admitted.push(id);
                true
            } else {
                false
            }
        });
        // Extra empty polls must not change who gets the next available slot.
        outgoing(&mut guest, t + Duration::from_millis(5));
    }
    assert_eq!(admitted.len(), 20);
    assert!(
        admitted.windows(2).all(|pair| pair[0] != pair[1]),
        "{admitted:?}"
    );
}

#[test]
fn direct_pacing_is_per_hop_and_edges_and_actions_do_not_wait() {
    let start = Instant::now();
    let (mut h, mut g, _, _) = mesh(start);
    let at = start + Duration::from_secs(4);
    let sample = |rtt_ms| tangled::DirectPath {
        rtt: Duration::from_millis(rtt_ms),
        window_bytes: 4800,
        lost_packets: 0,
        sent_packets: 0,
        sent_bytes: 0,
        received_bytes: 0,
        sent_datagrams: 0,
        received_datagrams: 0,
        datagram_space: 2176,
        counters: Default::default(),
    };
    h.pace_direct(|id| Some(sample(if id == G { 500 } else { 10 })));
    assert_eq!(h.peers[&G.0].path_interval, Duration::from_millis(100));
    assert_eq!(h.peers[&O.0].path_interval, Duration::ZERO);
    g.pace_direct(|id| {
        assert_eq!(id, H);
        Some(sample(200))
    });
    for id in [H, O] {
        assert_eq!(g.peers[&id.0].path_interval, Duration::from_millis(80));
    }

    let input = |h: &mut Session, time, marker, edge| {
        live(h, player_frame(marker, edge), time);
        outgoing(h, time)
            .into_iter()
            .filter_map(|(id, data)| {
                let (header, _) = mesh_frame(&data, H, id).unwrap();
                (header.kind == Kind::Realtime).then_some(id)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(input(&mut h, at, 1, false), [G, O]);
    let soon = at + Duration::from_millis(20);
    assert_eq!(input(&mut h, soon, 2, false), [O]);
    enqueue(&mut h, 3, soon);
    let ordered = outgoing(&mut h, soon);
    assert!(
        ordered
            .iter()
            .any(|(id, data)| *id == G && mesh_frame(data, H, G).unwrap().0.kind == Kind::Reliable)
    );
    assert_eq!(input(&mut h, soon, 4, true), [G, O]);
    h.pace_direct(|_| Some(sample(10)));
    assert_eq!(h.peers[&G.0].path_interval, Duration::ZERO);
    assert_eq!(
        input(&mut h, soon + Duration::from_millis(101), 5, false),
        [G, O]
    );
    assert_eq!(
        input(&mut h, soon + Duration::from_millis(121), 6, false),
        [G, O]
    );
}

#[test]
fn steam_does_not_slow_other_sockets_or_disable_shared_repairs_by_rate_alone() {
    let start = Instant::now();
    let (mut h, mut g, _, _) = mesh(start);
    let at = start + Duration::from_secs(4);
    let sample = |id| {
        Some(SteamPath {
            rate: if id == G { 571 } else { 128_000 },
            pending: 0,
            ping: 60,
        })
    };
    h.pace_steam(sample);
    g.pace_steam(sample);
    assert_eq!(h.peers[&G.0].window.motion_floor(), Duration::from_millis(210));
    assert_eq!(h.peers[&O.0].window.motion_floor(), Duration::ZERO);
    for id in [H, O] {
        assert_eq!(g.peers[&id.0].path_interval, Duration::ZERO);
    }
    assert!(h.game_stats(at, true).pressure < 2);

    let input = |h: &mut Session, time, marker, edge| {
        live(h, player_frame(marker, edge), time);
        outgoing(h, time)
            .into_iter()
            .filter_map(|(id, data)| {
                let (header, _) = mesh_frame(&data, H, id).unwrap();
                (header.kind == Kind::Realtime).then_some(id)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(input(&mut h, at, 1, false), [G, O]);
    let soon = at + Duration::from_millis(20);
    assert_eq!(input(&mut h, soon, 2, false), [O]);
    assert_eq!(input(&mut h, soon, 3, true), [G, O]);
    // Admitted but unconfirmed event records still limit production.
    enqueue(&mut h, 5, soon);
    let _ = outgoing(&mut h, soon);
    assert!(h.game_stats(soon + Duration::from_secs(3), true).pressure >= 2);
}

#[test]
fn one_silent_member_does_not_stop_terrain_checks_between_two_live_players() {
    // A real GUI guest was killed and joined again as another participant.
    // 40 unconfirmed bytes to the old participant stopped *all* terrain
    // repair and skin uploads, even between peers exchanging fresh ACKs.
    let start = Instant::now();
    let (mut h, mut g, mut o, _) = mesh(start);
    let at = start + Duration::from_secs(4);
    let mut fast = vec![];
    let mut late = vec![];
    let mut suspended = vec![];
    for tick in 0..400 {
        let now = at + Duration::from_millis(tick * 100);
        if tick < 300 && tick % 10 == 0 {
            enqueue(&mut h, (tick / 10) as u8, now);
        }
        for (src, frames) in [
            (H, outgoing(&mut h, now)),
            (G, outgoing(&mut g, now)),
            (O, outgoing(&mut o, now)),
        ] {
            for (dest, bytes) in frames {
                if tick < 300 && (src == O || dest == O) {
                    continue;
                }
                match dest {
                    H => assert!(application(h.receive(src, &bytes, now)).is_empty()),
                    G => fast.extend(application(g.receive(src, &bytes, now))),
                    O => late.extend(application(o.receive(src, &bytes, now))),
                    _ => unreachable!(),
                }
            }
        }
        if (100..300).contains(&tick) && tick % 10 == 5 {
            let peers = h.health(now);
            let offline = peers.iter().find(|p| p.id == O).unwrap().stats;
            assert!(offline.recovering && offline.pressure == 3 && offline.bytes > 0);
            let healthy = peers.iter().find(|p| p.id == G).unwrap().stats;
            assert!(!healthy.recovering && healthy.pressure == 0);
            let shared = h.stats(now);
            assert!(!shared.recovering && shared.bytes >= offline.bytes);
            if shared.pressure >= 2 {
                suspended.push(tick);
            }
            assert_eq!(fast.len(), tick as usize / 10 + 1);
            assert!(late.is_empty());
            // The stranded guest still protects its own game.
            let isolated = o.stats(now);
            assert!(isolated.recovering && isolated.pressure == 3);
        }
    }
    assert_eq!(fast, (0..30).collect::<Vec<_>>());
    assert_eq!(late, fast);
    let end = h.stats(at + Duration::from_secs(40));
    assert_eq!((end.bytes, end.count, end.pressure), (0, 0, 0));
    assert!(
        suspended.is_empty(),
        "Checks unnecessarily suspended at 100ms ticks {suspended:?}"
    );
}

#[test]
fn shared_pressure_limits_are_conservative_when_room_or_host_cannot_progress() {
    let start = Instant::now();
    let (mut h, mut g, _, _) = mesh(start);
    let at = start + Duration::from_secs(15);
    assert_eq!(h.stats(at).pressure, 3); // no reachable participant at all
    g.peers.get_mut(&O.0).unwrap().last_receive = at;
    assert!(g.stats(at).recovering);
    assert_eq!(g.stats(at).pressure, 3); // a live guest cannot replace our host
    h.peers.get_mut(&G.0).unwrap().last_receive = at;
    assert_eq!(h.stats(at).pressure, 1);
    let mut count = 0;
    while count < MAX_FLIGHT_MESSAGES {
        h.queue(Some(O), vec![3; 5], "lua_rpc", true, at);
        count += 1;
    }
    assert_eq!(h.stats(at).pressure, 3);
    let (mut h, _, _, _) = mesh(start);
    h.peers.get_mut(&G.0).unwrap().last_receive = at;
    h.queue(Some(O), vec![1; 64 * 1024], "lua_rpc", true, at);
    assert_eq!(h.stats(at).pressure, 3);
    assert_eq!(h.stats(at).unsent_bytes, 64 * 1024);
    let (mut h, _, _, _) = mesh(start);
    h.peers.get_mut(&G.0).unwrap().last_receive = at;
    h.queue(
        Some(G),
        vec![1; 5],
        "lua_rpc",
        true,
        at - Duration::from_secs(3),
    );
    assert_eq!(h.stats(at).pressure, 2); // the healthy path is now congested too
}
