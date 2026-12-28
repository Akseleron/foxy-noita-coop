//! Virtual time. Drop the tail (or its ACK), then deliver both directions
//! with a fixed delay. No new ordered action may help expose this gap.
use super::*;

struct ResultRow {
    first_ms: u64,
    drained_ms: u64,
    bytes: usize,
    resumed: usize,
    repeats: usize,
}

fn exercise(seconds: u64, rtt_ms: u64, reopened: bool, delivered: bool, count: u8) -> ResultRow {
    let start = Instant::now();
    let (mut h, mut g) = pair(start);
    let at = start + Duration::from_secs(1);
    let mut originals = Vec::new();
    let mut got = Vec::new();
    let mut result = ResultRow {
        first_ms: 0,
        drained_ms: 0,
        bytes: 0,
        resumed: 0,
        repeats: 0,
    };
    for n in 1..=count {
        enqueue(&mut h, n, at);
        for raw in packets(&mut h, at) {
            if delivered {
                got.extend(application(g.receive(H, &raw, at)));
            }
            originals.push(raw);
        }
    }
    assert_eq!(h.peers[&G.0].flight.len(), count as usize);
    assert_eq!(got.len(), if delivered { count as usize } else { 0 });
    for second in 1..seconds {
        let now = at + Duration::from_secs(second);
        let _lost = (packets(&mut h, now), packets(&mut g, now));
    }
    let back = at + Duration::from_secs(seconds);
    if reopened {
        assert!(g.connected_direct(H, back));
    }
    let mut path: VecDeque<(u64, bool, Vec<u8>)> = VecDeque::new();
    let mut complete = false;
    for ms in (0..=60_000).step_by(25) {
        let now = back + Duration::from_millis(ms);
        while path.front().is_some_and(|(due, _, _)| *due <= ms) {
            let (_, to_guest, raw) = path.pop_front().unwrap();
            let events = if to_guest {
                g.receive(H, &raw, now)
            } else {
                h.receive(G, &raw, now)
            };
            for event in events {
                match event {
                    Event::Resumed(H) if to_guest => result.resumed += 1,
                    Event::Message(H, NetMsg::ModRaw { data }) if to_guest => {
                        if got.is_empty() {
                            result.first_ms = ms;
                        }
                        got.push(data[0]);
                    }
                    other => panic!("unexpected event {other:?}"),
                }
            }
        }
        for (to_guest, stream) in [(true, &mut h), (false, &mut g)] {
            for raw in packets(stream, now) {
                if to_guest
                    && matches!(
                        from_host(&raw).unwrap().0.kind,
                        Kind::Reliable | Kind::Batch
                    )
                {
                    result.repeats += 1;
                }
                result.bytes += raw.len();
                path.push_back((ms + rtt_ms / 2, to_guest, raw));
            }
        }
        if !complete && h.stats(now).count == 0 && g.peers[&H.0].ready {
            complete = true;
            result.drained_ms = ms;
            // Deliver the original copy after the replay and its ACK.
            for raw in &originals {
                got.extend(application(g.receive(H, raw, now)));
            }
        }
        if complete && ms >= result.drained_ms + 1_000 {
            break;
        }
    }
    assert!(
        complete,
        "no convergence {seconds}/{rtt_ms}/{reopened}/{delivered}"
    );
    assert_eq!(got, (1..=count).collect::<Vec<_>>());
    assert_eq!(result.resumed, usize::from(reopened));
    assert!(!g.peers[&H.0].gap);
    result
}

#[test]
fn silent_tail_or_lost_ack_fixed_delay_grid() {
    for seconds in [2, 5, 7, 15, 27, 30, 120, 720] {
        for rtt in [50, 200, 500] {
            for reopened in [false, true] {
                for delivered in [false, true] {
                    for count in [1, 3] {
                        let row = exercise(seconds, rtt, reopened, delivered, count);
                        eprintln!(
                            "TAIL {seconds} {rtt} {} {} {count} {} {} {} {} {}",
                            u8::from(reopened),
                            u8::from(delivered),
                            row.first_ms,
                            row.drained_ms,
                            row.bytes,
                            row.resumed,
                            row.repeats
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn brief_renewal_must_not_back_off_once_per_missing_fragment() {
    // At 500 ms RTT the old timer needed more than 21 seconds for three
    // records. One extra confirmation round must cover the whole suffix.
    for count in [1, 3] {
        for reopened in [false, true] {
            for seconds in [2, 7, 27, 720] {
                let row = exercise(seconds, 500, reopened, false, count);
                assert!(row.drained_ms <= 2_500, "drained in {} ms", row.drained_ms);
                let ack_only = exercise(seconds, 500, reopened, true, count);
                assert!(ack_only.drained_ms <= 500);
            }
        }
    }
}
