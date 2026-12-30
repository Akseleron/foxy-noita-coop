//! Keep gameplay inputs and the distribution of loss constant. Vary only
//! the seed of the two network directions. Observe the original p95 sample
//! stream, including the old world position held after the blackout.
use super::*;

/// Admission and serialization draw from one generator per direction. Recording
/// both calls lets us check where two equal initial seeds stop describing the
/// same losses. Retain only metadata for these synthetic FEW5 streams.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Draws {
    sender: u64,
    target: u64,
    events: Vec<Draw>,
}

#[derive(Debug, PartialEq, Eq)]
struct Draw {
    ms: u32,
    phase: &'static str,
    kind: protocol::Kind,
    seq: u64,
    ack: u64,
    size: usize,
    reliable: bool,
    before: u32,
    after: u32,
    attempts: u32,
    lost: bool,
    pending: u32,
    age_ms: u128,
    blocked_ms: u128,
}

impl Draws {
    pub(super) fn new(sender: u64, target: u64) -> Self {
        Self {
            sender,
            target,
            events: vec![],
        }
    }

    pub(super) fn observe(
        &mut self,
        ms: u32,
        wire: &[u8],
        reliable: bool,
        state: (u32, u32),
        admission: Option<(u32, bool)>,
    ) {
        let (h, _) = protocol::Header::parse_record(
            wire,
            protocol::Run {
                session: 1234,
                epoch: 1,
            },
            self.sender,
            self.target,
        )
        .expect("only synthetic FEW5 frames");
        let (attempts, lost) = admission.unwrap_or_default();
        self.events.push(Draw {
            ms,
            phase: if admission.is_some() {
                "send"
            } else {
                "jitter"
            },
            kind: h.kind,
            seq: h.sequence,
            ack: h.ack,
            size: wire.len(),
            reliable,
            before: state.0,
            after: state.1,
            attempts,
            lost,
            pending: 0,
            age_ms: 0,
            blocked_ms: 0,
        });
    }

    pub(super) fn denied(
        &mut self,
        ms: u32,
        wire: &[u8],
        state: u32,
        pending: u32,
        wait: flow::Admission,
    ) {
        // A denial consumes no random draw and never reaches the FIFO.
        self.observe(ms, wire, true, (state, state), None);
        let event = self.events.last_mut().unwrap();
        event.phase = "budget";
        event.pending = pending;
        event.age_ms = wait.age.as_millis();
        event.blocked_ms = wait.blocked.as_millis();
    }

    fn export(&self, f: &mut impl Write, prefix: &str) {
        for d in &self.events {
            let Draw {
                ms,
                phase,
                kind,
                seq,
                ack,
                size,
                reliable,
                before,
                after,
                attempts,
                lost,
                pending,
                age_ms,
                blocked_ms,
            } = d;
            writeln!(f,"{prefix},{ms},{phase},{kind:?},{seq},{ack},{size},{},{before},{after},{attempts},{},{pending},{age_ms},{blocked_ms}",u8::from(*reliable),u8::from(*lost)).unwrap();
        }
    }
}

#[test]
fn observing_rng_draws_preserves_all_results() {
    let p = Case { loss: 15, ..SAMPLE };
    let plain = simulate(p, true);
    let mut observed = run_seeded_observed(p, true, None, p.seed(), true, |_, _, _| {});
    assert_eq!(observed.draws.len(), (p.players - 1) as usize);
    for (_, forward, back) in observed.draws.drain(..) {
        for stream in [forward, back] {
            assert!(
                stream
                    .events
                    .iter()
                    .any(|d| d.phase == "send" && d.ms >= p.end())
            );
            assert!(stream.events.iter().any(|d| d.phase == "jitter"));
            assert!(
                stream
                    .events
                    .windows(2)
                    .all(|pair| pair[0].after == pair[1].before)
            );
        }
    }
    assert_eq!(observed, plain);
}

/// Observer metadata on synthetic positions only. No game record is saved.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Arrival {
    pub(super) seat: u64,
    pub(super) produced: u32,
    pub(super) delivered: u32,
    pub(super) transit: Transit,
}

impl Arrival {
    fn intervals(&self, cut_end: u32) -> [u32; 6] {
        let t = self.transit;
        let times = [
            cut_end,
            self.produced,
            t.accepted,
            t.serialized,
            t.network_due,
            t.ordered_due,
            self.delivered,
        ];
        let intervals = std::array::from_fn(|i| times[i + 1].checked_sub(times[i]).unwrap());
        assert!(t.charged > 0);
        assert!(intervals[5] < TICK);
        assert_eq!(intervals.iter().sum::<u32>(), self.delivered - cut_end);
        intervals
    }
}

#[test]
fn fresh_positions_split_admission_serialization_and_ordering() {
    let r = Arrival {
        seat: 1,
        produced: 2100,
        delivered: 2380,
        transit: Transit {
            attempt_id: 8,
            accepted: 2160,
            bytes_ahead: 140,
            charged: 54,
            serialized: 2280,
            network_due: 2330,
            ordered_due: 2361,
        },
    };
    assert_eq!(r.intervals(2000), [100, 60, 120, 50, 31, 19]);
}

#[derive(Default)]
struct Samples {
    all: Vec<u32>,
    after_fresh: Vec<u32>,
    before_fresh: usize,
    at_least_cut: usize,
}

impl Samples {
    fn record(&mut self, p: Case, ms: u32, age: u32, fresh: bool) {
        assert!(!p.offline(ms));
        self.all.push(age);
        self.at_least_cut += usize::from(age >= p.outage * 1_000);
        if ms >= p.end() {
            if fresh {
                self.after_fresh.push(age);
            } else {
                self.before_fresh += 1;
            }
        }
    }
}

#[test]
fn one_more_held_sample_can_move_the_percentile_across_the_entire_cut() {
    // 7 guests x (8 s warm + 12 s after the cut) x 10 observations/s.
    for (held, expected) in [(70, 100), (71, 30_100)] {
        let p = Case {
            players: 8,
            outage: 30,
            ..SAMPLE
        };
        let mut s = Samples::default();
        for peer in 0..7 {
            for ms in (0..p.stop()).step_by(100) {
                if !p.offline(ms) {
                    let old = ms >= p.end() && (ms - p.end()) / 100 * 7 + peer < held;
                    s.record(p, ms, if old { 30_100 } else { 100 }, ms >= p.end() && !old);
                }
            }
        }
        s.all.sort_unstable();
        assert_eq!(s.before_fresh, held as usize);
        assert_eq!(s.at_least_cut, held as usize);
        assert_eq!(percentile(&s.all, 95), expected);
        assert_eq!(percentile(&s.after_fresh, 95), 100);
    }
}

#[test]
#[ignore = "explicit paired return-path study in the shared QA slot"]
fn matrix() {
    let mut out = std::io::BufWriter::new(
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(std::env::var("FOXY_BOUNDARY_CSV").unwrap())
            .unwrap(),
    );
    writeln!(out, "players,kbps,rtt_ms,loss_pct,outage_s,hz,trial,seed,expected,age_p95_ms,critical_p95_ms,fresh_ms,converged_ms,wire_bytes,samples,before_fresh,samples_at_least_cut,fresh_samples,fresh_p95_ms,actor_p95_ms,actor_fresh_ms").unwrap();
    let mut arrivals = std::env::var_os("FOXY_ARRIVAL_CSV").map(|p| {
        let handle = std::fs::OpenOptions::new().create_new(true).write(true).open(p).unwrap();
        let mut file = std::io::BufWriter::new(handle);
        writeln!(file, "players,kbps,rtt_ms,loss_pct,outage_s,hz,trial,seed,seat,first_ms,source_ms,admission_ms,serialization_ms,network_ms,ordering_ms,rounding_ms,bytes_ahead,charged,attempt_id").unwrap();
        file
    });
    let mut draws = std::env::var_os("FOXY_DRAWS_CSV").map(|p| {
        let handle = std::fs::OpenOptions::new().create_new(true).write(true).open(p).unwrap();
        let mut file=std::io::BufWriter::new(handle);
        writeln!(file,"players,kbps,rtt_ms,loss_pct,outage_s,hz,trial,seed,seat,direction,ms,phase,kind,seq,ack,size,reliable,before,after,attempts,lost,pending,age_ms,blocked_ms").unwrap();
        file
    });
    for (players, kbps, rtt, loss, outage, hz) in [
        (8, 64, 50, 15, 30, 0),
        (8, 128, 50, 15, 30, 0),
        (4, 32, 50, 1, 30, 50),
        (4, 128, 50, 1, 30, 50),
        (8, 32, 500, 15, 5, 50),
        (4, 32, 50, 15, 120, 0),
    ] {
        let p = Case {
            players,
            kbps,
            rtt,
            loss,
            outage,
            ..SAMPLE
        };
        let motion = (hz != 0).then(|| motion::Motion::new(1000 / hz));
        for trial in 0..3u32 {
            let seed = p.seed() ^ trial;
            let mut s = Samples::default();
            let r = run_seeded_observed(
                p,
                true,
                motion.as_ref(),
                seed,
                draws.is_some(),
                |ms, age, fresh| s.record(p, ms, age, fresh),
            );
            assert!(!r.failed && r.expected > 0 && r.drained.is_some());
            assert_eq!(
                (r.missing, r.duplicates, r.inversions, r.motion_backwards),
                (0, 0, 0, 0)
            );
            assert_eq!(s.all.len(), ((players - 1) * (WARM + AFTER) / 100) as usize);
            assert_eq!(
                s.before_fresh + s.after_fresh.len(),
                ((players - 1) * AFTER / 100) as usize
            );
            assert!(!s.after_fresh.is_empty());
            if let Some(f) = &mut draws {
                assert_eq!(r.draws.len(), (players - 1) as usize);
                for (seat, forward, back) in &r.draws {
                    let who = format!(
                        "{players},{kbps},{rtt},{loss},{outage},{hz},{trial},{seed},{seat}"
                    );
                    forward.export(f, &format!("{who},forward"));
                    back.export(f, &format!("{who},back"));
                }
            }
            let mut seats = std::collections::BTreeSet::new();
            for arrival in &r.first_des {
                let seat = arrival.seat;
                assert!(seat < u64::from(players - 1) && seats.insert(seat));
                let parts = arrival.intervals(p.end());
                if let Some(f) = &mut arrivals {
                    let first = arrival.delivered - p.end();
                    let [
                        source,
                        admission,
                        serialization,
                        network,
                        ordering,
                        rounding,
                    ] = parts;
                    writeln!(f,"{players},{kbps},{rtt},{loss},{outage},{hz},{trial},{seed},{seat},{first},{source},{admission},{serialization},{network},{ordering},{rounding},{},{},{}",arrival.transit.bytes_ahead,arrival.transit.charged,arrival.transit.attempt_id).unwrap();
                }
            }
            assert_eq!(seats.len(), (players - 1) as usize);
            assert_eq!(
                r.first_des.iter().map(|v| v.delivered - p.end()).max(),
                r.first_fresh
            );
            s.all.sort_unstable();
            s.after_fresh.sort_unstable();
            assert_eq!(percentile(&s.all, 95), r.age_p95);
            let (pose, pose_fresh) = if motion.is_some() {
                assert!(r.motion_applied > 0);
                (
                    r.motion_age.to_string(),
                    r.motion_first.unwrap().to_string(),
                )
            } else {
                ("NA".to_owned(), "NA".to_owned())
            };
            writeln!(out, "{players},{kbps},{rtt},{loss},{outage},{hz},{trial},{seed},{},{},{},{},{},{},{},{},{},{},{},{pose},{pose_fresh}",
                r.expected, r.age_p95, r.action_p95, r.first_fresh.unwrap(), r.convergence.unwrap(), r.wire,
                s.all.len(), s.before_fresh, s.at_least_cut, s.after_fresh.len(), percentile(&s.after_fresh, 95)).unwrap();
        }
    }
    if let Some(mut f) = arrivals {
        f.flush().unwrap();
    }
    if let Some(mut f) = draws {
        f.flush().unwrap();
    }
    out.flush().unwrap();
}
