//! Bursts of opaque ordered bytes alongside identical packed player inputs.
//! The simulator models a single Steam socket with a fair share of the
//! specified room uplink. No Steam client, credentials or real network.
use super::super::session::SteamPath;
use super::*;

const START: u32 = 1200;
const DEST: OmniPeerId = OmniPeerId(100);

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    applied: u32,
    age_p95: u32,
    age_max: u32,
    first_fresh: u32,
    peak_pending: u32,
    peak_held: usize,
    oldest_held: u32,
    ordered_done: u32,
    acknowledged: u32,
    declines: u64,
    wire_bytes: u64,
    max_reliable: usize,
    retries: u64,
    ordered: usize,
}

fn path(link: &Link) -> Option<SteamPath> {
    Some(SteamPath {
        rate: link.p.rate() as i32,
        pending: link.pending as i32,
        ping: link.p.rtt as i32,
    })
}

fn sessions(p: Case, clock: Instant) -> (Session, Session) {
    let mut sender = Session::new(HOST, true, 42, 1234);
    let mut receiver = Receiver::new(p, 0, clock);
    assert_eq!(receiver.id, DEST);
    assert!(sender.connected(DEST, clock));
    for _ in 0..6 {
        assert!(
            sender
                .poll(clock, |id, wire, _, _| {
                    assert_eq!(id, DEST);
                    receiver.handle(p, clock, 0, wire);
                    true
                })
                .is_empty()
        );
        assert!(
            receiver
                .new
                .poll(clock, |to, wire, _, _| {
                    assert_eq!(to, HOST);
                    assert!(
                        sender
                            .receive(DEST, &wire, clock)
                            .iter()
                            .all(|e| matches!(e, Event::Connected(DEST)))
                    );
                    true
                })
                .is_empty()
        );
    }
    (sender, receiver.new)
}

fn transfer(p: Case, size: usize, seed: u32) -> Outcome {
    with_controls(p, size, seed, false)
}

fn with_controls(p: Case, size: usize, seed: u32, rapid: bool) -> Outcome {
    let base = Instant::now();
    let (mut h, mut g) = sessions(p, base);
    let mut forward = Link::new(p, p.seed() ^ seed);
    let mut back = Link::new(p, (p.seed() ^ seed).rotate_left(8));
    let input = motion::Motion::new(TICK);
    let mut poses = motion::State::default();
    let mut rng = Rng(SEED);
    let ordered = [
        (
            START,
            (0..size).map(|_| rng.next(256) as u8).collect::<Vec<u8>>(),
        ),
        (START + TICK, b"action-one".to_vec()),
        (START + 200, b"action-two".to_vec()),
    ];
    // Fixed sampling window for both implementations. Continue the
    // motion load until all three actions have arrived and been ACKed.
    let stop = START + 1000 + p.rtt * 3 + size as u32 * 1000 / p.rate();
    let mut received = 0;
    let mut acked = None;
    let mut done = None;
    let mut peak_held = 0;
    let mut oldest_held = 0;
    let mut max_reliable = 0;
    let mut applied = 0;
    for ms in (0..=120_000).step_by(TICK as usize) {
        let now = base + Duration::from_secs(1) + Duration::from_millis(ms as u64);
        if ms % 500 == 0 {
            h.pace_steam(|_| path(&forward));
            g.pace_steam(|_| path(&back));
        }
        for wire in forward.tick(ms) {
            for event in g.receive(HOST, &wire, now) {
                match event {
                    Event::Message(HOST, NetMsg::PlayerFrame { data }) => {
                        poses.accept(&data, motion::NEW_CONTROLS, START, ms);
                        applied += u32::from((START..stop).contains(&ms));
                    }
                    Event::Message(HOST, NetMsg::ModRaw { data }) => {
                        assert!(received < ordered.len(), "duplicate ordered message");
                        assert!(ordered[received].1 == data, "wrong data or inverted order");
                        received += 1;
                        if received == ordered.len() {
                            done = Some(ms - START);
                        }
                    }
                    event => panic!("unexpected forward event {event:?}"),
                }
            }
        }
        for wire in back.tick(ms) {
            assert!(h.receive(DEST, &wire, now).is_empty());
        }
        assert!(
            g.poll(now, |_, wire, rel, age| back.few(ms, wire, rel, age))
                .is_empty()
        );
        if (START..stop).contains(&ms) {
            poses.record(ms);
        }
        for (at, data) in &ordered {
            if *at == ms {
                let item = Input::new(NetMsg::ModRaw { data: data.clone() });
                assert_eq!(item.kind, "lua_rpc");
                h.queue(Some(DEST), item.wire, item.kind, true, now);
            }
        }
        if ms < stop || acked.is_none() {
            let item = if rapid {
                let mut data = input.bytes(ms, true).unwrap();
                // Alternate the walk buttons at 10 Hz instead of 2 Hz.
                data[motion::NEW_CONTROLS + 77] = if (ms / 100).is_multiple_of(2) {
                    0x8a
                } else {
                    0x4a
                };
                if ms.is_multiple_of(100) {
                    data[0] |= 8;
                }
                Input::new(NetMsg::PlayerFrame { data })
            } else {
                input.sample(ms, true).unwrap()
            };
            h.queue(Some(DEST), item.wire, item.kind, false, now);
        }
        let events = h.poll(now, |id, wire, rel, age| {
            assert_eq!(id, DEST);
            if rel == Reliability::Reliable {
                max_reliable = max_reliable.max(wire.len());
            }
            forward.few(ms, wire, rel, age)
        });
        assert!(events.is_empty(), "{events:?}");
        let snapshot = h.stats(now);
        assert!(!snapshot.failed);
        peak_held = peak_held.max(snapshot.bytes);
        oldest_held = oldest_held.max(snapshot.age.as_millis() as u32);
        if received == ordered.len()
            && snapshot.count == 0
            && !forward.reliable_pending()
            && !back.reliable_pending()
        {
            acked.get_or_insert(ms - START);
            if ms >= stop + 2 * p.rtt + 2000 {
                assert_eq!(poses.regressions, 0);
                poses.ages.sort_unstable();
                return Outcome {
                    applied,
                    age_p95: percentile(&poses.ages, 95),
                    age_max: *poses.ages.last().unwrap(),
                    first_fresh: poses.first.expect("no motion after start"),
                    peak_pending: forward.peak,
                    peak_held,
                    oldest_held,
                    ordered_done: done.unwrap(),
                    acknowledged: acked.unwrap(),
                    declines: forward.best_effort_declined,
                    wire_bytes: forward.wire_bytes,
                    max_reliable,
                    retries: snapshot.retransmits,
                    ordered: received,
                };
            }
        }
    }
    panic!("failed to drain {p:?}, {received} ordered actions arrived, done at {done:?}")
}

fn cases() -> [(Case, usize); 7] {
    [
        (2, 5000, 20, 0, 32768),
        (2, 128, 200, 5, 32768),
        (2, 32, 500, 0, 24576),
        (2, 32, 500, 15, 24576),
        (5, 128, 200, 5, 24576),
        (5, 32, 500, 5, 4096),
        (8, 32, 500, 15, 4096),
    ]
    .map(|(players, kbps, rtt, loss, size)| {
        (
            Case {
                players,
                kbps,
                rtt,
                loss,
                outage: 0,
                replace: false,
                bulk: true,
            },
            size,
        )
    })
}

#[test]
#[ignore = "Deterministic Steam admission experiment with continuous packed inputs"]
fn steam_bulk_measurement() {
    report(false);
}

#[test]
#[ignore = "High-frequency button changes while the ordered sender is busy"]
fn steam_rapid_controls_measurement() {
    report(true);
}

fn report(rapid: bool) {
    println!(
        "players,kbps,rtt_ms,loss_pct,payload,seed,applied,p95_ms,max_ms,first_ms,pending_bytes,held_bytes,oldest_ms,delivered_ms,acked_ms,declines,wire_bytes,max_frame,retries,events"
    );
    for (p, size) in cases() {
        for seed in 0..7 {
            let r = with_controls(p, size, seed, rapid);
            assert!(
                r.applied > 0 && r.ordered == 3 && r.acknowledged < 60_000,
                "{p:?} {seed} {r:?}"
            );
            println!(
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                p.players,
                p.kbps,
                p.rtt,
                p.loss,
                size,
                seed,
                r.applied,
                r.age_p95,
                r.age_max,
                r.first_fresh,
                r.peak_pending,
                r.peak_held,
                r.oldest_held,
                r.ordered_done,
                r.acknowledged,
                r.declines,
                r.wire_bytes,
                r.max_reliable,
                r.retries,
                r.ordered
            );
        }
    }
}

#[test]
fn narrow_steam_bulk_transfer_still_allows_fresh_motion() {
    // At 4 KB/s the first full 24 KiB record used to leave the sender
    // without an opportunity for input for 6 s. A premature probe then
    // duplicated that work before an ACK could arrive.
    let (case, size) = cases()[2];
    let row = transfer(case, size, 0);
    assert_eq!(row.ordered, 3);
    assert!(row.max_reliable <= 1200, "{row:?}");
    assert!(row.age_p95 <= 1200, "{row:?}");
    assert!(
        row.ordered_done < 12000 && row.acknowledged < 12500,
        "{row:?}"
    );
    assert_eq!(row.retries, 0);
}

#[test]
fn rapid_button_edges_do_not_starve_a_split_ordered_record() {
    // At 571 B/s the pending tail of an admitted urgent movement can
    // outlast the interval before the next button change.
    for index in [5, 6] {
        let (p, size) = cases()[index];
        let row = with_controls(Case { loss: 0, ..p }, size, 0, true);
        assert!(row.applied > 1 && row.ordered_done < 20_000, "{row:?}");
        assert_eq!(row.ordered, 3);
    }
}
