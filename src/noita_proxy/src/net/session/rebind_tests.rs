use super::*;

// Lose the host's directed confirmation, then the entire pending seat.
// The guest still has a proposal, the host now has only an SDK identity.
fn lose_pending_seat(h: &mut Session, g: &mut Session, at: Instant) -> (Vec<u8>, Vec<u8>) {
    assert!(g.request_rebind(333, at));
    let request = packets(g, at).remove(0);
    assert!(matches!(
        h.receive(G, &request, at).as_slice(),
        [Event::Withdrawn(G)]
    ));
    let lost = packets(h, at).remove(0);
    assert_eq!(Header::parse(&lost).unwrap().0.target, 333);
    g.pause();
    assert!(!h.disconnected(G)); // no second withdrawal
    let now = at + HEARTBEAT;
    assert!(h.connected(G, now) && g.connected(H, now));
    assert_eq!(packets(g, now).remove(0), request);
    assert!(h.receive(G, &request, now).is_empty());
    assert_eq!(h.peers[&G.0].remote, 0);
    let discovery = packets(h, now).remove(0);
    let header = Header::parse(&discovery).unwrap().0;
    assert_eq!((header.kind, header.target), (Kind::Hello, 0));
    (request, discovery)
}

#[test]
fn losing_the_pending_seat_requires_a_fresh_directed_handshake_without_replay() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + HEARTBEAT;
    enqueue(&mut h, 5, at);
    enqueue(&mut g, 9, at);
    let old_h = packets(&mut h, at).remove(0);
    let old_g = packets(&mut g, at).remove(0);
    assert_eq!(application(g.receive(H, &old_h, at)), [5]);
    assert_eq!(application(h.receive(G, &old_g, at)), [9]);
    let (request, discovery) = lose_pending_seat(&mut h, &mut g, at);
    let mut now = at + HEARTBEAT;
    let original = Header::parse(&discovery).unwrap().0;
    for (field, mut bad) in [original; 5].into_iter().enumerate() {
        match field {
            0 => bad.sender += 1,
            1 => bad.run.session += 1,
            2 => bad.run.epoch += 1,
            3 => bad.sequence += 1,
            _ => bad.ack += 1,
        }
        assert!(g.receive(H, &bad.write(&[]), now).is_empty());
        now += HELLO_INTERVAL;
        assert_eq!(packets(&mut g, now).remove(0), request);
    }

    // Drop the first introduction too. A repeated discovery must work,
    // but cannot change the local ID, announce the guest or open the game.
    assert!(g.receive(H, &discovery, now).is_empty());
    now += HELLO_INTERVAL;
    let lost = packets(&mut g, now).remove(0);
    let again = packets(&mut h, now).remove(0);
    assert_eq!(again, discovery);
    assert!(g.receive(H, &again, now).is_empty());
    now += HELLO_INTERVAL;
    let intro = packets(&mut g, now).remove(0);
    assert_eq!(intro, lost);
    let offer = Header::parse(&intro).unwrap().0;
    assert_eq!(
        (offer.kind, offer.sender, offer.target),
        (Kind::Hello, 333, 0)
    );
    assert_eq!((offer.run, offer.sequence, offer.ack), (h.run, 1, 0));
    for frame in [&intro, &intro, &request, &old_g] {
        assert!(h.receive(G, frame, now).is_empty());
        assert!(!h.peers[&G.0].announced);
    }
    let reply = packets(&mut h, now);
    assert_eq!(reply.len(), 2);
    let (welcome, directed) = (&reply[0], &reply[1]);
    assert_eq!(Header::parse(welcome).unwrap().0.kind, Kind::Welcome);
    assert!(g.receive(H, welcome, now).is_empty());
    assert_eq!(g.local, 200);
    assert!(g.rebind.is_some() && !g.can_attach_at(now));
    assert!(matches!(
        g.receive(H, directed, now).as_slice(),
        [Event::Connected(H)]
    ));
    assert_eq!(g.local, 333);
    assert!(!g.can_attach_at(now)); // still missing the host roster
    let proof = packets(&mut g, now).remove(0);
    assert!(matches!(
        h.receive(G, &proof, now).as_slice(),
        [Event::Connected(G)]
    ));
    assert!(h.receive(G, &proof, now).is_empty());
    assert!(handshake(&mut h, &mut g, now).is_empty());
    now += Duration::from_millis(100);
    assert!(g.can_attach_at(now));
    assert!(h.receive(G, &old_g, now).is_empty());
    assert!(g.receive(H, &old_h, now).is_empty());
    assert!(h.receive(G, &request, now).is_empty());
    enqueue(&mut g, 12, now);
    let fresh = packets(&mut g, now).remove(0);
    assert_eq!(application(h.receive(G, &fresh, now)), [12]);
    assert!(h.receive(G, &fresh, now).is_empty());
    assert!(!h.stats(now).failed && !g.stats(now).failed);
}

#[test]
fn unconfirmed_rebind_discovery_respects_lobby_closure_kick_and_ban() {
    let start = Instant::now();
    for rule in ["closed", "kick", "ban"] {
        for before in [true, false] {
            let (mut h, mut g) = pair(start);
            let at = start + HEARTBEAT;
            let (request, discovery) = lose_pending_seat(&mut h, &mut g, at);
            let now = at + 2 * HEARTBEAT;
            assert!(g.receive(H, &discovery, now).is_empty());
            let intro = packets(&mut g, now).remove(0);
            if !before {
                assert!(h.receive(G, &intro, now).is_empty());
                assert_eq!(h.peers[&G.0].remote, 333);
            }
            let revoked = match rule {
                "closed" => h.moderate(&[], &[], true, now),
                "kick" => h.moderate(&[G], &[], false, now),
                _ => h.moderate(&[], &[G], false, now),
            };
            assert_eq!(revoked, [(G, false)]);
            assert!(h.receive(G, &request, now).is_empty());
            assert!(h.receive(G, &intro, now).is_empty());
            let refusal = packets(&mut h, now).remove(0);
            assert!(matches!(
                g.receive(H, &refusal, now).as_slice(),
                [Event::Removed]
            ));
            assert!(!h.connected(G, now) && !g.can_attach_at(now));
            assert!(packets(&mut g, now + HEARTBEAT).is_empty());
        }
    }
}

#[test]
fn broken_history_fences_old_packets_and_handles_lost_request_and_confirmation() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let initial = h.run;
    let now = start + Duration::from_secs(2);
    enqueue(&mut g, 77, now);
    enqueue(&mut h, 88, now);
    let stale_g = packets(&mut g, now).remove(0);
    let stale_h = packets(&mut h, now).remove(0);
    h.peers.get_mut(&G.0).unwrap().fault = Some(Fault::Capacity);
    let mut fail = Vec::new();
    let host_events = h.poll(now, |_, frame, _, _| {
        fail.push(frame);
        true
    });
    assert!(matches!(
        host_events.as_slice(),
        [Event::Failed(G, Fault::Capacity)]
    ));
    assert_eq!(Header::parse(&fail[0]).unwrap().0.kind, Kind::Resync);
    g.connected(H, now);
    g.receive(H, &fail[0], now);
    assert!(matches!(
        &g.poll(now, |_, _, _, _| true)[..],
        [Event::Failed(H, Fault::History)]
    ));
    assert!(g.request_rebind(333, now));
    assert!(!g.request_rebind(444, now));
    assert!(!g.can_attach_at(now) && g.stats(now).recovering);
    assert!(g.receive(H, &stale_h, now).is_empty());
    let request = packets(&mut g, now).remove(0);
    assert_eq!(Header::parse(&request).unwrap().0.kind, Kind::Rebind);
    g.pause();
    assert!(packets(&mut g, now + HEARTBEAT).is_empty());
    let now = now + HEARTBEAT;
    g.connected(H, now);
    let retry = packets(&mut g, now).remove(0);
    assert_eq!(request, retry);
    assert!(matches!(
        &h.receive(G, &retry, now)[..],
        [Event::Withdrawn(G)]
    ));
    assert!(h.receive(G, &retry, now).is_empty());
    assert!(h.receive(G, &stale_g, now).is_empty());
    assert!(h.moderate(&[], &[], true, now).is_empty());
    let hello = packets(&mut h, now).remove(0);
    let mut invalid = Header::parse(&hello).unwrap().0;
    assert_eq!(invalid.target, 333);
    invalid.ack = 5;
    assert!(g.receive(H, &invalid.write(&[]), now).is_empty());
    assert_eq!(g.local, 200);
    let t = now + HEARTBEAT;
    // Intentionally lose the first valid confirmation. Repeated host
    // Hello reaches the new instance even if the request was duplicated.
    handshake(&mut h, &mut g, t);
    assert!(g.can_attach_at(t + Duration::from_millis(80)));
    assert_eq!(g.local, 333);
    assert_eq!((h.run, g.run), (initial, initial));
    assert!(g.receive(H, &stale_h, t).is_empty());
    assert!(g.receive(H, &fail[0], t).is_empty());
    assert!(h.receive(G, &stale_g, t).is_empty());
    assert!(h.receive(G, &request, t).is_empty());
    assert!(h.moderate(&[], &[], true, t).is_empty());
    assert!(!h.stats(t).failed && !g.stats(t).failed);
    assert_eq!(h.stats(t).bytes + g.stats(t).bytes, 0);
    enqueue(&mut h, 55, t);
    let fresh = packets(&mut h, t).remove(0);
    assert_eq!(application(g.receive(H, &fresh, t)), [55]);
    assert!(application(g.receive(H, &fresh, t)).is_empty());
}

#[test]
fn rebind_cannot_override_a_kick_a_ban_or_incompatible_versions() {
    let start = Instant::now();
    for before in [true, false] {
        let (mut h, mut g) = pair(start);
        let now = start + HEARTBEAT;
        assert!(g.request_rebind(888, now));
        let req = packets(&mut g, now).remove(0);
        if !before {
            h.receive(G, &req, now);
        }
        assert_eq!(h.moderate(&[G], &[G], false, now), [(G, before)]);
        assert!(h.receive(G, &req, now).is_empty());
        let reply = packets(&mut h, now).remove(0);
        assert!(matches!(
            g.receive(H, &reply, now).as_slice(),
            [Event::Removed]
        ));
        assert!(packets(&mut g, now + HEARTBEAT).is_empty());
        assert!(!g.connected(H, now));
        assert!(!h.connected(G, now));
    }
    let (mut h, mut g) = pair(start);
    assert!(!h.request_rebind(300, start));
    for n in [0, g.local, h.local] {
        assert!(!g.request_rebind(n, start));
    }
    g.peers.get_mut(&H.0).unwrap().fault = Some(Fault::Features);
    assert!(!g.request_rebind(300, start));
}

#[test]
fn a_new_epoch_wins_over_a_concurrent_request_on_either_instance() {
    let now = Instant::now();
    for switched in [true, false] {
        let (mut h, mut g) = pair(now);
        h.enter_biome(1, now);
        g.enter_biome(1, now);
        handshake(&mut h, &mut g, now + Duration::from_millis(100));
        let now = now + Duration::from_secs(2);
        assert!(g.request_rebind(888, now));
        let req = packets(&mut g, now).remove(0);
        if switched {
            h.receive(G, &req, now);
        }
        h.new_run(now);
        handshake(&mut h, &mut g, now + HEARTBEAT);
        assert_eq!(h.run.epoch, 2);
        assert_eq!(g.generation(), 0, "guest inherited NG+ across an epoch");
        assert_eq!(g.expected_biome(0), 0);
        assert!(g.can_attach_at(now + HEARTBEAT + Duration::from_millis(80)));
        assert_eq!(g.local, if switched { 888 } else { 200 });
        assert!(h.receive(G, &req, now).is_empty());
        assert_eq!(h.peers[&G.0].remote, g.local);
    }
}

// The guest still has the old run. The host actually dropped this seat,
// then re-admitted the same transport identity to the still-open lobby.
// A first addressed Hello cannot resume the missing transcript.
#[test]
fn readmitted_guest_with_a_lost_host_stream_can_get_a_fresh_offer_once() {
    let start = Instant::now();
    for banned in [false, true] {
        let (mut h, mut g) = pair(start);
        let t = start + Duration::from_secs(2);
        enqueue(&mut h, 5, t);
        enqueue(&mut g, 9, t);
        let stale = packets(&mut g, t).remove(0);
        let old_host = packets(&mut h, t).remove(0);
        assert_eq!(application(g.receive(H, &old_host, t)), [5]);
        assert_eq!(application(h.receive(G, &stale, t)), [9]);
        handshake(&mut h, &mut g, t + HEARTBEAT);
        g.pause();
        assert!(h.disconnected(G));
        let now = t + Duration::from_secs(16);
        assert!(h.connected(G, now));
        assert!(g.connected(H, now));
        let hello = packets(&mut g, now).remove(0);
        let header = Header::parse(&hello).unwrap().0;
        assert!(header.sequence > 1 && header.ack > 0);
        assert!(h.receive(G, &hello, now).is_empty());
        let mut notices = Vec::new();
        let failures = h.poll(now, |_, frame, _, _| {
            notices.push(frame);
            true
        });
        assert!(matches!(
            failures.as_slice(),
            [Event::Failed(G, Fault::History)]
        ));
        assert_eq!(Header::parse(&notices[0]).unwrap().0.kind, Kind::Resync);
        g.receive(H, &notices[0], now);
        assert!(matches!(
            g.poll(now, |_, _, _, _| true).as_slice(),
            [Event::Failed(H, Fault::History)]
        ));
        assert!(g.request_rebind(333, now));
        assert!(!g.can_attach_at(now));
        let req = packets(&mut g, now).remove(0);
        let mut wrong = Header::parse(&req).unwrap().0;
        wrong.sender += 1;
        assert!(h.receive(G, &wrong.write(&[]), now).is_empty());
        assert_eq!(h.peers[&G.0].remote, 200);
        if banned {
            assert_eq!(h.moderate(&[], &[G], false, now), [(G, false)]);
            assert!(h.receive(G, &req, now).is_empty());
            assert!(!h.connected(G, now));
            continue;
        }
        // The old seat was already removed. No second departure event.
        assert!(h.receive(G, &req, now).is_empty());
        assert_eq!(h.peers[&G.0].remote, 333);
        assert!(!h.peers[&G.0].announced);
        assert!(h.receive(G, &req, now).is_empty());
        assert!(h.receive(G, &stale, now).is_empty());
        assert!(g.receive(H, &old_host, now).is_empty());
        handshake(&mut h, &mut g, now + HEARTBEAT);
        assert!(g.can_attach_at(now + HEARTBEAT + Duration::from_millis(80)));
        assert_eq!(g.local, 333);
        assert!(h.receive(G, &stale, now + HEARTBEAT).is_empty());
        enqueue(&mut g, 12, now + 2 * HEARTBEAT);
        let fresh = packets(&mut g, now + 2 * HEARTBEAT).remove(0);
        assert_eq!(application(h.receive(G, &fresh, now + 2 * HEARTBEAT)), [12]);
        assert!(h.receive(G, &fresh, now + 2 * HEARTBEAT).is_empty());
    }
}
