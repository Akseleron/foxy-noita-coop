//! FEW5 only, with a virtual monotonic clock. No SDK, listener or game.
use super::*;

#[test]
fn twelve_minutes_without_callbacks_recover_once_for_a_running_or_reopened_game() {
    for reopen in [false, true] {
        for replace_transport in [false, true] {
            run_outage(reopen, replace_transport);
        }
    }
}

fn run_outage(reopen: bool, replace_transport: bool) {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);

    // Keep an authentic data record and greeting from this very host,
    // with the same endpoint identities but the previous run epoch.
    let stale_hello = h.peers[&G.0]
        .header(h.local, h.run, Kind::Hello, 1)
        .write(&[]);
    let before = start + Duration::from_millis(100);
    enqueue(&mut h, 99, before);
    let stale_data = packets(&mut h, before).remove(0);
    h.new_run(start + HEARTBEAT);
    handshake(&mut h, &mut g, start + HEARTBEAT);
    let run = g.run;
    assert_eq!(run.epoch, 2);

    let cut = start + 2 * HEARTBEAT;
    let outbound = |s: &mut Session, first: u8| {
        let mut frames = Vec::new();
        for value in first..first + 3 {
            enqueue(s, value, cut);
            frames.extend(packets(s, cut));
        }
        assert_eq!(frames.len(), 3);
        frames
    };
    let host = outbound(&mut h, 1);
    let guest = outbound(&mut g, 11);
    // Commit one action each way, then lose both ACKs and the two tails.
    let mut at_guest = application(g.receive(H, &host[0], cut));
    let mut at_host = application(h.receive(G, &guest[0], cut));
    assert_eq!(at_guest, [1]);
    assert_eq!(at_host, [11]);
    assert!(g.can_attach_at(cut));

    let mut edges = Vec::new();
    let mut observe = |s: &Session, now, connected| {
        let state = s.game_stats(now, connected);
        assert!(!state.failed && s.rebind.is_none());
        assert_eq!(s.run, run);
        assert_eq!(s.host_id(), H);
        assert_eq!(s.can_attach_at(now), !state.recovering);
        if edges.last().copied().unwrap_or(false) != state.recovering {
            edges.push(state.recovering);
        }
        state.recovering
    };
    // No disconnect/suspend callback. Both transports still accept writes,
    // but no packet reaches either endpoint for twelve minutes.
    for second in 1..=720 {
        let now = cut + Duration::from_secs(second);
        let _lost = (packets(&mut h, now), packets(&mut g, now));
        let connected = !reopen || second < 30;
        assert_eq!(observe(&g, now, connected), now >= cut + SILENCE);
    }
    let back = cut + Duration::from_secs(720);
    assert!(g.members.confirmed() && g.peers[&H.0].ready);
    assert_eq!((h.stats(back).count, g.stats(back).count), (3, 3));

    // An SDK owner suggestion cannot migrate a confirmed run. Even a
    // current record on a different peer's path cannot stand in for H.
    let foreign = OmniPeerId(17);
    g.bind_host(foreign);
    assert!(g.connected(foreign, back));
    for (peer, wire) in [
        (foreign, &host[1]),
        (H, &stale_hello),
        (H, &stale_data),
        (H, &host[0]),
        (H, &host[2]), // suffix arrived without its prefix
    ] {
        assert!(g.receive(peer, wire, back).is_empty());
        assert!(observe(&g, back, !reopen));
    }
    if replace_transport {
        // PeerConnected is stronger than just Steam logging back in.
        // Neither the socket nor stale FEW5 traffic is a verified resume.
        assert!(g.connected(H, back) && h.connected(G, back));
        assert!(observe(&g, back, !reopen));
        for wire in [&stale_hello, &stale_data, &host[1]] {
            assert!(g.receive(H, wire, back).is_empty());
            assert!(observe(&g, back, !reopen));
        }
    }

    let mut connected = !reopen;
    let mut resumed = 0;
    let mut launches = 0;
    // Deliver every frame twice, including any handshake and prefix probes.
    for step in 1..=600 {
        let now = back + Duration::from_millis(step * 25);
        let to_guest = packets(&mut h, now);
        let to_host = packets(&mut g, now);
        for frame in to_guest {
            for _ in 0..2 {
                let events = g.receive(H, &frame, now);
                resumed += events
                    .iter()
                    .filter(|e| matches!(e, Event::Resumed(H)))
                    .count();
                at_guest.extend(application(events));
                if !observe(&g, now, connected) && !connected {
                    launches += 1;
                    connected = true;
                }
            }
        }
        for frame in to_host {
            for _ in 0..2 {
                at_host.extend(application(h.receive(G, &frame, now)));
            }
        }
        observe(&g, now, connected);
    }
    assert_eq!(edges, [true, false]);
    assert_eq!(launches, usize::from(reopen));
    assert_eq!(resumed, usize::from(replace_transport));
    assert_eq!(at_guest, [1, 2, 3]);
    assert_eq!(at_host, [11, 12, 13]);
    let end = back + Duration::from_secs(15);
    assert_eq!((g.stats(end).bytes, h.stats(end).bytes), (0, 0));
    assert!(connected && g.can_attach_at(end) && !h.stats(end).failed);
}

// Advance only the guest -> host prefix. Controls recorded before this
// point still have the right session, epoch and both endpoint IDs.
fn confirm_guest_action(h: &mut Session, g: &mut Session, at: Instant) {
    enqueue(g, 73, at);
    let mut got = Vec::new();
    for raw in packets(g, at) {
        got.extend(application(h.receive(G, &raw, at)));
    }
    assert_eq!(got, [73]);
    let receipt = h.peers[&G.0].header(h.local, h.run, Kind::Ack, 0);
    assert_eq!(receipt.ack, 1);
    assert!(g.receive(H, &receipt.send_record(&[]), at).is_empty());
    assert_eq!(g.peers[&H.0].first_pending(), 2);
    assert_eq!(g.stats(at).bytes, 0);
    assert!(g.can_attach_at(at));
}

fn still_waiting(g: &Session, now: Instant, last: Instant) {
    assert!(!g.can_attach_at(now));
    assert!(g.game_stats(now, false).recovering);
    assert!(g.game_stats(now, true).recovering);
    assert!(!g.stats(now).failed);
    assert_eq!(g.peers[&H.0].last_receive, last);
}

#[test]
fn older_control_cannot_reopen_an_idle_guest_after_silence() {
    for kind in [Kind::Ack, Kind::Gap, Kind::Hello, Kind::Welcome] {
        let start = Instant::now();
        let (mut h, mut g) = pair(start);
        let sequence = if matches!(kind, Kind::Hello | Kind::Welcome) { 1 } else { 0 };
        let old = h.peers[&G.0].header(h.local, h.run, kind, sequence);
        assert_eq!(old.ack, 0);
        let at = start + Duration::from_millis(100);
        confirm_guest_action(&mut h, &mut g, at);
        let late = at + Duration::from_secs(720);
        still_waiting(&g, late, at);
        for raw in [old.write(&[]), old.send_record(&[])] {
            assert!(g.receive(H, &raw, late).is_empty());
            still_waiting(&g, late, at);
        }
        // An equal cumulative ACK remains legal on a truly idle stream.
        let current = h.peers[&G.0].header(h.local, h.run, Kind::Ack, 0);
        assert!(g.receive(H, &current.send_record(&[]), late).is_empty());
        assert!(g.can_attach_at(late) && !g.stats(late).recovering);
    }
}

#[test]
fn older_greeting_cannot_emit_resumed_on_replacement_transport() {
    for kind in [Kind::Hello, Kind::Welcome] {
        let start = Instant::now();
        let (mut h, mut g) = pair(start);
        let old = h.peers[&G.0].header(h.local, h.run, kind, 1).write(&[]);
        let at = start + Duration::from_millis(100);
        confirm_guest_action(&mut h, &mut g, at);
        let now = at + SILENCE + HEARTBEAT;
        g.suspend(H);
        assert!(g.connected(H, now));
        assert!(g.receive(H, &old, now).is_empty());
        assert!(!g.peers[&H.0].ready);
        still_waiting(&g, now, at);
        let current = h.peers[&G.0].header(h.local, h.run, kind, 1).write(&[]);
        assert!(matches!(g.receive(H, &current, now).as_slice(), [Event::Resumed(H)]));
        assert!(g.receive(H, &current, now).is_empty());
        assert!(g.can_attach_at(now) && !g.stats(now).recovering);
    }
}

#[test]
fn older_reverse_ack_does_not_discard_a_needed_action_or_unlock_controls() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    enqueue(&mut h, 34, at);
    let delayed = packets(&mut h, at).remove(0);
    assert_eq!(from_host(&delayed).unwrap().0.ack, 0);
    confirm_guest_action(&mut h, &mut g, at);
    let late = at + SILENCE + HEARTBEAT;
    assert_eq!(application(g.receive(H, &delayed, late)), [34]);
    assert!(g.receive(H, &delayed, late).is_empty());
    still_waiting(&g, late, at);
    assert_eq!(g.peers[&H.0].rx, 1);
    for wire in packets(&mut g, late) {
        assert!(h.receive(G, &wire, late).is_empty());
    }
    assert!(h.peers[&G.0].flight.is_empty());
    let fresh = h.peers[&G.0].header(h.local, h.run, Kind::Ack, 0);
    assert!(g.receive(H, &fresh.send_record(&[]), late).is_empty());
    assert!(g.can_attach_at(late));
}

#[test]
fn pre_map_position_cannot_refresh_the_host_clock_after_a_silent_interval() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    let p = NetMsg::PlayerPosition(12, 8, false, true);
    h.queue(None, protocol::encode(&p), p.traffic_kind(), false, at);
    let delayed = packets(&mut h, at).remove(0);
    assert_eq!(from_host(&delayed).unwrap().0.kind, Kind::Realtime);
    h.enter_biome(1, at);
    g.enter_biome(1, at);
    for raw in packets(&mut h, at) {
        assert!(g.receive(H, &raw, at).is_empty());
    }
    // The guest marker is pending for five seconds, below the separate
    // eight-second progress guard. The reverse ACK is unchanged here.
    let late = at + SILENCE + HEARTBEAT;
    assert!(g.can_attach_at(at));
    still_waiting(&g, late, at);
    assert!(g.receive(H, &delayed, late).is_empty());
    still_waiting(&g, late, at);
    let fresh = NetMsg::PlayerPosition(98, 8, false, true);
    h.queue(None, protocol::encode(&fresh), fresh.traffic_kind(), false, late);
    let positions: Vec<_> = packets(&mut h, late)
        .into_iter()
        .filter(|p| from_host(p).unwrap().0.kind == Kind::Realtime)
        .flat_map(|p| g.receive(H, &p, late))
        .collect();
    assert!(matches!(
        positions.as_slice(),
        [Event::Message(H, NetMsg::PlayerPosition(98, ..))]
    ));
    assert!(g.can_attach_at(late));
}

#[test]
fn game_close_retires_postponed_motion_but_keeps_ordered_actions() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    h.peers.get_mut(&G.0).unwrap().motion_due = at + Duration::from_millis(50);
    live(&mut h, player_frame(1, false), at);
    assert!(packets(&mut h, at).is_empty());
    assert_eq!(h.peers[&G.0].live.len(), 1);
    enqueue(&mut h, 42, at);
    let close = NetMsg::NoitaDisconnected;
    h.queue(None, protocol::encode(&close), close.traffic_kind(), true, at);
    assert_eq!(h.peers[&G.0].live_bytes, 0);
    let mut got = Vec::new();
    for ms in [8, 60] {
        let t = at + Duration::from_millis(ms);
        for wire in packets(&mut h, t) {
            got.extend(g.receive(H, &wire, t));
        }
    }
    assert!(matches!(
        got.as_slice(),
        [Event::Message(H, NetMsg::ModRaw { data }), Event::Message(H, NetMsg::NoitaDisconnected)]
            if data.as_slice() == [42]
    ));
    // Closing a game does not close the stream. A new edge can pass.
    let t = at + Duration::from_millis(75);
    live(&mut h, player_frame(2, true), t);
    let after: Vec<_> = packets(&mut h, t)
        .into_iter()
        .flat_map(|p| g.receive(H, &p, t))
        .collect();
    assert!(matches!(
        after.as_slice(),
        [Event::Message(H, NetMsg::PlayerFrame { data })] if data[76] == 2
    ));
}

#[test]
fn game_close_removes_only_unsent_character_state() {
    let start = Instant::now();
    let (mut h, _) = pair(start);
    let at = start + Duration::from_millis(100);
    live(&mut h, player_frame(1, true), at);
    live(&mut h, player_frame(2, false), at);
    live(&mut h, NetMsg::PlayerPosition(7, 11, false, false), at);
    let other = NetMsg::ModRaw { data: vec![9] };
    let expected = protocol::encode(&other);
    live(&mut h, other, at);
    assert_eq!(h.peers[&G.0].live.len(), 4);
    let old = h.peers[&G.0].old_live;
    let close = NetMsg::NoitaDisconnected;
    h.queue(None, protocol::encode(&close), close.traffic_kind(), true, at);
    let stream = &h.peers[&G.0];
    assert_eq!(stream.live.len(), 1);
    assert_eq!(stream.live.front().unwrap().data.as_slice(), expected.as_slice());
    assert_eq!(stream.live_bytes, expected.len());
    assert_eq!(stream.old_live, old + 3);
}

#[test]
fn fresh_motion_with_one_old_ack_cannot_thaw_the_other_direction() {
    for silence in [true, false] {
        let start = Instant::now();
        let (mut h, mut g) = pair(start);
        let at = start + Duration::from_millis(100);
        let mut frames = vec![];
        for value in 1..=3 {
            enqueue(&mut g, value, at);
            frames.extend(packets(&mut g, at));
        }
        assert_eq!(frames.len(), 3);
        // One transaction reached the host just before the cut. Hold
        // back its ACK and leave the next two transactions in flight.
        assert_eq!(application(h.receive(G, &frames[0], at)), [1]);
        if !silence {
            // A working downlink does not prove that our uplink works.
            let mut ack = h.peers[&G.0].header(h.local, h.run, Kind::Ack, 0);
            ack.ack = 0;
            for n in 1..=29 {
                assert!(
                    g.receive(H, &ack.write(&[]), at + Duration::from_secs(n))
                        .is_empty()
                );
            }
        }
        let back = at + Duration::from_secs(30);
        assert!(g.game_stats(back, true).recovering);
        let motion = h.peers[&G.0]
            .header(h.local, h.run, Kind::Realtime, 1)
            .send_record(&protocol::encode(&NetMsg::PlayerPosition(
                11, 12, false, true,
            )));
        assert_eq!(g.receive(H, &motion, back).len(), 1);
        assert_eq!(g.peers[&H.0].flight.len(), 2);
        assert!(
            g.game_stats(back, true).recovering && !g.can_attach_at(back),
            "One delayed prefix acknowledgement prematurely resumed the guest"
        );
        // New admissions cannot turn a fixed boundary into a moving one.
        enqueue(&mut g, 4, back);
        let _ = packets(&mut g, back);
        assert!(g.peers[&H.0].tx > 4);
        for n in 1..=2 {
            let tick = back + Duration::from_millis(n as u64 * 250);
            assert_eq!(application(h.receive(G, &frames[n], tick)), [n as u8 + 1]);
            let ack = h.peers[&G.0]
                .header(h.local, h.run, Kind::Ack, 0)
                .write(&[]);
            for _ in 0..2 {
                assert!(g.receive(H, &ack, tick).is_empty());
                assert_eq!(g.game_stats(tick, true).recovering, n == 1);
                assert_eq!(g.can_attach_at(tick), n == 2);
            }
        }
        assert_eq!(g.peers[&H.0].flight.len(), 1);
        assert!(!g.stats(back + HEARTBEAT).recovering);
    }
}

#[test]
fn a_second_outage_must_cover_new_flight_even_before_the_first_has_cleared() {
    for second in ["quiet", "reconnect", "downlink-only"] {
        let start = Instant::now();
        let (mut h, mut g) = pair(start);
        let at = start + Duration::from_millis(100);
        let mut frames = Vec::new();
        for n in 1..=3 {
            enqueue(&mut g, n, at);
            frames.extend(packets(&mut g, at));
        }
        assert_eq!(frames.len(), 3);
        assert_eq!(application(h.receive(G, &frames[0], at)), [1]);
        let back = at + SILENCE;
        let ack1 = h.peers[&G.0]
            .header(h.local, h.run, Kind::Ack, 0)
            .write(&[]);
        assert!(g.receive(H, &ack1, back).is_empty());
        assert!(!g.can_attach_at(back));
        // Records 2 and 3 arrived, but their ACKs have not yet returned.
        for (i, data) in frames.iter().enumerate().skip(1) {
            assert_eq!(application(h.receive(G, data, back)), [i as u8 + 1]);
        }
        enqueue(&mut g, 4, back);
        let tail = packets(&mut g, back);
        assert_eq!(g.peers[&H.0].tx, 5);
        let (kind, second_back) = match second {
            "quiet" => (Kind::Realtime, back + SILENCE + HEARTBEAT),
            "reconnect" => {
                assert!(g.connected(H, back + HEARTBEAT));
                (Kind::Welcome, back + HEARTBEAT)
            }
            _ => {
                // Inbound traffic continues but no new ACKs for nine seconds.
                for n in 1..=8 {
                    assert!(
                        g.receive(H, &ack1, back + Duration::from_secs(n))
                            .is_empty()
                    );
                }
                // During this same stall later admissions are not part of
                // the captured prefix. No new silence or ACK progress yet.
                let late = back + Duration::from_millis(8500);
                assert_eq!(g.peers[&H.0].resume_through, 4);
                enqueue(&mut g, 5, late);
                for tick in 0..40 {
                    let _ = packets(&mut g, late + Duration::from_millis(tick * 10));
                    if g.peers[&H.0].tx == 6 {
                        break;
                    }
                }
                assert_eq!(g.peers[&H.0].tx, 6);
                let again = late + Duration::from_millis(400);
                assert!(g.receive(H, &ack1, again).is_empty());
                assert_eq!(g.peers[&H.0].resume_through, 4);
                (Kind::Realtime, back + Duration::from_secs(9))
            }
        };
        let old = h.peers[&G.0].header(h.local, h.run, kind, 1);
        let data = if kind == Kind::Realtime {
            old.send_record(&protocol::encode(&NetMsg::PlayerPosition(
                11, 12, false, true,
            )))
        } else {
            old.write(&[])
        };
        let _ = g.receive(H, &data, second_back);
        assert!(g.peers[&H.0].ready);
        assert_eq!(g.peers[&H.0].first_pending(), 4);
        assert!(
            !g.can_attach_at(second_back),
            "{second} resumed on ACK3 without ACK4"
        );
        let delivered: Vec<_> = tail
            .iter()
            .chain(&tail)
            .flat_map(|data| application(h.receive(G, data, second_back)))
            .collect();
        assert_eq!(delivered, [4]);
        let ack4 = h.peers[&G.0]
            .header(h.local, h.run, Kind::Ack, 0)
            .write(&[]);
        assert!(g.receive(H, &ack4, second_back).is_empty());
        assert!(g.can_attach_at(second_back));
    }
}
