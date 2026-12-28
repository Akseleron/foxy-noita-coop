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
                resumed += events.iter().filter(|e| matches!(e, Event::Resumed(H))).count();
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
