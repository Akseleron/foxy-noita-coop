use super::*;
const H: OmniPeerId = OmniPeerId(7);
const G: OmniPeerId = OmniPeerId(9);
// Initial identities assigned by pair(). Long-form control records
// carry their own context. Data records have to match the pair exactly.
fn from_host(data: &[u8]) -> Result<(Header, &[u8]), Fault> {
    Header::parse_record(
        data,
        Run {
            session: 777,
            epoch: 1,
        },
        100,
        200,
    )
}

fn packets(session: &mut Session, now: Instant) -> Vec<Vec<u8>> {
    let mut output = Vec::new();
    let events = session.poll(now, |_, frame, _, _| {
        output.push(frame);
        true
    });
    assert!(events.is_empty(), "{events:?}");
    output
}
fn handshake(h: &mut Session, g: &mut Session, now: Instant) -> Vec<u8> {
    let mut received = Vec::new();
    for tick in 0..8 {
        let t = now + Duration::from_millis(tick * 10);
        let a = packets(h, t);
        let b = packets(g, t);
        for raw in a {
            received.extend(application(g.receive(H, &raw, t)));
        }
        for raw in b {
            h.receive(G, &raw, t);
        }
    }
    assert!(h.peers[&G.0].ready && g.peers[&H.0].ready);
    assert_eq!(h.run, g.run);
    received
}
fn pair(now: Instant) -> (Session, Session) {
    let mut h = Session::new(H, true, 100, 777);
    let mut g = Session::new(H, false, 200, 0);
    h.connected(G, now);
    g.connected(H, now);
    handshake(&mut h, &mut g, now);
    (h, g)
}
fn enqueue(s: &mut Session, n: u8, now: Instant) {
    s.queue(
        None,
        protocol::encode(&NetMsg::ModRaw { data: vec![n] }),
        "lua_rpc",
        true,
        now,
    );
}
fn application(events: Vec<Event>) -> Vec<u8> {
    events
        .into_iter()
        .filter_map(|e| match e {
            Event::Message(_, NetMsg::ModRaw { data }) => Some(data[0]),
            _ => None,
        })
        .collect()
}
#[test]
fn reconnect_replays_only_unconfirmed_data_and_lost_ack_is_idempotent() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let t = start + Duration::from_millis(100);
    let mut batch = Vec::new();
    for n in 1..=3 {
        enqueue(&mut h, n, t);
        // Each loss position requires a separate transport frame.
        batch.extend(packets(&mut h, t));
    }
    assert_eq!(batch.len(), 3);
    assert_eq!(application(g.receive(H, &batch[0], t)), [1]);
    assert!(application(g.receive(H, &batch[2], t)).is_empty());
    assert!(application(g.receive(H, &batch[0], t)).is_empty());
    let t = t + Duration::from_secs(5);
    h.connected(G, t);
    g.connected(H, t);
    let mut events = handshake(&mut h, &mut g, t);
    assert_eq!(events, [2, 3]);
    for tick in 1..=10 {
        let now = t + Duration::from_secs(tick);
        for raw in packets(&mut h, now) {
            events.extend(application(g.receive(H, &raw, now)));
        }
        for raw in packets(&mut g, now) {
            h.receive(G, &raw, now);
        }
    }
    assert_eq!(events, [2, 3]);
    assert_eq!(h.stats(t + Duration::from_secs(11)).bytes, 0);
}
#[test]
fn old_run_and_non_host_new_epoch_are_ignored_even_with_identical_seed() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let now = start + Duration::from_millis(100);
    enqueue(&mut h, 1, now);
    let old = packets(&mut h, now).remove(0);
    let mut stale = from_host(&old).unwrap().0;
    stale.kind = Kind::Hello;
    stale.run.epoch = 99;
    stale.sender = 900;
    g.connected(OmniPeerId(17), now);
    assert!(g.receive(OmniPeerId(17), &stale.write(&[]), now).is_empty());
    assert_eq!(g.run.epoch, 1);
    g.disconnected(OmniPeerId(17));
    h.new_run(now);
    enqueue(&mut h, 2, now);
    let mut observed = Vec::new();
    for tick in 0..12 {
        let t = now + Duration::from_millis(tick * 250);
        for raw in packets(&mut h, t) {
            observed.extend(application(g.receive(H, &raw, t)));
        }
        for raw in packets(&mut g, t) {
            h.receive(G, &raw, t);
        }
    }
    assert_eq!(g.run.epoch, 2);
    assert!(g.receive(H, &old, now).is_empty());
    assert_eq!(observed, [2]);
}
#[test]
fn mixed_versions_cannot_enter_and_no_capacity_failure_is_hidden() {
    let now = Instant::now();
    let mut g = Session::new(H, false, 2, 0);
    g.connected(H, now);
    g.receive(H, &protocol::encode(&NetMsg::Welcome), now);
    let events = g.poll(now, |_, _, _, _| true);
    assert!(matches!(
        events.as_slice(),
        [Event::Failed(H, Fault::Version)]
    ));
    let (mut h, _) = pair(now);
    h.queue(None, vec![0; MAX_BODY + 1], "lua_rpc", true, now);
    let events = h.poll(now, |_, _, _, _| true);
    assert!(matches!(
        events.as_slice(),
        [Event::Failed(G, Fault::Capacity)]
    ));
}
#[test]
fn sizeable_payload_survives_fragmentation_and_is_delivered_once() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let mut state = 1u32;
    let data: Vec<_> = (0..650_000)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        })
        .collect();
    let wire = protocol::encode(&NetMsg::ModRaw { data: data.clone() });
    assert!(wire.len() > 512 * 1024);
    h.queue(None, wire, "lua_rpc", true, now);
    let mut got = 0;
    for tick in 1..=30 {
        let t = now + Duration::from_millis(tick * 100);
        for raw in packets(&mut h, t) {
            assert!(raw.len() <= protocol::MAX_FRAME);
            for _ in 0..2 {
                for event in g.receive(H, &raw, t) {
                    if let Event::Message(_, NetMsg::ModRaw { data: received }) = event {
                        assert_eq!(data, received);
                        got += 1;
                    }
                }
            }
        }
        for raw in packets(&mut g, t + ACK_DELAY) {
            h.receive(G, &raw, t + ACK_DELAY);
        }
    }
    assert_eq!(got, 1);
    assert_eq!(h.stats(now).count, 0);
}

#[test]
fn application_progress_continues_with_a_permanent_backlog_and_an_ack_each_second() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let mut delivered = 0;
    // One record deliberately fills more than half of a batch. Even after
    // packing was introduced the queue cannot drain two records per send.
    let enqueue_large = |s: &mut Session, n: u8, at: Instant| {
        let mut data: Vec<u8> = (0..1100).map(|i| (i * 37) as u8).collect();
        data[0] = n;
        s.queue(
            None,
            protocol::encode(&NetMsg::ModRaw { data }),
            "lua_rpc",
            true,
            at,
        );
    };
    enqueue_large(&mut h, 0, now);
    for second in 1..=1201 {
        let t = now + Duration::from_secs(second);
        if second <= 1200 {
            enqueue_large(&mut h, second as u8, t);
        }
        let mut budget = 1;
        let events = h.poll(t, |_, frame, _, _| {
            if budget == 0 {
                return false;
            }
            budget -= 1;
            let messages = application(g.receive(H, &frame, t));
            assert_eq!(messages, [delivered as u8]);
            delivered += 1;
            true
        });
        assert!(events.is_empty());
        for raw in packets(&mut g, t + ACK_DELAY) {
            h.receive(G, &raw, t + ACK_DELAY);
        }
        let stats = h.stats(t + ACK_DELAY);
        assert!(!stats.failed);
        assert_eq!(stats.count, usize::from(second < 1201));
        assert!(stats.age <= Duration::from_millis(100));
    }
    assert_eq!(delivered, 1201);
}

#[test]
fn detached_game_waits_for_current_roster_even_on_a_healthy_stream() {
    let start = Instant::now();
    let cold = Session::new(H, false, 200, 0);
    assert!(!cold.can_attach_at(start));
    assert!(!cold.game_stats(start, false).recovering);

    let (mut h, mut g) = pair(start);
    let now = start + Duration::from_millis(100);
    assert!(h.can_attach_at(now) && !h.game_stats(now, false).recovering);
    assert!(g.can_attach_at(now) && !g.game_stats(now, false).recovering);

    // The host handshake may complete before the new roster arrives.
    // An existing game does not need to restart in this window.
    g.members.reset_run(false);
    assert!(!g.stats(now).recovering && !g.game_stats(now, true).recovering);
    assert!(!g.can_attach_at(now) && g.game_stats(now, false).recovering);
    let peer = h.peers.get_mut(&G.0).unwrap();
    peer.roster_ack = 0;
    peer.roster_due = now;
    for frame in packets(&mut h, now) {
        g.receive(H, &frame, now);
    }
    assert!(g.can_attach_at(now) && !g.game_stats(now, false).recovering);
}

#[test]
fn new_bridge_waits_for_live_host_after_ten_minute_outage() {
    let start = Instant::now();
    for suspended in [false, true] {
        let (mut h, mut g) = pair(start);
        let last = g.peers[&H.0].last_receive;
        let run = g.run;
        assert!(g.can_attach_at(last));
        if suspended {
            g.suspend(H);
            assert!(!g.can_attach_at(last));
        } else {
            assert!(g.can_attach_at(last + SILENCE - Duration::from_millis(1)));
        }
        assert!(!g.can_attach_at(last + SILENCE));
        let now = last + Duration::from_secs(600);
        assert!(h.can_attach_at(now));
        assert!(!g.can_attach_at(now));
        assert!(g.stats(now).recovering);
        assert!(g.members.confirmed());
        assert_eq!(g.peers[&H.0].ready, !suspended);

        // A live host frame must still reach a previously attached game.
        // A suspended path instead needs its normal transport handshake.
        enqueue(&mut h, 42, now);
        let batch = packets(&mut h, now);
        assert!(!batch.is_empty());
        let mut delivered = Vec::new();
        for wire in &batch {
            assert!(g.receive(OmniPeerId(17), wire, now).is_empty());
            assert!(!g.can_attach_at(now));
        }
        for wire in &batch {
            delivered.extend(application(g.receive(H, wire, now)));
        }
        if suspended {
            assert!(delivered.is_empty());
            assert!(!g.can_attach_at(now));
            assert!(g.connected(H, now) && h.connected(G, now));
            assert!(!g.can_attach_at(now));
            delivered = handshake(&mut h, &mut g, now);
        }
        assert_eq!(delivered, [42]);
        assert!(g.can_attach_at(now + Duration::from_millis(80)));
        assert_eq!(g.run, run);
    }
}

#[test]
fn silence_then_a_reliable_hole_stays_frozen_through_partial_replay_and_handshake() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    let mut frames = Vec::new();
    for n in 1..=4 {
        enqueue(&mut h, n, at);
        frames.extend(packets(&mut h, at));
    }
    assert_eq!(frames.len(), 4);
    assert_eq!(application(g.receive(H, &frames[0], at)), [1]);
    let now = at + Duration::from_secs(5);
    let assert_frozen = |g: &Session| {
        assert!(g.stats(now).recovering && g.game_stats(now, false).recovering);
        assert!(!g.can_attach_at(now));
    };
    assert_frozen(&g);
    // Frame 4 proves that a suffix is missing. Frame 3 cannot lower
    // that bound and a heartbeat cannot make the suffix safe.
    for i in [3, 0, 2, 2] {
        assert!(g.receive(H, &frames[i], now).is_empty());
        assert_frozen(&g);
    }
    let control = |kind, seq| h.peers[&G.0].header(h.local, h.run, kind, seq).write(&[]);
    assert!(g.receive(H, &control(Kind::Ack, 0), now).is_empty());
    assert_frozen(&g);
    assert_eq!(application(g.receive(H, &frames[1], now)), [2]);
    assert_frozen(&g);
    g.suspend(H);
    assert!(g.connected(H, now));
    assert!(matches!(
        g.receive(H, &control(Kind::Welcome, 1), now).as_slice(),
        [Event::Resumed(H)]
    ));
    assert_frozen(&g);
    assert_eq!(application(g.receive(H, &frames[2], now)), [3]);
    assert_frozen(&g);
    assert_eq!(application(g.receive(H, &frames[3], now)), [4]);
    assert!(g.receive(H, &frames[3], now).is_empty());
    assert!(g.can_attach_at(now) && !g.stats(now).recovering);
}

#[test]
fn stale_replays_do_not_thaw_but_progress_does_not_require_an_empty_queue() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    enqueue(&mut h, 5, at);
    let ordered = packets(&mut h, at).remove(0);
    let position = NetMsg::PlayerPosition(1, 2, false, true);
    let live = h.peers[&G.0]
        .header(h.local, h.run, Kind::Realtime, 1)
        .send_record(&protocol::encode(&position));
    assert_eq!(application(g.receive(H, &ordered, at)), [5]);
    assert_eq!(g.receive(H, &live, at).len(), 1);
    let now = at + Duration::from_secs(5);
    for duplicate in [&ordered, &live] {
        assert!(g.receive(H, duplicate, now).is_empty());
        assert!(!g.can_attach_at(now) && g.stats(now).recovering);
    }
    // A sequence beyond the entire sender window must not create
    // an impossible dependency on future data.
    let (mut header, body) = from_host(&ordered).unwrap();
    header.sequence = u64::MAX;
    assert!(g.receive(H, &header.write(body), now).is_empty());
    assert!(!g.can_attach_at(now));
    enqueue(&mut g, 6, now);
    for frame in packets(&mut g, now) {
        h.receive(G, &frame, now);
    }
    enqueue(&mut g, 7, now);
    let retry = now + Duration::from_secs(9);
    let mut heartbeat = h.peers[&G.0].header(h.local, h.run, Kind::Ack, 0);
    assert_eq!(heartbeat.ack, 1);
    heartbeat.ack = 0;
    g.receive(H, &heartbeat.write(&[]), retry);
    assert!(!g.can_attach_at(retry) && g.stats(retry).recovering);
    // Even a duplicate payload can carry a new cumulative ACK.
    let replay = h.peers[&G.0].header(h.local, h.run, Kind::Reliable, 1);
    assert!(g.receive(H, &replay.send_record(body), retry).is_empty());
    assert_eq!(g.stats(retry).count, 1);
    assert!(g.can_attach_at(retry) && !g.stats(retry).recovering);
}

#[test]
fn a_blackout_pauses_instead_of_kicking_and_an_ack_lost_after_commit_is_safe() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let start = now + Duration::from_secs(1);
    enqueue(&mut g, 5, start);
    let raw = packets(&mut g, start).remove(0);
    assert_eq!(application(h.receive(G, &raw, start)), [5]);
    // Lose the acknowledgement. The rest of the transaction is not yet admitted.
    g.pause();
    h.suspend(G);
    enqueue(&mut g, 6, start);
    enqueue(&mut g, 7, start);
    for second in [4, 30, 120] {
        let t = start + Duration::from_secs(second);
        let state = g.stats(t);
        assert!(state.recovering && !state.failed);
        assert_eq!(state.count, 3);
        assert!(packets(&mut g, t).is_empty());
        assert!(h.receive(G, &raw, t).is_empty());
    }
    let t = start + Duration::from_secs(120);
    h.connected(G, t);
    g.connected(H, t);
    let mut delivered = Vec::new();
    for tick in 0..10 {
        let at = t + Duration::from_millis(tick * 20);
        for f in packets(&mut h, at) {
            g.receive(H, &f, at);
        }
        for f in packets(&mut g, at) {
            for _ in 0..2 {
                delivered.extend(application(h.receive(G, &f, at)));
            }
        }
    }
    assert_eq!(delivered, [6, 7]);
    let stats = g.stats(t + Duration::from_millis(200));
    assert!(!stats.recovering && !stats.failed);
    assert_eq!(stats.count, 0);
}

#[test]
fn forgotten_segment_requests_an_ordered_suffix_without_a_two_second_wait_per_item() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let t = now + Duration::from_millis(100);
    let mut batch = Vec::new();
    for n in 1..=31 {
        enqueue(&mut h, n, t);
        // Each loss position requires a separate transport frame.
        batch.extend(packets(&mut h, t));
    }
    let mut got = Vec::new();
    for (i, frame) in batch.iter().enumerate() {
        if i != 3 {
            got.extend(application(g.receive(H, frame, t)));
        }
    }
    assert_eq!(got, [1, 2, 3]);
    for tick in 1..=6 {
        let at = t + Duration::from_millis(tick * 30);
        for raw in packets(&mut g, at) {
            h.receive(G, &raw, at);
        }
        for raw in packets(&mut h, at) {
            got.extend(application(g.receive(H, &raw, at)));
        }
    }
    assert_eq!(got, (1..=31).collect::<Vec<_>>());
    assert_eq!(h.stats(t).count, 0);
    assert_eq!(h.stats(t).retransmits, 28);
}

#[test]
fn refused_batch_and_duplicate_ack_preserve_order_and_malformed_batches_are_atomic() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let at = now + Duration::from_secs(3);
    for n in 1..=16 {
        enqueue(&mut h, n, now);
    }
    assert!(h.poll(at, |_, _, _, _| false).is_empty());
    enqueue(&mut h, 17, at);
    let mut delivered = Vec::new();
    let frames = packets(&mut h, at);
    assert_eq!(frames.len(), 2);
    assert_eq!(from_host(&frames[0]).unwrap().0.kind, Kind::Batch);
    for raw in frames {
        for _ in 0..2 {
            delivered.extend(application(g.receive(H, &raw, at)));
        }
    }
    assert_eq!(delivered, (1..=17).collect::<Vec<_>>());
    let mut broken = vec![2, 1, 0, 0, 0, 1];
    let mut assembly = Assembly::default();
    assert!(
        assembly
            .batch(&lz4_flex::compress_prepend_size(&broken))
            .is_err()
    );
    broken[0] = 255;
    assert!(
        assembly
            .batch(&lz4_flex::compress_prepend_size(&broken))
            .is_err()
    );
    assert!(assembly.batch(&[255, 255, 255, 255]).is_err());
    let _ = assembly
        .accept(&protocol::fragment(&vec![4; protocol::FRAGMENT + 1], 0))
        .unwrap();
    let valid = protocol::encode(&NetMsg::Welcome);
    let (body, _) = protocol::batch([valid.as_slice(), valid.as_slice()].into_iter()).unwrap();
    assert!(assembly.batch(&body).is_err());
}

fn texture(len: usize) -> NetMsg {
    let mut x = 777u32;
    NetMsg::SkinAsset {
        data: (0..len)
            .map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                (x >> 24) as u8
            })
            .collect(),
    }
}

#[test]
fn visual_can_pause_across_an_action_batch_and_a_transport_replacement() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    let asset = texture(84_125);
    let wire = protocol::encode(&asset);
    h.queue(Some(G), wire.clone(), asset.traffic_kind(), true, at);
    for frame in packets(&mut h, at) {
        let header = from_host(&frame).unwrap().0;
        assert_eq!(header.kind, Kind::Visual);
        assert!(frame.len() <= protocol::VISUAL_FRAGMENT + HEADER + 8);
        assert!(g.receive(H, &frame, at).is_empty());
    }
    assert!(h.peers[&G.0].visual_active.is_some());
    for id in 1..=4 {
        enqueue(&mut h, id, at);
    }
    let time = at + Duration::from_millis(55);
    let mut refused = Vec::new();
    h.poll(time, |_, frame, _, _| {
        refused.push(frame);
        false
    });
    assert_eq!(refused.len(), 1);
    assert_eq!(from_host(&refused[0]).unwrap().0.kind, Kind::Batch);
    let mut frames = packets(&mut h, time);
    assert_eq!(frames.len(), 2);
    assert_eq!(refused[0], frames[0]);
    assert_eq!(application(g.receive(H, &frames[0], time)), [1, 2, 3, 4]);
    assert!(g.receive(H, &frames[0], time).is_empty());
    let missing = frames.pop().unwrap();
    assert_eq!(from_host(&missing).unwrap().0.kind, Kind::Visual);
    // Drop the accepted fragment with the previous transport. Its prefix
    // remains in the receiver's assembly and the batch must not run twice.
    h.suspend(G);
    g.suspend(H);
    let resume = time + Duration::from_secs(6);
    h.connected(G, resume);
    g.connected(H, resume);
    let mut completed = 0;
    for tick in 0..250 {
        let now = resume + Duration::from_millis(tick * 20);
        for f in packets(&mut h, now) {
            for event in g.receive(H, &f, now) {
                if let Event::Message(_, msg) = event {
                    assert!(matches!(msg, NetMsg::SkinAsset { .. }));
                    assert_eq!(protocol::encode(&msg), wire);
                    completed += 1;
                }
            }
        }
        for f in packets(&mut g, now) {
            h.receive(G, &f, now);
        }
        assert!(h.peers[&G.0].visual_in_flight <= VISUAL_FLIGHT);
        if completed == 1 && h.stats(now).bytes == 0 {
            break;
        }
    }
    assert_eq!(completed, 1);
    assert_eq!(h.peers[&G.0].visual_in_flight, 0);
    assert_eq!(h.stats(resume + Duration::from_secs(6)).bytes, 0);
}

#[test]
fn visual_cannot_carry_gameplay_or_exhaust_the_action_reserve() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let at = now + Duration::from_secs(1);
    let wire = protocol::encode(&texture(100_000));
    for _ in 0..100 {
        h.queue(None, wire.clone(), "skin_asset", true, at);
    }
    assert!(h.stats(at).skin_retries > 0);
    assert!(h.stats(at).bytes <= SKIN_BACKLOG);
    assert!(!h.stats(at).failed);
    for _ in 0..40 {
        let _ = packets(&mut h, at);
    }
    let stream = &h.peers[&G.0];
    assert!(stream.visual_in_flight <= VISUAL_FLIGHT);
    enqueue(&mut h, 1, at);
    let frames = packets(&mut h, at);
    assert_eq!(frames.len(), 1);
    assert_eq!(from_host(&frames[0]).unwrap().0.kind, Kind::Reliable);
    let malicious = h.peers[&G.0]
        .header(h.local, h.run, Kind::Visual, 1)
        .write(&protocol::fragment(&protocol::encode(&NetMsg::Kick), 0));
    assert!(g.receive(H, &malicious, at).is_empty());
    assert_eq!(g.peers[&H.0].rx, 0);
    assert_eq!(g.peers[&H.0].fault, Some(Fault::Malformed));
}

#[test]
fn identical_gameplay_bytes_remain_fifo_even_when_the_payload_mentions_skins() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let msg = NetMsg::ModRaw {
        data: b"foxy.ew.skin.v1.asset".to_vec(),
    };
    assert!(!msg.visual_only());
    h.queue(None, protocol::encode(&msg), msg.traffic_kind(), true, now);
    enqueue(&mut h, 2, now);
    let mut seen = Vec::new();
    let immediate = packets(&mut h, now);
    assert_eq!(immediate.len(), 1);
    for frame in immediate {
        assert_eq!(from_host(&frame).unwrap().0.kind, Kind::Batch);
        seen.extend(application(g.receive(H, &frame, now)));
    }
    assert_eq!(seen, [b'f', 2]);
    enqueue(&mut h, 3, now);
    let single = packets(&mut h, now);
    assert_eq!(single.len(), 1);
    assert_eq!(from_host(&single[0]).unwrap().0.kind, Kind::Reliable);
    assert_eq!(application(g.receive(H, &single[0], now)), [3]);
}

#[path = "session/long_outage_tests.rs"]
mod long_outage_tests;

#[path = "session/relay_matrix_tests.rs"]
mod relay_matrix_tests;

#[path = "session/membership_tests.rs"]
mod membership_tests;

#[path = "session/rebind_tests.rs"]
mod rebind_tests;

#[test]
fn transport_admission_is_distinct_from_remote_ack_in_stats() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let at = now + Duration::from_secs(2);
    enqueue(&mut h, 7, at);
    let t = at + Duration::from_millis(650);
    h.poll(t, |_, _, _, _| false);
    let refused = h.stats(t);
    assert!(refused.unsent_bytes > 0);
    assert_eq!(refused.unsent_bytes, refused.bytes);
    assert_eq!(refused.unsent_age, Duration::from_millis(650));
    let payload = packets(&mut h, t);
    let admitted = h.stats(t);
    assert_eq!(admitted.unsent_bytes, 0);
    assert_eq!(admitted.unsent_age, Duration::ZERO);
    assert!(admitted.bytes > 0);
    assert_eq!(admitted.age, refused.age);
    for f in payload {
        g.receive(H, &f, t);
    }
    let ack_at = t + Duration::from_millis(200);
    for f in packets(&mut g, ack_at) {
        h.receive(G, &f, ack_at);
    }
    assert_eq!(h.stats(ack_at).bytes, 0);
    assert_eq!(h.stats(ack_at).age, Duration::ZERO);
}

#[test]
fn diagnostic_preview_distinguishes_waiting_from_flight_and_silence_from_loss() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let at = now + Duration::from_secs(1);
    enqueue(&mut h, 5, at);
    let pending = h.health(at)[0];
    assert!(pending.ready && pending.id == G);
    assert_eq!(pending.stats.bytes, pending.stats.unsent_bytes);
    assert!(pending.stats.bytes > 0);
    let packets_out = packets(&mut h, at);
    let t = at + Duration::from_secs(5);
    let flight = h.health(t)[0];
    assert!(flight.stats.recovering);
    assert!(flight.since_frame.unwrap() >= Duration::from_secs(5));
    assert_eq!(flight.stats.unsent_bytes, 0);
    // The unsent payload has no header yet. Bytes in flight include the
    // envelope and the two u32 fragment fields.
    assert_eq!(
        flight.stats.bytes,
        pending.stats.bytes + protocol::compact::SHORT + 8
    );
    assert_eq!(flight.stats.retransmits, 0);
    assert_eq!(flight.stats.age, Duration::from_secs(5));
    for raw in packets_out {
        g.receive(H, &raw, t);
    }
    let ack_at = t + ACK_DELAY;
    for raw in packets(&mut g, ack_at) {
        h.receive(G, &raw, ack_at);
    }
    let resumed = h.health(ack_at)[0];
    assert!(!resumed.stats.recovering);
    assert_eq!(resumed.stats.bytes, 0);
    assert_eq!(resumed.since_frame, Some(Duration::ZERO));
}

#[test]
fn reordered_voice_camera_and_interest_do_not_cancel_the_latest_position_or_lua() {
    use shared::{
        RemoteMessage, WorldPos,
        des::{RemoteDes, InterestRequest},
    };

    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let t = start + Duration::from_millis(100);
    let pos = WorldPos { x: 47, y: -52 };
    let messages = [
        NetMsg::PlayerPosition(12, 4, false, false),
        NetMsg::ModRaw { data: vec![1] },
        NetMsg::PlayerPosition(45, 50, false, true),
        NetMsg::ModRaw { data: vec![2] },
        NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::InterestRequest(
            InterestRequest { pos },
        ))),
        NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::CameraPos(pos))),
        NetMsg::AudioData(vec![vec![3, 4]], false, 1, 1, 1.0),
    ];
    let mut frames = Vec::new();
    for msg in &messages {
        h.queue(None, protocol::encode(msg), msg.traffic_kind(), false, t);
        frames.extend(packets(&mut h, t));
    }
    assert_eq!(frames.len(), messages.len());
    for i in (0..frames.len()).rev() {
        let events = g.receive(H, &frames[i], t);
        if i >= 2 {
            let [Event::Message(H, received)] = events.as_slice() else {
                panic!("lost latest message {i} after unrelated datagram: {events:?}");
            };
            assert_eq!(protocol::encode(received), protocol::encode(&messages[i]));
        } else {
            assert!(
                events.is_empty(),
                "old state must not roll back {i}: {events:?}"
            );
        }
        assert!(g.receive(H, &frames[i], t).is_empty());
    }
    assert_eq!(g.peers[&H.0].old_live, 9);
}

#[test]
fn unsent_camera_and_interest_replace_only_their_own_class() {
    use shared::{
        RemoteMessage, WorldPos,
        des::{RemoteDes, InterestRequest},
    };

    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let t = start + Duration::from_millis(100);
    for x in 0..50 {
        let pos = WorldPos { x, y: -52 };
        for msg in [
            NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::InterestRequest(
                InterestRequest { pos },
            ))),
            NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::CameraPos(pos))),
        ] {
            h.queue(None, protocol::encode(&msg), msg.traffic_kind(), false, t);
        }
        if x == 20 || x == 25 {
            let msg = NetMsg::ModRaw {
                data: vec![x as u8],
            };
            h.queue(None, protocol::encode(&msg), msg.traffic_kind(), false, t);
        }
    }
    let frames = packets(&mut h, t);
    assert_eq!(frames.len(), 4);
    assert_eq!(h.peers[&G.0].old_live, 98);
    assert_eq!(h.peers[&G.0].live_bytes, 0);
    let mut pos = Vec::new();
    let mut lua = Vec::new();
    for frame in frames {
        for event in g.receive(H, &frame, t) {
            match event {
                Event::Message(
                    H,
                    NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::CameraPos(p))),
                ) => pos.push(("camera", p.x)),
                Event::Message(
                    H,
                    NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::InterestRequest(i))),
                ) => pos.push(("interest", i.pos.x)),
                Event::Message(H, NetMsg::ModRaw { data }) => lua.extend(data),
                _ => panic!("unexpected {event:?}"),
            }
        }
    }
    assert_eq!(pos, [("interest", 49), ("camera", 49)]);
    assert_eq!(lua, [20, 25]);
}

fn player_frame(marker: u8, edge: bool) -> NetMsg {
    let mut data = vec![0; 104];
    data[0] = if edge { 0x88 } else { 0x80 };
    data[76] = marker; // low byte of host_frame_num
    NetMsg::PlayerFrame { data }
}

fn live(s: &mut Session, msg: NetMsg, now: Instant) {
    s.queue(None, protocol::encode(&msg), msg.traffic_kind(), false, now);
}

#[test]
fn lua_health_does_not_cancel_player_control_and_old_position_cannot_win() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let now = start + Duration::from_millis(100);
    let mut frames = Vec::new();
    for msg in [
        player_frame(1, false),
        player_frame(2, false),
        NetMsg::ModRaw { data: vec![99] },
    ] {
        live(&mut h, msg, now);
        frames.extend(packets(&mut h, now));
    }
    assert_eq!(frames.len(), 3);
    assert_eq!(application(g.receive(H, &frames[2], now)), [99]);
    let latest = g.receive(H, &frames[1], now);
    assert!(
        matches!(latest.as_slice(), [Event::Message(H, NetMsg::PlayerFrame {data})] if data[76] == 2)
    );
    assert!(g.receive(H, &frames[0], now).is_empty());
    assert!(g.receive(H, &frames[1], now).is_empty());
}

#[test]
fn delayed_motion_skips_neither_transition_nor_other_traffic() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let now = start + Duration::from_millis(100);
    let stream = h.peers.get_mut(&G.0).unwrap();
    stream.motion_due = now + Duration::from_millis(125);
    for marker in 1..=50 {
        live(&mut h, player_frame(marker, false), now);
        assert!(packets(&mut h, now).is_empty());
    }
    live(&mut h, NetMsg::ModRaw { data: vec![99] }, now);
    let other = packets(&mut h, now);
    assert_eq!(other.len(), 1);
    assert_eq!(application(g.receive(H, &other[0], now)), [99]);
    for marker in 51..=100 {
        live(
            &mut h,
            player_frame(marker, marker == 51 || marker == 63),
            now,
        );
    }
    assert_eq!(h.peers[&G.0].live.len(), 3);
    let mut got = Vec::new();
    for frame in packets(&mut h, now) {
        for event in g.receive(H, &frame, now) {
            let Event::Message(H, NetMsg::PlayerFrame { data }) = event else {
                panic!()
            };
            got.push(data[76]);
        }
    }
    assert_eq!(got, [51, 63, 100]);
    assert_eq!(h.peers[&G.0].live_bytes, 0);
    assert_eq!(h.peers[&G.0].old_live, 97);
}

#[test]
fn one_hundred_twenty_five_ms_motion_budget_keeps_latest_and_drops_expired() {
    let start = Instant::now();
    let (mut h, _) = pair(start);
    let t = start + Duration::from_millis(120);
    h.peers.get_mut(&G.0).unwrap().motion_due = t + Duration::from_millis(125);
    for ms in 0..125 {
        let now = t + Duration::from_millis(ms);
        live(&mut h, player_frame(ms as u8, false), now);
        assert!(packets(&mut h, now).is_empty());
        assert_eq!(h.peers[&G.0].live.len(), 1);
    }
    let exit = packets(&mut h, t + Duration::from_millis(125));
    assert_eq!(exit.len(), 1);
    let (_, payload) = from_host(&exit[0]).unwrap();
    assert!(
        matches!(protocol::decode(payload).unwrap(),NetMsg::PlayerFrame{data} if data[76]==124)
    );
    live(
        &mut h,
        player_frame(126, false),
        t + Duration::from_millis(126),
    );
    for raw in packets(&mut h, t + Duration::from_millis(377)) {
        assert_ne!(from_host(&raw).unwrap().0.kind, Kind::Realtime);
    }
    assert_eq!(h.peers[&G.0].live_bytes, 0);
}

#[test]
fn thin_uplink_shares_admission_between_current_position_and_actions() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let mut positions = Vec::new();
    let mut delivered = Vec::new();
    for tick in 0..=250 {
        let t = start + Duration::from_millis(100 + tick * 20);
        if tick % 5 == 0 {
            enqueue(&mut h, (tick / 5) as u8, t);
        }
        live(&mut h, player_frame(tick as u8, false), t);
        // Only one transport acceptance every 200 ms. There is *always*
        // older reliable work on first admission. Reverse ACKs arrive on time.
        let mut available = tick % 10 == 0;
        let events = h.poll(t, |id, frame, _, _| {
            assert_eq!(id, G);
            if !available {
                return false;
            }
            available = false;
            for ev in g.receive(H, &frame, t) {
                match ev {
                    Event::Message(H, NetMsg::PlayerFrame { data }) => {
                        assert_eq!(data[76], tick as u8);
                        positions.push(tick);
                    }
                    Event::Message(H, NetMsg::ModRaw { data }) => delivered.push(data[0]),
                    _ => panic!("unexpected admission {ev:?}"),
                }
            }
            true
        });
        assert!(events.is_empty());
        for frame in packets(&mut g, t) {
            assert!(h.receive(G, &frame, t).is_empty());
        }
    }
    assert!(
        positions.len() >= 5,
        "no service for movement {positions:?}"
    );
    assert!(positions[0] <= 50 && positions.last().unwrap() >= &200);
    assert!(positions.windows(2).all(|p| p[1] - p[0] <= 50));
    assert!(delivered.len() >= 45, "ordered stream starved");
    let end = start + Duration::from_secs(6);
    for frame in packets(&mut h, end) {
        delivered.extend(application(g.receive(H, &frame, end)));
    }
    assert_eq!(delivered, (0..=50).collect::<Vec<_>>());
}

#[test]
fn unavailable_motion_retries_latest_without_late_delivery_or_blocking_others() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = |ms| start + Duration::from_millis(ms);
    live(&mut h, player_frame(1, false), at(100));
    let mut attempts = 0;
    for ms in 100..140 {
        if ms == 111 {
            live(&mut h, player_frame(2, false), at(ms));
        }
        let mut calls = 0;
        h.poll(at(ms), |_, frame, _, _| {
            assert_eq!(from_host(&frame).unwrap().0.kind, Kind::Realtime);
            attempts += 1;
            calls += 1;
            false
        });
        assert!(calls <= 1);
    }
    assert_eq!(attempts, 2);
    assert_eq!(h.peers[&G.0].live.len(), 1);
    let accepted = packets(&mut h, at(140));
    assert_eq!(accepted.len(), 1);
    assert!(matches!(g.receive(H,&accepted[0],at(140)).as_slice(),
        [Event::Message(H, NetMsg::PlayerFrame{data})] if data[76] == 2));
    live(&mut h, player_frame(3, false), at(160));
    h.poll(at(160), |_, _, _, _| false);
    live(&mut h, NetMsg::ModRaw { data: vec![99] }, at(161));
    let other = packets(&mut h, at(161));
    assert_eq!(other.len(), 1);
    assert_eq!(application(g.receive(H, &other[0], at(161))), [99]);
    assert!(packets(&mut h, at(411)).is_empty());
    assert_eq!(h.peers[&G.0].live_bytes, 0);
}

fn lossy_hop(_: OmniPeerId) -> Option<tangled::DirectPath> {
    Some(tangled::DirectPath {
        rtt: Duration::from_millis(500),
        window_bytes: 4800,
        lost_packets: 3,
        sent_packets: 20,
        sent_bytes: 2000,
        received_bytes: 1000,
        sent_datagrams: 0,
        received_datagrams: 0,
        datagram_space: 2176,
        counters: Default::default(),
    })
}

#[test]
fn silent_direct_link_batches_the_backlog_instead_of_filling_stream_buffers() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    h.pace_direct(lossy_hop);
    let at = start + Duration::from_secs(4);
    let mut heartbeat = false;
    for i in 0..150u8 {
        let t = at + Duration::from_millis(u64::from(i) * 200);
        enqueue(&mut h, i, t);
        for p in packets(&mut h, t) {
            let (header, _) = from_host(&p).unwrap();
            assert!(!matches!(
                header.kind,
                Kind::Reliable | Kind::Batch | Kind::Visual
            ));
            heartbeat |= header.kind == Kind::Ack;
        }
    }
    assert!(heartbeat);
    assert_eq!(h.peers[&G.0].pending.len(), 150);
    assert_eq!(h.peers[&G.0].flight_bytes, 0);
    let now = at + Duration::from_secs(30);
    let mut got = Vec::new();
    for i in 0..15 {
        let t = now + Duration::from_millis(i * 100);
        for p in packets(&mut g, t) {
            h.receive(G, &p, t);
        }
        for p in packets(&mut h, t) {
            got.extend(application(g.receive(H, &p, t)));
        }
        assert!(h.peers[&G.0].flight_bytes <= 4096);
    }
    assert_eq!(got, (0..150).collect::<Vec<_>>());
    assert_eq!(h.stats(now).count, 0);
}

#[test]
fn replay_on_a_narrower_link_preserves_old_fragments_and_resizes_new_ones() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let mut state = 1u32;
    let data: Vec<_> = (0..77_000)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        })
        .collect();
    let payload = protocol::encode(&NetMsg::ModRaw { data: data.clone() });
    h.queue(None, payload.clone(), "lua_rpc", true, start);
    let initial = packets(&mut h, start + Duration::from_millis(100));
    assert!(initial.len() >= 4 && initial[0].len() > 24000);
    // Drop everything, then move to a much narrower path. One original
    // segment must fit even when larger than the new credit.
    let resume = start + Duration::from_secs(8);
    h.connected(G, resume);
    g.connected(H, resume);
    h.pace_direct(lossy_hop);
    h.queue(None, payload, "lua_rpc", true, resume);
    let mut got = 0;
    let mut old = 0;
    let mut resized = 0;
    for tick in 0..150 {
        let t = resume + Duration::from_millis(tick * 50);
        let mut frame_bytes = 0;
        for packet in packets(&mut h, t) {
            let (header, bytes) = from_host(&packet).unwrap();
            if header.kind == Kind::Reliable {
                if header.sequence <= initial.len() as u64 {
                    assert_eq!(
                        bytes,
                        from_host(&initial[header.sequence as usize - 1]).unwrap().1
                    );
                    assert_eq!(frame_bytes, 0);
                    old += 1;
                } else {
                    assert!(bytes.len() <= 3072 + 8);
                    resized += 1;
                }
                frame_bytes += packet.len();
            }
            for event in g.receive(H, &packet, t) {
                if let Event::Message(_, NetMsg::ModRaw { data: received }) = event {
                    assert_eq!(data, received);
                    got += 1;
                }
            }
        }
        for packet in packets(&mut g, t + ACK_DELAY) {
            h.receive(G, &packet, t + ACK_DELAY);
        }
    }
    assert_eq!(old, initial.len());
    assert!(resized > 20);
    assert_eq!(got, 2);
    assert_eq!(h.stats(resume).count, 0);
}

#[test]
fn biome_boundary_keeps_the_ending_and_replays_the_next_map_after_loading() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let at = now + Duration::from_secs(1);
    // Old map state and the ending are in order. A complete new map is
    // generated on the first machine while the second one is still loading.
    enqueue(&mut h, 5, at);
    enqueue(&mut h, 6, at);
    h.enter_biome(1, at);
    let flag = NetMsg::Flags("new".into());
    h.queue(None, protocol::encode(&flag), flag.traffic_kind(), true, at);
    enqueue(&mut h, 9, at);
    let sent = packets(&mut h, at);
    assert!(sent.len() >= 3);
    let mut events = Vec::new();
    for frame in &sent {
        events.extend(g.receive(H, frame, at));
    }
    assert!(
        events
            .iter()
            .all(|e| matches!(e, Event::Message(_, NetMsg::ModRaw { .. })))
    );
    assert_eq!(application(events), [5, 6]);
    assert!(g.stats(at).recovering);
    assert_eq!(g.generation(), 0);
    // A cold client opening now needs NG+1. A running client is still
    // allowed to finish the ending while the new records are held.
    assert!(g.game_stats(at, true).recovering);
    assert!(!g.game_stats(at, false).recovering && g.can_attach_at(at));
    assert!(g.game_stats(at + SILENCE, false).recovering);
    assert!(!g.can_attach_at(at + SILENCE));
    assert_eq!(g.expected_biome(0), 1);
    assert_eq!(g.expected_biome(2), 2);
    // Opposite direction still has an old checkpoint and a player receipt.
    let old = NetMsg::Flags("old".into());
    g.queue(None, protocol::encode(&old), old.traffic_kind(), true, at);
    enqueue(&mut g, 4, at);
    let mut seen = Vec::new();
    for frame in packets(&mut g, at) {
        seen.extend(h.receive(G, &frame, at));
    }
    assert!(
        seen.iter()
            .all(|e| matches!(e, Event::Message(_, NetMsg::ModRaw { .. })))
    );
    assert_eq!(application(seen), [4]);
    assert!(!h.peers[&G.0].flight.is_empty());
    let t = at + Duration::from_secs(5);
    g.enter_biome(1, t);
    let mut arrived = Vec::new();
    for i in 0..24 {
        let clock = t + Duration::from_millis(i * 35);
        for f in packets(&mut g, clock) {
            h.receive(G, &f, clock);
        }
        for f in packets(&mut h, clock) {
            arrived.extend(g.receive(H, &f, clock));
            assert!(g.receive(H, &f, clock).is_empty());
        }
    }
    assert!(
        matches!(arrived.as_slice(), [Event::Message(_,NetMsg::Flags(s)),
        Event::Message(_,NetMsg::ModRaw{ data })] if s=="new" && data==&[9]),
        "{arrived:?}"
    );
    assert!(h.peers[&G.0].flight.is_empty());
    assert_eq!(h.run, g.run);
    assert_eq!(h.generation(), 1);
    h.new_run(t + Duration::from_secs(2));
    assert_eq!(h.generation(), 0);
}

#[test]
fn biome_boundary_fences_unsent_and_delayed_realtime_updates() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let t = now + Duration::from_secs(1);
    let queue = |s: &mut Session, n: i32| {
        let p = NetMsg::PlayerPosition(n, 2, false, true);
        s.queue(None, protocol::encode(&p), p.traffic_kind(), false, t);
    };
    queue(&mut h, 1);
    let old = packets(&mut h, t);
    assert!(
        old.iter()
            .any(|f| from_host(f).unwrap().0.kind == Kind::Realtime)
    );
    queue(&mut h, 2);
    h.enter_biome(1, t);
    g.enter_biome(1, t);
    assert!(h.peers[&G.0].live.is_empty());
    for f in packets(&mut h, t) {
        assert!(g.receive(H, &f, t).is_empty());
    }
    for f in old {
        assert!(g.receive(H, &f, t).is_empty());
    }
    queue(&mut h, 3);
    let got: Vec<_> = packets(&mut h, t)
        .iter()
        .flat_map(|f| g.receive(H, f, t))
        .collect();
    assert!(matches!(
        got.as_slice(),
        [Event::Message(_, NetMsg::PlayerPosition(3, ..))]
    ));
}

#[test]
fn a_guest_biome_marker_never_changes_the_required_host_save() {
    let t = Instant::now();
    let (mut h, mut g) = pair(t);
    let at = t + Duration::from_secs(2);
    g.enter_biome(1, at);
    for frame in packets(&mut g, at) {
        h.receive(G, &frame, at);
    }
    assert_eq!(h.expected_biome(0), 0);
    assert_eq!(h.generation(), 0);
    assert_eq!(h.peers[&G.0].rx, 1);
}

#[test]
fn biome_boundary_is_not_a_guest_reset_or_a_batchable_rpc() {
    let t = Instant::now();
    let (mut h, mut g) = pair(t);
    let time = t + Duration::from_secs(1);
    let forged = NetMsg::Biome {
        generation: 1,
        next_live: 1,
    };
    // A malformed batch never applies even its apparently valid prefix.
    enqueue(&mut g, 13, time);
    g.queue(None, protocol::encode(&forged), "lua_rpc", true, time);
    for f in packets(&mut g, time) {
        assert!(h.receive(G, &f, time).is_empty());
    }
    assert_eq!(h.generation(), 0);
    assert_eq!(h.peers[&G.0].fault, Some(Fault::Malformed));
    assert_eq!(h.peers[&G.0].rx, 0);
}

#[test]
fn local_motion_cap_defers_only_replaceable_positions_and_keeps_actions_in_order() {
    use crate::net::MotionRate;
    for (rate, expected) in [
        (MotionRate::Auto, 0),
        (MotionRate::Hz20, 50),
        (MotionRate::Hz10, 100),
        (MotionRate::Hz5, 200),
    ] {
        let start = Instant::now();
        let (mut h, mut g) = pair(start);
        let t = start + Duration::from_millis(100);
        let spacing = Duration::from_millis(rate.interval_ms().into());
        assert_eq!(spacing, Duration::from_millis(expected));
        let mut positions = Vec::new();
        let mut actions = Vec::new();
        for n in 0..=45 {
            let at = t + Duration::from_millis(10 * n);
            let edge = n == 7 || n == 8;
            live(&mut h, player_frame(n as u8, edge), at);
            if n == 3 || edge || n == 24 {
                enqueue(&mut h, n as u8, at);
            }
            let events = h.poll_with_spacing(at, spacing, |to, frame, _, _| {
                assert_eq!(to, G);
                for e in g.receive(H, &frame, at) {
                    match e {
                        Event::Message(H, NetMsg::PlayerFrame { data }) => {
                            assert_eq!(data[76], n as u8, "stale frame sent from a held slot");
                            positions.push(n);
                        }
                        Event::Message(H, NetMsg::ModRaw { data }) => {
                            assert_eq!(data, [n as u8], "position limit delayed an ordered action");
                            actions.push(n);
                        }
                        _ => panic!("unexpected event {e:?}"),
                    }
                }
                true
            });
            assert!(events.is_empty());
            for ack in packets(&mut g, at) {
                assert!(h.receive(G, &ack, at).is_empty());
            }
        }
        let mut due = 0;
        let wanted = (0..=45)
            .filter(|n| {
                if *n == 7 || *n == 8 || *n >= due {
                    due = *n + expected / 10;
                    true
                } else {
                    false
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(positions, wanted);
        assert_eq!(actions, [3, 7, 8, 24]);
        assert!(h.peers[&G.0].live.len() <= 1);
    }
}

#[test]
fn silent_suffix_resumes_even_without_new_actions_or_a_transport_callback() {
    for seconds in [5, 30, 120] {
        let start = Instant::now();
        let (mut h, mut g) = pair(start);
        let at = start + Duration::from_secs(1);
        let mut got = Vec::new();
        // Seven separate records, of which the first two reached the game
        // but the ACK did not. No subsequent ordered record can reveal a gap.
        for n in 0..7 {
            enqueue(&mut h, n, at);
            for raw in packets(&mut h, at) {
                if n < 2 {
                    got.extend(application(g.receive(H, &raw, at)));
                }
            }
        }
        assert_eq!(got, [0, 1]);
        for second in 1..seconds {
            let time = at + Duration::from_secs(second);
            let _ = packets(&mut h, time);
            let _ = packets(&mut g, time);
        }
        let mut requests = 0;
        let mut admit = false;
        for tick in 0..100 {
            let time = at + Duration::from_secs(seconds) + Duration::from_millis(tick * 25);
            let mut probe = Vec::new();
            assert!(
                h.poll(time, |_, data, reliability, _| {
                    let header = from_host(&data).unwrap().0;
                    if header.kind == Kind::Hello {
                        requests += 1;
                        assert!(matches!(reliability, Reliability::Reliable));
                        assert_eq!(header.sequence, 3);
                        if !admit {
                            admit = true;
                            return false;
                        }
                        probe.push(data.clone());
                    }
                    probe.push(data);
                    true
                })
                .is_empty()
            );
            for raw in probe {
                got.extend(application(g.receive(H, &raw, time)));
            }
            for raw in packets(&mut g, time) {
                h.receive(G, &raw, time);
            }
        }
        assert_eq!(requests, 2); // one refused request and one admission
        assert_eq!(got, (0..7).collect::<Vec<_>>(), "blackout {seconds}s");
        let done = at + Duration::from_secs(seconds + 3);
        assert_eq!(h.stats(done).count, 0);
        assert!(!g.peers[&H.0].gap && !g.stats(done).recovering);
    }
}

#[test]
fn signed_offer_is_a_once_only_host_message_without_game_payload() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let at = now + Duration::from_millis(100);
    let fixture = include_bytes!("../../../update/example.txt");
    let offer = NetMsg::ReleaseOffer { signed: fixture.to_vec() };
    assert!(offer.allowed_route(H, H, G));
    assert!(!offer.allowed_route(G, H, H));
    assert!(!offer.allowed_route(G, H, OmniPeerId(11)));
    assert!(!offer.allow_best_effort() && !offer.is_run_payload() && !offer.refers_to_biome());
    h.queue(Some(G), protocol::encode(&offer), offer.traffic_kind(), true, at);
    let mut delivered = 0;
    for frame in packets(&mut h, at) {
        for _ in 0..2 {
            for event in g.receive(H, &frame, at) {
                if let Event::Message(id, NetMsg::ReleaseOffer { signed }) = event {
                    assert_eq!(id, H);
                    assert_eq!(signed.as_slice(), fixture);
                    assert!(crate::release_manifest::Release::sample(&signed).is_ok());
                    delivered += 1;
                }
            }
        }
    }
    assert_eq!(delivered, 1);
}

#[test]
fn slow_path_skips_repeated_hints_without_hiding_flags_or_opaque_lua() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    h.pace_direct(lossy_hop);
    let at = start + Duration::from_millis(100);
    let mut received = Vec::new();
    for i in 0..7 {
        let now = at + Duration::from_millis(i * 80);
        let x = if i < 5 { i as i32 } else { 190 };
        let pos = NetMsg::PlayerPosition(x, 0, i == 2 || i == 3, false);
        let action = NetMsg::ModRaw {
            data: vec![i as u8],
        };
        for msg in [pos, action] {
            h.queue(None, protocol::encode(&msg), msg.traffic_kind(), false, now);
        }
        let mut input = Vec::new();
        for p in packets(&mut h, now) {
            for event in g.receive(H, &p, now) {
                match event {
                    Event::Message(_, NetMsg::PlayerPosition(x, _, dead, _)) => {
                        received.push((x, dead))
                    }
                    Event::Message(_, NetMsg::ModRaw { data }) => input.push(data[0]),
                    _ => {}
                }
            }
        }
        assert_eq!(input, [i as u8]);
    }
    assert_eq!(received, [(0, false), (2, true), (4, false), (190, false)]);
    // No reliable records, delayed snapshots or acknowledgements stuck behind hints.
    let now = at + Duration::from_millis(620);
    assert_eq!(h.stats(now).count, 0);
    h.pace_direct(|id| {
        let mut p = lossy_hop(id)?;
        p.rtt = Duration::from_millis(20);
        Some(p)
    });
    let pos = NetMsg::PlayerPosition(191, 0, false, false);
    h.queue(None, protocol::encode(&pos), pos.traffic_kind(), false, now);
    assert!(
        packets(&mut h, now)
            .iter()
            .any(|p| from_host(p).unwrap().0.kind == Kind::Realtime)
    );
}

#[test]
fn healthy_delivery_between_slow_samples_does_not_hide_revive() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let mut seen = Vec::new();
    for (step, dead) in [false, true, false].into_iter().enumerate() {
        let now = start + Duration::from_millis(100 + step as u64 * 70);
        h.pace_direct(|id| {
            let mut path = lossy_hop(id)?;
            if step == 1 { path.rtt = Duration::from_millis(20); }
            Some(path)
        });
        let pos = NetMsg::PlayerPosition(4, 3, dead, false);
        h.queue(None, protocol::encode(&pos), pos.traffic_kind(), false, now);
        for p in packets(&mut h, now) {
            for event in g.receive(H, &p, now) {
                if let Event::Message(_, NetMsg::PlayerPosition(_, _, dead, _)) = event {
                    seen.push(dead);
                }
            }
        }
    }
    assert_eq!(seen, [false, true, false]);
}

#[test]
fn realtime_ack_falls_back_early_after_loss_and_never_suppresses_a_gap() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    enqueue(&mut g, 33, at);
    for p in packets(&mut g, at) {
        h.receive(G, &p, at);
    }
    assert!(h.peers[&G.0].ack_dirty);
    let msg = NetMsg::PlayerPosition(12, 40, false, false);
    h.queue(None, protocol::encode(&msg), msg.traffic_kind(), false, at);
    let frames = packets(&mut h, at);
    let with_ack = frames
        .iter()
        .map(|p| from_host(p).unwrap().0)
        .find(|f| f.kind == Kind::Realtime)
        .unwrap();
    assert!(with_ack.ack > 0);
    // Drop that accepted datagram. The original ACK deadline is coalesced,
    // but no later data is needed for an independent confirmation.
    assert!(
        !packets(&mut h, at + ACK_DELAY)
            .iter()
            .any(|p| from_host(p).unwrap().0.kind == Kind::Ack)
    );
    let now = at + Duration::from_millis(260);
    let backup = packets(&mut h, now);
    assert!(
        backup
            .iter()
            .any(|p| from_host(p).unwrap().0.kind == Kind::Ack)
    );
    for p in backup {
        g.receive(H, &p, now);
    }
    assert!(g.peers[&H.0].flight.is_empty());
    let stream = h.peers.get_mut(&G.0).unwrap();
    stream.gap = true;
    stream.ack_dirty = true;
    stream.next_ack = now + ACK_DELAY;
    h.queue(None, protocol::encode(&msg), msg.traffic_kind(), false, now);
    packets(&mut h, now);
    assert!(
        packets(&mut h, now + ACK_DELAY)
            .iter()
            .any(|p| from_host(p).unwrap().0.kind == Kind::Gap)
    );
}

#[test]
fn only_unsent_pose_waits_for_a_bounded_window_and_an_event_flushes_the_prefix() {
    use shared::{
        RemoteMessage,
        des::{EntityUpdate as U, Lid, RemoteDes},
    };
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let at = now + Duration::from_millis(100);
    h.pace_direct(lossy_hop);
    let pose = |s: &mut Session, n: u32, t: Instant| {
        let msg = NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(vec![
            U::CurrentEntity(Lid(2)),
            U::SetPosition(n as f32, 0.),
        ])));
        s.queue(None, protocol::encode(&msg), msg.traffic_kind(), true, t);
    };
    for n in 0..=10 {
        let t = at + Duration::from_millis(10 * n);
        pose(&mut h, n as u32, t);
        assert!(packets(&mut h, t).is_empty());
    }
    let at = at + Duration::from_millis(106);
    let frames = packets(&mut h, at);
    assert_eq!(frames.len(), 1);
    let got = g.receive(H, &frames[0], at);
    assert!(matches!(got.as_slice(),
        [Event::Message(_,NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(v))))]
        if matches!(v.as_slice(),[U::CurrentEntity(Lid(2)),U::SetPosition(10.,0.)])));
    // A nonreplaceable action flushes the latest pose in the same poll.
    pose(&mut h, 11, at);
    enqueue(&mut h, 133, at);
    let events = packets(&mut h, at)
        .into_iter()
        .flat_map(|p| g.receive(H, &p, at))
        .collect::<Vec<_>>();
    assert_eq!(events.len(), 2);
    assert!(matches!(&events[0],Event::Message(_,NetMsg::RemoteMsg(
        RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(v))))
        if matches!(v.as_slice(),[U::CurrentEntity(Lid(2)),U::SetPosition(11.,0.)])));
    assert_eq!(application(events), [133]);
    // Sustained, high-RTT but lossless paths don't inherit the old loss mask.
    let mut path = lossy_hop(G).unwrap();
    for _ in 0..3 {
        path.sent_packets += 30;
        h.pace_direct(|_| Some(path));
    }
    pose(&mut h, 12, at);
    assert_eq!(packets(&mut h, at).len(), 1);
}

#[test]
fn abrupt_drop_after_fast_path_limits_unconfirmed_data_and_recovers() {
    let now = Instant::now();
    let (mut h, mut g) = pair(now);
    let fast = |id| {
        let mut path = lossy_hop(id)?;
        path.rtt = Duration::from_millis(6);
        path.window_bytes = 900_000;
        path.lost_packets = 0;
        Some(path)
    };
    h.pace_direct(fast);
    let mut held = Vec::new();
    for tick in 0..60 {
        let t = now + Duration::from_millis(10 * tick);
        enqueue(&mut h, tick as u8, t);
        held.extend(packets(&mut h, t));
        if tick == 6 {
            assert_eq!(h.peers[&G.0].window.congestion(), 0);
        }
    }
    let stream = &h.peers[&G.0];
    assert!(stream.flight_bytes <= 2048);
    assert!(!stream.pending.is_empty());
    assert_eq!(stream.window.congestion(), 3);
    let t = now + Duration::from_millis(700);
    let mut got = Vec::new();
    for p in held {
        got.extend(application(g.receive(H, &p, t)));
    }
    for tick in 1..=20 {
        let at = t + Duration::from_millis(100 * tick);
        for p in packets(&mut g, at) {
            h.receive(G, &p, at);
        }
        for p in packets(&mut h, at) {
            got.extend(application(g.receive(H, &p, at)));
        }
    }
    assert_eq!(got, (0..60).collect::<Vec<_>>());
    assert_eq!(h.peers[&G.0].window.congestion(), 0);
    assert_eq!(h.peers[&G.0].flight_bytes, 0);
}

#[test]
fn idle_and_unmeasured_paths_do_not_trigger_the_feedback_brake() {
    let t = Instant::now();
    let (mut h, _) = pair(t);
    let late = t + Duration::from_secs(3);
    let stream = h.peers.get_mut(&G.0).unwrap();
    stream.window.feedback(late, t, 100_000);
    assert_eq!(stream.window.congestion(), 0);
    h.pace_direct(|id| {
        let mut p = lossy_hop(id)?;
        p.lost_packets = 0;
        p.rtt = Duration::from_millis(230);
        Some(p)
    });
    let stream = h.peers.get_mut(&G.0).unwrap();
    stream.window.feedback(late, t, 0);
    assert_eq!(stream.window.congestion(), 0);
    stream
        .window
        .feedback(late, late - Duration::from_millis(450), 10_000);
    assert_eq!(stream.window.congestion(), 0);
    stream.window.feedback(late, late - Duration::from_millis(470), 10_000);
    assert_eq!(stream.window.congestion(), 3);
    stream.window.acknowledged(late, t);
    assert_eq!(stream.window.congestion(), 3);
    stream.window.acknowledged(late, late - Duration::from_millis(66));
    assert_eq!(stream.window.congestion(), 0);
}

#[test]
fn first_round_trip_after_blackout_excludes_local_queue_wait_and_retries() {
    let t = Instant::now();
    let (mut h, _) = pair(t);
    h.pace_direct(|id| {
        let mut path = lossy_hop(id)?;
        path.lost_packets = 0;
        path.rtt = Duration::from_millis(25);
        Some(path)
    });
    let stream = h.peers.get_mut(&G.0).unwrap();
    let back = t + Duration::from_secs(30);
    let stale = stream.tx;
    stream.track(Kind::Reliable, vec![1; 1024], t, t);
    stream.window.feedback(back, t, stream.flight_bytes);
    stream.flight.back_mut().unwrap().last_sent = back;
    let fresh = stream.tx;
    stream.track(Kind::Reliable, vec![2; 300], t, back);
    let received = back + Duration::from_millis(40);
    stream.acknowledge(stale, received).unwrap();
    stream.acknowledge(stale, received).unwrap();
    assert_eq!(stream.window.congestion(), 3);
    assert_eq!(stream.flight.front().unwrap().at, t);
    assert_eq!(stream.flight.front().unwrap().first_sent, back);
    stream.acknowledge(fresh, received).unwrap();
    assert_eq!(stream.window.congestion(), 0);
    assert_eq!(stream.flight_bytes, 0);
}

#[test]
fn steam_measurements_only_pace_replaceable_state_and_keep_actions_ordered() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let t = start + Duration::from_millis(100);
    h.pace_steam(|id| {
        assert_eq!(id, G);
        Some(SteamPath { rate: 4000, pending: 100, ping: 400 })
    });
    let stream = h.peers.get_mut(&G.0).unwrap();
    assert_eq!(stream.path_interval, Duration::from_micros(97_500));
    assert_eq!(stream.window.congestion(), 0);
    assert_eq!(stream.window.hint_pressure(), 2);
    // Steam has its own admission policy. Never enter QUIC path renewal.
    assert_eq!(stream.window.limit(t + Duration::from_secs(90), t), MAX_FLIGHT_BYTES);
    live(&mut h, player_frame(1, false), t);
    let first = packets(&mut h, t);
    assert_eq!(first.len(), 1);
    g.receive(H, &first[0], t);
    let now = t + Duration::from_millis(5);
    live(&mut h, player_frame(2, false), now);
    assert!(packets(&mut h, now).is_empty());
    enqueue(&mut h, 5, now);
    enqueue(&mut h, 7, now);
    live(&mut h, player_frame(3, true), now);
    let mut acted = Vec::new();
    let mut edges = Vec::new();
    for frame in packets(&mut h, now) {
        for event in g.receive(H, &frame, now) {
            match event {
                Event::Message(H, NetMsg::ModRaw { data }) => acted.push(data[0]),
                Event::Message(H, NetMsg::PlayerFrame { data }) => edges.push(data[76]),
                _ => panic!("unexpected event"),
            }
        }
    }
    assert_eq!(acted, [5, 7]);
    assert_eq!(edges, [3]);
    h.pace_steam(|_| None);
    assert_eq!(h.peers[&G.0].path_interval, Duration::ZERO);
    assert_eq!(h.peers[&G.0].window.congestion(), 0);
}

#[test]
fn abrupt_capacity_drop_brakes_only_the_affected_direct_hop() {
    let at = Instant::now();
    let (mut h, mut g) = pair(at);
    let extra = OmniPeerId(11);
    for stream in [&mut h, &mut g] {
        assert!(stream.connected(extra, at));
        stream.peers.get_mut(&extra.0).unwrap().ready = true;
    }
    let path = |step: u32, replying: bool| {
        let mut p = lossy_hop(G).unwrap();
        p.rtt = Duration::from_millis(1);
        p.window_bytes = 560_602;
        p.lost_packets = 0;
        p.sent_packets += u64::from(step) * 4;
        p.sent_bytes += u64::from(step) * 800;
        if replying {
            p.received_bytes += u64::from(step) * 32;
        }
        Some(p)
    };
    h.pace_direct(|_| path(0, true));
    g.pace_direct(|_| path(0, true));
    for n in 0..=4 {
        let now = at + Duration::from_millis(u64::from(n) * 40);
        h.probe_direct(now, |id| path(n, id == extra));
        g.probe_direct(now, |id| {
            assert_eq!(id, H);
            path(n, false)
        });
        // A busy driver must not sample on each invocation.
        h.probe_direct(now + Duration::from_millis(8), |_| panic!("polled twice"));
        for (session, peer, affected) in [
            (&h, G, true),
            (&h, extra, false),
            (&g, H, true),
            (&g, extra, true),
        ] {
            let stream = &session.peers[&peer.0];
            assert_eq!(
                stream.window.congestion(),
                if n >= 3 && affected { 3 } else { 0 }
            );
            assert!(!stream.stats(now).recovering);
            assert_eq!(stream.reliable_bytes(), 0);
        }
    }
    // A real short round trip releases the brake on that stream, never
    // synthesizes a reconnect and never acknowledges another destination.
    let later = at + Duration::from_millis(200);
    g.peers
        .get_mut(&H.0)
        .unwrap()
        .window
        .acknowledged(later, later - Duration::from_millis(60));
    assert_eq!(g.peers[&H.0].window.congestion(), 0);
    assert_eq!(g.peers[&extra.0].window.congestion(), 3);
    let other = &mut g.peers.get_mut(&extra.0).unwrap().window;
    other.feedback(later + Duration::from_secs(2), at, 0);
    assert_eq!(other.congestion(), 0);
}

fn measured_steam(rate: i32) -> Option<SteamPath> {
    Some(SteamPath {
        rate,
        pending: 0,
        ping: 500,
    })
}

#[test]
fn steam_resize_replays_only_unacknowledged_bytes_and_preserves_partial_assembly() {
    for delivered in [true, false] {
        let start = Instant::now();
        let (mut h, mut g) = pair(start);
        let at = start + Duration::from_millis(100);
        let NetMsg::SkinAsset { data } = texture(52_307) else {
            unreachable!()
        };
        let wire = protocol::encode(&NetMsg::ModRaw { data: data.clone() });
        h.queue(Some(G), wire, "lua_rpc", true, at);
        h.pace_steam(|_| measured_steam(800_000));
        let mut first = None;
        let events = h.poll(at, |id, frame, rel, _| {
            assert_eq!(id, G);
            assert_eq!(rel, Reliability::Reliable);
            if first.is_none() {
                first = Some(frame);
                true
            } else {
                false
            }
        });
        assert!(events.is_empty());
        let first = first.unwrap();
        let (original, body) = from_host(&first).unwrap();
        assert_eq!(original.kind, Kind::Reliable);
        assert_eq!(body.len(), protocol::FRAGMENT + 8);
        if delivered {
            assert!(g.receive(H, &first, at).is_empty());
        }
        // Lose the connection before receiving any ACK. The rate is now
        // much smaller. The application prefix and
        // receiver assembly must survive either fate of the first frame.
        h.suspend(G);
        g.suspend(H);
        let resume = at + Duration::from_secs(8);
        h.connected(G, resume);
        g.connected(H, resume);
        let mut replays = 0;
        let mut fresh = 0;
        let mut delivered_count = 0;
        for tick in 0..50 {
            let time = resume + Duration::from_millis(tick * 50);
            let budget = if tick < 3 { 4000 } else { 1000 };
            h.pace_steam(|_| measured_steam(budget));
            for frame in packets(&mut h, time) {
                let (header, bytes) = from_host(&frame).unwrap();
                if header.kind == Kind::Reliable {
                    if header.sequence == original.sequence {
                        assert_eq!(bytes, body);
                        replays += 1;
                    } else {
                        assert!(frame.len() <= if budget == 4000 { 800 } else { 576 });
                        fresh += 1;
                    }
                }
                for event in g.receive(H, &frame, time) {
                    if let Event::Message(H, NetMsg::ModRaw { data: received }) = event {
                        assert!(received == data);
                        delivered_count += 1;
                    }
                }
                if header.kind == Kind::Reliable {
                    assert!(g.receive(H, &frame, time).is_empty());
                }
            }
            for frame in packets(&mut g, time + ACK_DELAY) {
                h.receive(G, &frame, time + ACK_DELAY);
            }
        }
        assert_eq!(replays, usize::from(!delivered));
        assert!(fresh > 30);
        assert_eq!(delivered_count, 1);
        assert_eq!(h.stats(resume + Duration::from_secs(3)).count, 0);
    }
}

#[test]
fn steam_limits_visual_fragments_and_restores_unknown_rate() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    let asset = texture(5000);
    h.queue(
        Some(G),
        protocol::encode(&asset),
        asset.traffic_kind(),
        true,
        at,
    );
    let mut delivered = 0;
    let mut sizes = Vec::new();
    for tick in 0..15 {
        let now = at + Duration::from_millis(tick * 60);
        h.pace_steam(|_| {
            if tick == 0 {
                measured_steam(4000)
            } else {
                None
            }
        });
        for frame in packets(&mut h, now) {
            let (header, bytes) = from_host(&frame).unwrap();
            if header.kind == Kind::Visual {
                sizes.push(bytes.len() - 8);
            }
            for event in g.receive(H, &frame, now) {
                if let Event::Message(H, msg) = event {
                    assert_eq!(protocol::encode(&msg), protocol::encode(&asset));
                    delivered += 1;
                }
            }
        }
        for frame in packets(&mut g, now + ACK_DELAY) {
            h.receive(G, &frame, now + ACK_DELAY);
        }
    }
    assert_eq!(sizes[0], 736);
    assert_eq!(sizes[1], protocol::VISUAL_FRAGMENT);
    assert_eq!(delivered, 1);
}

#[test]
fn steam_refusal_age_only_resets_on_reliable_progress_even_inside_one_poll() {
    let start = Instant::now();
    let (mut h, _) = pair(start);
    let at = start + Duration::from_millis(100);
    h.pace_steam(|_| measured_steam(4000));
    let NetMsg::SkinAsset { data } = texture(9_000) else {
        unreachable!()
    };
    let raw = protocol::encode(&NetMsg::ModRaw { data });
    h.queue(Some(G), raw, "lua_rpc", true, at);
    for (delta, expected) in [
        (0, vec![0]),
        (700, vec![700]),
        (1500, vec![1500, 0]),
        (2000, vec![500]),
    ] {
        let now = at + Duration::from_millis(delta);
        live(&mut h, player_frame(delta as u8, true), now);
        let mut observed = Vec::new();
        let mut movements = 0;
        let events = h.poll(now, |_, frame, rel, wait| {
            if rel == Reliability::Unreliable {
                if from_host(&frame).unwrap().0.kind == Kind::Realtime {
                    movements += 1;
                }
                return true;
            }
            assert_eq!(wait.age, Duration::from_millis(delta));
            observed.push(wait.blocked.as_millis());
            delta == 1500 && observed.len() == 1
        });
        assert!(events.is_empty());
        assert_eq!(movements, 1);
        assert_eq!(observed, expected);
    }
    h.suspend(G);
    h.connected(G, at + Duration::from_secs(3));
    assert_eq!(h.peers[&G.0].contention, Contention::Idle);
}

#[test]
fn steam_keeps_single_visual_tiles_intact() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    h.pace_steam(|_| measured_steam(571));
    let asset = texture(1200);
    let wire = protocol::encode(&asset);
    assert!((513..=protocol::VISUAL_FRAGMENT).contains(&wire.len()));
    h.queue(Some(G), wire.clone(), asset.traffic_kind(), true, at);
    let mut frames = packets(&mut h, at);
    assert_eq!(frames.len(), 1);
    let delivered = g.receive(H, &frames.pop().unwrap(), at);
    assert!(matches!(delivered.as_slice(),[Event::Message(H,msg)] if protocol::encode(msg)==wire));
    assert!(h.peers[&G.0].visual_active.is_none());
}

#[test]
fn steam_join_sizes_the_first_ordered_payload_before_the_periodic_report() {
    let start = Instant::now();
    for visual in [false, true] {
        let (mut h, _) = pair(start);
        let at = start + Duration::from_millis(100);
        h.prime_steam(G, measured_steam(4000));
        let asset = texture(32 * 1024);
        let action = if visual {
            asset
        } else {
            let NetMsg::SkinAsset { data } = asset else {
                unreachable!()
            };
            NetMsg::ModRaw { data }
        };
        h.queue(
            Some(G),
            protocol::encode(&action),
            action.traffic_kind(),
            true,
            at,
        );
        let mut frame_size = None;
        h.poll(at, |id, frame, rel, _| {
            assert_eq!(id, G);
            if rel == Reliability::Reliable {
                frame_size.get_or_insert(frame.len());
            }
            false
        });
        assert!(
            (736..=800).contains(&frame_size.unwrap()),
            "visual={visual} size={frame_size:?}"
        );
    }
}

#[test]
fn steam_join_updates_only_the_verified_socket_and_clears_stale_reconnect_rates() {
    let now = Instant::now();
    let (mut h, _) = pair(now);
    let other = OmniPeerId(11);
    assert!(h.connected(other, now));
    h.pace_steam(|_| measured_steam(800_000));
    h.prime_steam(G, measured_steam(4_000));
    assert_eq!(h.peers[&G.0].window.sdk.payload, 736);
    assert_eq!(h.peers[&other.0].window.sdk.payload, protocol::FRAGMENT);
    h.prime_steam(other, measured_steam(571));
    assert_eq!(h.peers[&other.0].window.sdk.payload, 512);
    assert_eq!(h.peers[&G.0].window.sdk.payload, 736);
    h.suspend(G);
    h.connected(G, now + Duration::from_secs(2));
    h.prime_steam(G, None);
    assert_eq!(h.peers[&G.0].window.sdk.payload, protocol::FRAGMENT);
    assert!(h.peers[&G.0].path_interval.is_zero());
    assert_eq!(h.peers[&other.0].window.sdk.payload, 512);
    assert!(h.disconnected(G));
    h.prime_steam(G, measured_steam(4000));
    assert!(!h.peers.contains_key(&G.0));
}

#[test]
fn busy_guest_paces_an_unanswered_final_hop_without_touching_siblings_or_edges() {
    let entry = Instant::now();
    let at = entry + Duration::from_millis(100);
    let (_, mut client) = pair(entry);
    let silent = 11;
    for id in [silent, 12, 13] {
        assert!(client.connected(OmniPeerId(id), at));
        let stream = client.peers.get_mut(&id).unwrap();
        stream.ready = true;
        stream.remote = id + 500;
    }
    client.pace_direct(|id| {
        assert_eq!(id, H);
        let mut path = lossy_hop(id)?;
        path.rtt = Duration::from_millis(1);
        path.window_bytes = 600_000;
        path.lost_packets = 0;
        Some(path)
    });
    let local = client.local;
    let run = client.run;
    for (&id, stream) in &mut client.peers {
        let mut markers = Vec::new();
        let mut sent_ordered = 0;
        for i in 0..50u8 {
            let time = at + Duration::from_millis(20 * u64::from(i));
            if id != silent {
                stream.heard(Kind::Realtime, time);
                stream.acknowledge(stream.tx - 1, time).unwrap();
            }
            if i == 17 {
                stream.queue(
                    protocol::encode(&NetMsg::ModRaw { data: vec![97] }),
                    "lua_rpc",
                    true,
                    time,
                );
            }
            let msg = player_frame(i, i == 17);
            stream.queue(protocol::encode(&msg), msg.traffic_kind(), false, time);
            let dst = stream.remote;
            stream.poll(local, run, time, Duration::ZERO, |frame, reliability, _| {
                let (h, data) = Header::parse_record(&frame, run, local, dst).unwrap();
                if h.kind == Kind::Realtime {
                    let NetMsg::PlayerFrame { data } = protocol::decode(data).unwrap() else {
                        panic!("not motion")
                    };
                    assert_eq!(data[76], i);
                    markers.push(i);
                } else if reliability == Reliability::Reliable {
                    assert_eq!(i, 17);
                    sent_ordered += 1;
                }
                true
            });
        }
        assert_eq!(sent_ordered, 1);
        assert!(markers.contains(&17));
        if id == silent {
            assert!((8..=11).contains(&markers.len()), "{markers:?}");
            assert!(markers.last().is_some_and(|&n| n >= 35));
        } else {
            assert_eq!(markers, (0..50).collect::<Vec<_>>());
        }
        assert!(!stream.stats(at + Duration::from_secs(1)).recovering);
    }
}

#[test]
fn shared_hop_only_paces_repeated_complete_lua_snapshots() {
    let entry = Instant::now();
    for extra in [false, true] {
        let (mut h, mut g) = pair(entry);
        if extra {
            for id in [11, 12, 13] {
                assert!(h.connected(OmniPeerId(id), entry));
                let stream = h.peers.get_mut(&id).unwrap();
                stream.ready = true;
                stream.remote = id + 500;
            }
        }
        let mut observed = [vec![], vec![], vec![], vec![], vec![], vec![], vec![]];
        for i in 0..15u64 {
            let time = entry + Duration::from_millis(if i == 14 { 4100 } else { i * 100 + 100 });
            h.pace_direct(|id| {
                let mut path = lossy_hop(id)?;
                path.rtt = Duration::from_millis(if i == 10 { 2 } else { 1100 });
                Some(path)
            });
            let value = match i {
                0..=2 => 10,
                3..=5 => 11,
                10 => 13,
                _ => 12,
            };
            for tag in 28..=34 {
                let msg = NetMsg::ModRaw {
                    data: vec![240, 28, tag, 29, value],
                };
                h.queue(
                    Some(G),
                    protocol::encode(&msg),
                    msg.traffic_kind(),
                    false,
                    time,
                );
            }
            let stream = h.peers.get_mut(&G.0).unwrap();
            stream.heard(Kind::Realtime, time);
            stream.poll(h.local, h.run, time, Duration::ZERO, |frame, _, _| {
                if i == 6 {
                    return false;
                }
                for event in g.receive(H, &frame, time) {
                    if let Event::Message(_, NetMsg::ModRaw { data }) = event {
                        assert_eq!(data[4], value);
                        observed[(data[2] - 28) as usize].push(i);
                    }
                }
                true
            });
            assert_eq!(stream.live_bytes, 0);
        }
        for (index, actual) in observed.iter().enumerate() {
            if extra && index < 6 {
                // Initial send, its first repeat, real changes and a retry
                // after declined admission always take the next opportunity.
                assert_eq!(actual, &[0, 1, 3, 4, 7, 8, 10, 11, 12, 14], "topic {index}");
            } else {
                assert_eq!(actual, &[0, 1, 2, 3, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14]);
            }
        }
    }
}

#[test]
fn shared_hop_only_withholds_replaceable_motion_until_reply_or_deadline() {
    let (mut h, mut g) = pair(Instant::now());
    let start = h.peers[&G.0].last_receive;
    let at = |ms| start + Duration::from_millis(ms);
    // Present three more active destinations for one Direct path sample.
    for id in 10..=12 {
        let mut s = Stream::new(start);
        s.ready = true;
        h.peers.insert(id, s);
    }
    h.pace_direct(|peer| {
        Some(tangled::DirectPath {
            rtt: Duration::ZERO,
            ..lossy_hop(peer)?
        })
    });
    h.peers.retain(|&id, _| id == G.0);
    h.peers.get_mut(&G.0).unwrap().next_ack = at(500);
    for marker in 1..=12 {
        live(&mut h, player_frame(marker, false), at(40));
        assert_eq!(packets(&mut h, at(40)).len(), 1);
    }
    for marker in 13..=19 {
        live(&mut h, player_frame(marker, false), at(45));
        assert!(packets(&mut h, at(45)).is_empty());
    }
    live(&mut h, player_frame(20, true), at(46));
    let immediate = packets(&mut h, at(46));
    assert_eq!(immediate.len(), 1);
    assert!(matches!(g.receive(H, &immediate[0], at(46)).as_slice(),
              [Event::Message(H, NetMsg::PlayerFrame{data})] if data[76] == 20));
    live(&mut h, player_frame(21, false), at(47));
    live(&mut h, NetMsg::ModRaw { data: vec![93] }, at(47));
    let other = packets(&mut h, at(47));
    assert_eq!(other.len(), 1);
    assert_eq!(application(g.receive(H, &other[0], at(47))), [93]);
    live(&mut h, player_frame(22, false), at(48));
    live(&mut g, player_frame(23, false), at(50));
    for raw in packets(&mut g, at(50)) {
        h.receive(G, &raw, at(50));
    }
    let fresh = packets(&mut h, at(50));
    assert_eq!(fresh.len(), 1);
    assert!(matches!(g.receive(H, &fresh[0], at(50)).as_slice(),
              [Event::Message(H, NetMsg::PlayerFrame{data})] if data[76] == 22));
    for marker in 24..=34 {
        live(&mut h, player_frame(marker, false), at(90));
        assert_eq!(packets(&mut h, at(90)).len(), 1);
    }
    live(&mut h, player_frame(35, false), at(169));
    assert!(packets(&mut h, at(169)).is_empty());
    enqueue(&mut h, 99, at(169));
    let ordered = packets(&mut h, at(169));
    assert_eq!(ordered.len(), 1);
    assert_eq!(application(g.receive(H, &ordered[0], at(169))), [99]);
    let released = packets(&mut h, at(170));
    assert_eq!(released.len(), 1);
    assert!(matches!(g.receive(H, &released[0], at(170)).as_slice(),
              [Event::Message(H, NetMsg::PlayerFrame{data})] if data[76] == 35));
    assert_eq!(h.peers[&G.0].live_bytes, 0);
}

#[test]
fn initial_legacy_hello_is_declined_once_even_on_refusal_without_adopting_state() {
    let now = Instant::now();
    for (revision, host) in [
        (2, false),
        (2, true),
        (3, false),
        (3, true),
        (4, false),
        (4, true),
        (5, false),
        (5, true),
    ] {
        let mut h = Session::new(H, true, 100, 777);
        let mut g = Session::new(H, false, 200, 0);
        h.connected(G, now);
        g.connected(H, now);
        let run = h.run;
        let (receiver, peer, sender) = if host {
            (&mut h, G, &mut g)
        } else {
            (&mut g, H, &mut h)
        };
        let mut hello = packets(sender, now).pop().unwrap();
        let initial = receiver.run;
        let valid = hello.clone();
        hello[4] = revision;
        for data in [&hello, &hello, &valid] {
            assert!(receiver.receive(peer, data, now).is_empty());
        }
        let mut sent = Vec::new();
        let events = receiver.poll(now, |id, frame, rel, _| {
            assert_eq!(id, peer);
            assert_eq!(rel, Reliability::Reliable);
            sent.push(frame);
            false
        });
        assert!(matches!(events.as_slice(), [Event::Failed(id, Fault::Version)] if *id == peer));
        assert_eq!(sent.len(), 1);
        let reject = Header::parse(&sent[0]).unwrap().0;
        assert_eq!(reject.kind, Kind::Reject);
        assert_eq!(reject.run, run);
        assert_eq!(reject.sender, receiver.local);
        assert_eq!(reject.target, sender.local);
        assert_eq!(receiver.run, initial);
        assert_eq!(receiver.peers[&peer.0].remote, 0);
        assert!(!receiver.peers[&peer.0].ready && !receiver.peers[&peer.0].announced);
        assert!(packets(receiver, now + Duration::from_millis(10)).is_empty());
        assert_eq!(packets(receiver, now + HEARTBEAT), sent);
        receiver.receive(peer, &hello, now + HEARTBEAT);
        assert!(packets(receiver, now + HEARTBEAT * 3).is_empty());
    }
}

#[test]
fn malformed_greetings_and_delayed_legacy_packets_do_not_get_a_reply() {
    for revision in [2, 3, 4, 5] {
        check_invalid_greeting(revision);
    }
}

fn check_invalid_greeting(revision: u8) {
    let now = Instant::now();
    let mut old = Session::new(H, true, 100, 777);
    old.connected(G, now);
    let mut raw = packets(&mut old, now).pop().unwrap();
    raw[4] = revision;
    for (offset, value) in [
        (0, b'X'),
        (4, 1),
        (4, 7),
        (5, Kind::Reject as u8),
        (5, Kind::Welcome as u8),
        (6, 0),
        (7, 0),
        (8, 0),
        (16, 0),
        (24, 0),
        (24, 200),
        (32, 200),
        (40, 0),
        (40, 2),
        (48, 1),
    ] {
        let mut bad = raw.clone();
        bad[offset] = value;
        if offset == 8 {
            bad[8..16].fill(0);
        }
        let mut g = Session::new(H, false, 200, 0);
        g.connected(H, now);
        g.receive(H, &bad, now);
        let failures = g.poll(now, |_, _, _, _| panic!("Unexpected response"));
        assert!(matches!(
            failures.as_slice(),
            [Event::Failed(H, Fault::Version)]
        ));
        assert_eq!(g.run, Run::default());
    }
    for n in 0..raw.len() {
        assert!(Header::reject_legacy_greeting(&raw[..n], 200, Run::default()).is_none());
    }
    let (_, mut g) = pair(now);
    assert!(g.receive(H, &raw, now).is_empty());
    assert!(g.peers[&H.0].ready);
    assert!(g.peers[&H.0].fault.is_none());
    assert!(g.peers[&H.0].early_reject.is_none());
    raw.push(1);
    assert!(Header::reject_legacy_greeting(&raw, 200, Run::default()).is_none());
}

#[test]
fn direct_first_turn_is_released_by_guest_or_timeout_and_skipped_on_resume() {
    let now = Instant::now();
    let mut h = Session::new(H, true, 100, 777);
    let mut g = Session::new(H, false, 200, 0);
    h.connected_direct(G, now);
    // Older guests and the first revision-4 candidate sent Hello immediately.
    g.connected(H, now);
    assert!(packets(&mut h, now).is_empty());
    let hello = packets(&mut g, now).pop().unwrap();
    h.receive(G, &hello, now);
    let replies = packets(&mut h, now);
    assert!(
        replies
            .iter()
            .any(|b| Header::parse(b).unwrap().0.kind == Kind::Welcome)
    );
    assert!(
        replies
            .iter()
            .any(|b| Header::parse(b).unwrap().0.kind == Kind::Hello)
    );
    for frame in replies {
        g.receive(H, &frame, now);
    }
    for frame in packets(&mut g, now) {
        h.receive(G, &frame, now);
    }
    assert!(h.peers[&G.0].ready && g.peers[&H.0].ready);
    h.connected_direct(G, now);
    assert!(!packets(&mut h, now).is_empty());
    let mut idle = Session::new(H, true, 100, 777);
    idle.connected_direct(G, now);
    assert!(packets(&mut idle, now + HELLO_INTERVAL / 2).is_empty());
    assert!(!packets(&mut idle, now + HELLO_INTERVAL).is_empty());
}

#[test]
fn fresh_direct_guest_waits_for_each_supported_legacy_host_greeting() {
    let start = Instant::now();
    for revision in [2, 3, 4, 5] {
        let mut h = Session::new(H, true, 100, 777);
        let mut g = Session::new(H, false, 200, 0);
        g.connected_direct(H, start);
        if revision == 2 {
            h.connected(G, start);
        } else {
            h.connected_direct(G, start);
            assert!(packets(&mut h, start).is_empty());
        }
        // Even one premature frame can cause an older host to stop silently.
        // Deliver the host's greeting after several lost retry intervals.
        let sent = start
            + if revision == 2 {
                Duration::ZERO
            } else {
                HELLO_INTERVAL
            };
        let mut hello = packets(&mut h, sent).pop().unwrap();
        hello[4] = revision;
        let late = start + Duration::from_secs(30);
        for t in [start, sent, start + HELLO_INTERVAL * 2, late] {
            assert!(packets(&mut g, t).is_empty());
        }
        assert!(g.receive(H, &hello, late).is_empty());
        let mut replies = Vec::new();
        let failures = g.poll(late, |id, frame, reliability, _| {
            assert_eq!((id, reliability), (H, Reliability::Reliable));
            replies.push(frame);
            true
        });
        assert!(matches!(
            failures.as_slice(),
            [Event::Failed(H, Fault::Version)]
        ));
        assert_eq!(replies.len(), 1);
        let (reject, body) = Header::parse(&replies[0]).unwrap();
        assert_eq!(
            (reject.kind, reject.target, reject.run),
            (Kind::Reject, h.local, h.run)
        );
        assert!(body.is_empty());
        assert_eq!(g.run, Run::default());
        assert_eq!(g.peers[&H.0].remote, 0);
        assert!(!g.peers[&H.0].announced && !g.peers[&H.0].ready);
        // Neither another legacy message nor a delayed current frame can
        // open this rejected stream or start a rejection loop.
        assert!(g.receive(H, &hello, late).is_empty());
        for raw in packets(&mut h, late) {
            assert!(g.receive(H, &raw, late).is_empty());
        }
        assert!(packets(&mut g, late + HEARTBEAT).is_empty());
        assert_eq!(g.run, Run::default());
    }
}

#[test]
fn direct_host_retries_until_the_guest_hears_it_and_both_resume_immediately() {
    let start = Instant::now();
    let mut h = Session::new(H, true, 100, 777);
    let mut g = Session::new(H, false, 200, 0);
    h.connected_direct(G, start);
    g.connected_direct(H, start);
    assert!(packets(&mut h, start).is_empty());
    assert!(packets(&mut g, start).is_empty());
    let mut denied = 0;
    let refused = h.poll(start + HELLO_INTERVAL, |_, frame, _, _| {
        assert_eq!(Header::parse(&frame).unwrap().0.kind, Kind::Hello);
        denied += 1;
        false
    });
    assert_eq!(denied, 1);
    assert!(refused.is_empty());
    for tick in 2..6 {
        let now = start + HELLO_INTERVAL * tick;
        let lost = packets(&mut h, now);
        assert_eq!(lost.len(), 1);
        assert_eq!(Header::parse(&lost[0]).unwrap().0.kind, Kind::Hello);
        assert!(packets(&mut g, now).is_empty());
    }
    let back = start + Duration::from_secs(720);
    assert!(packets(&mut g, back).is_empty());
    assert!(handshake(&mut h, &mut g, back).is_empty());
    let resume = back + Duration::from_secs(1);
    h.connected_direct(G, resume);
    g.connected_direct(H, resume);
    assert!(!packets(&mut h, resume).is_empty());
    assert!(!packets(&mut g, resume).is_empty());
}

#[test]
fn shared_snapshot_history_is_warm_at_stall_and_invalidates_every_change() {
    // All four peers use separate confirmation spaces. Exercise one of them
    // through the real wire encoder on the healthy -> loaded boundary.
    let (mut h, _) = pair(Instant::now());
    let start = h.peers[&G.0].last_receive;
    let at = |ms| start + Duration::from_millis(ms);
    let sample = |s: &mut Session, fast| {
        for id in 10..=12 {
            let mut other = Stream::new(start);
            other.ready = true;
            s.peers.insert(id, other);
        }
        s.pace_direct(|peer| {
            let mut p = lossy_hop(peer)?;
            p.rtt = Duration::from_millis(if fast { 10 } else { 950 });
            Some(p)
        });
        s.peers.retain(|&id, _| id == G.0);
    };
    sample(&mut h, true);
    h.peers.get_mut(&G.0).unwrap().next_ack = at(6000);
    let reports = |s: &mut Session, ms, value, dead| {
        let when = at(ms);
        for topic in 28..=33 {
            live(
                s,
                NetMsg::ModRaw {
                    data: vec![240, 28, topic, 29, value],
                },
                when,
            );
        }
        live(s, NetMsg::PlayerPosition(4, 3, dead, false), when);
        live(s, NetMsg::ModRaw { data: vec![91] }, when);
        packets(s, when)
            .into_iter()
            .map(|p| {
                let (header, data) = from_host(&p).unwrap();
                assert_eq!(header.kind, Kind::Realtime);
                protocol::decode(data).unwrap().traffic_kind()
            })
            .collect::<Vec<_>>()
    };
    // Not even a long run of identical reports may change the healthy rate.
    for tick in [5, 10, 15, 20] {
        assert_eq!(reports(&mut h, tick, 1, false).len(), 8);
    }
    for i in 1..=12 {
        live(&mut h, player_frame(i, false), at(40));
        assert_eq!(packets(&mut h, at(40)).len(), 1);
    }
    assert_eq!(reports(&mut h, 45, 1, false), ["lua_rpc"]);
    // Only equality is interesting at the edge. Both new flags and the
    // transition back to the original bytes must be visible.
    assert_eq!(reports(&mut h, 50, 2, true).len(), 8);
    assert_eq!(reports(&mut h, 55, 1, false).len(), 8);
    assert_eq!(reports(&mut h, 60, 1, false).len(), 8);
    sample(&mut h, false);
    assert_eq!(reports(&mut h, 160, 1, false), ["lua_rpc"]);
    assert_eq!(reports(&mut h, 2259, 1, false), ["lua_rpc"]);
    assert_eq!(reports(&mut h, 2260, 1, false).len(), 8);
    sample(&mut h, true);
    assert_eq!(reports(&mut h, 2270, 1, false).len(), 8);
    assert_eq!(reports(&mut h, 2280, 3, true).len(), 8);
    sample(&mut h, false);
    assert_eq!(reports(&mut h, 2290, 1, false).len(), 8);
}


#[test]
fn silent_single_record_survives_asymmetric_path_renewal_before_the_backoff_timer() {
    // A Direct guest may renew its link to the host without the other relayed
    // guest seeing a transport callback. The latter is still ready. A single
    // fragment can fill the reduced window and prevent a later Gap entirely.
    for delivered in [false, true] {
        let start = Instant::now();
        let (mut h, mut g) = pair(start);
        let at = start + Duration::from_secs(1);
        enqueue(&mut h, 41, at);
        let mut got = Vec::new();
        let original = packets(&mut h, at);
        if delivered {
            for raw in &original {
                got.extend(application(g.receive(H, raw, at)));
            }
        }
        // Lose the ACK as well as both probes. Only the recipient gets a
        // fresh connection event. Do not disturb the original stream IDs.
        for second in 1..=6 {
            let time = at + Duration::from_secs(second);
            let _ = packets(&mut h, time);
            let _ = packets(&mut g, time);
        }
        assert_eq!(h.peers[&G.0].flight.len(), 1);
        assert!(h.peers[&G.0].retry_after >= Duration::from_secs(8));
        let back = at + Duration::from_secs(7);
        assert!(g.connected_direct(H, back));
        let mut resumed = 0;
        for tick in 0..100 {
            let time = back + Duration::from_millis(tick * 25);
            for raw in packets(&mut g, time) {
                h.receive(G, &raw, time);
            }
            for raw in packets(&mut h, time) {
                let events = g.receive(H, &raw, time);
                resumed += events.iter().filter(|e| matches!(e, Event::Resumed(_))).count();
                got.extend(application(events));
            }
        }
        assert_eq!(resumed, 1);
        assert_eq!(got, [41], "delivered={delivered}");
        assert_eq!(h.stats(back + Duration::from_secs(3)).count, 0);
        // Any very late delivery through the previous route is idempotent.
        for raw in &original {
            assert!(application(g.receive(H, raw, back + Duration::from_secs(4))).is_empty());
        }
    }
}

#[test]
fn duplicate_ack_survives_writer_admission_and_a_declined_datagram() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_millis(100);
    enqueue(&mut g, 44, at);
    let original = packets(&mut g, at);
    assert_eq!(application(h.receive(G, &original[0], at)), [44]);
    assert!(application(h.receive(G, &original[0], at)).is_empty());
    enqueue(&mut h, 11, at);
    let mut refused = 0;
    h.poll(at, |_, data, _, _| {
        if from_host(&data).unwrap().0.kind == Kind::Ack {
            refused += 1;
            return false;
        }
        true
    });
    assert_eq!(refused, 1);
    enqueue(&mut h, 12, at + Duration::from_millis(1));
    let early = packets(&mut h, at + Duration::from_millis(1));
    assert_eq!(early.len(), 1);
    assert_eq!(from_host(&early[0]).unwrap().0.kind, Kind::Reliable);
    let retry = packets(&mut h, at + ACK_DELAY);
    assert_eq!(retry.len(), 1);
    assert_eq!(from_host(&retry[0]).unwrap().0.kind, Kind::Ack);
    g.receive(H, &retry[0], at + ACK_DELAY);
    assert!(g.peers[&H.0].flight.is_empty());
}

#[test]
fn duplicate_ack_is_cumulative_and_does_not_change_fresh_input_coalescing() {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = |ms: u64| start + Duration::from_millis(100 + ms);
    enqueue(&mut g, 44, at(0));
    let original = packets(&mut g, at(0));
    assert_eq!(application(h.receive(G, &original[0], at(0))), [44]);
    live(&mut h, player_frame(1, false), at(0));
    let dropped = packets(&mut h, at(0));
    assert_eq!(dropped.len(), 1);
    assert_eq!(from_host(&dropped[0]).unwrap().0.kind, Kind::Realtime);
    // A normal new action still coalesces with a position, as before.
    assert!(packets(&mut h, at(25)).is_empty());
    assert!(application(h.receive(G, &original[0], at(30))).is_empty());
    let mut declined = 0;
    h.poll(at(30), |_, data, _, _| {
        assert_eq!(from_host(&data).unwrap().0.kind, Kind::Ack);
        declined += 1;
        false
    });
    assert_eq!(declined, 1);
    // A second, distinct action and live datagrams arrive during backoff.
    enqueue(&mut g, 45, at(31));
    for raw in packets(&mut g, at(31)) {
        assert_eq!(application(h.receive(G, &raw, at(31))), [45]);
    }
    live(&mut h, player_frame(2, false), at(40));
    let lost = packets(&mut h, at(40));
    assert_eq!(lost.len(), 1);
    assert_eq!(from_host(&lost[0]).unwrap().0.kind, Kind::Realtime);
    assert!(packets(&mut h, at(54)).is_empty());
    let retry = packets(&mut h, at(55));
    assert_eq!(retry.len(), 1);
    assert_eq!(from_host(&retry[0]).unwrap().0.kind, Kind::Ack);
    g.receive(H, &retry[0], at(55));
    assert!(g.peers[&H.0].flight.is_empty());
    assert!(packets(&mut h, at(290)).is_empty());
    // Once confirmed there is no special treatment for later traffic.
    enqueue(&mut g, 46, at(310));
    for raw in packets(&mut g, at(310)) {
        assert_eq!(application(h.receive(G, &raw, at(310))), [46]);
    }
    enqueue(&mut h, 99, at(310));
    let outgoing = packets(&mut h, at(310));
    assert_eq!(outgoing.len(), 1);
    assert_eq!(application(g.receive(H, &outgoing[0], at(310))), [99]);
    assert!(g.peers[&H.0].flight.is_empty());
    assert!(packets(&mut h, at(335)).is_empty());
}
