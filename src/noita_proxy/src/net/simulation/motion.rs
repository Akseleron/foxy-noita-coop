//! Continuous genuine bitser / packed-FFI records with identical time,
//! cursor and character pose. Test-only payload inspection, never routing.
use super::*;

#[path = "motion_vectors.rs"]
mod vectors;
pub(super) use vectors::{FRAME_FIELD, Motion, NEW_CONTROLS, OLD_CONTROLS, OLD_LEN};
impl Motion {
    pub(super) fn sample(&self, ms: u32, few: bool) -> Option<Input> {
        let data = self.bytes(ms, few)?;
        let msg = if few {
            NetMsg::PlayerFrame { data }
        } else {
            NetMsg::ModRaw { data }
        };
        let mut frame = Input::new(msg);
        frame.old_reliable = false;
        frame.new_reliable = false;
        Some(frame)
    }
}

#[derive(Default, Debug)]
pub(super) struct State {
    last: u32,
    pub(super) regressions: u32,
    pub(super) applied: u32,
    pub(super) first: Option<u32>,
    pub(super) ages: Vec<u32>,
    pub(super) warm_peak: u32,
    pub(super) resumed_peak: Option<u32>,
}
impl State {
    pub(super) fn accept(&mut self, data: &[u8], offset: usize, end: u32, now: u32) {
        let index = offset + FRAME_FIELD;
        let stamp = u32::from_le_bytes(data[index..index + 4].try_into().unwrap());
        assert!(stamp <= now);
        self.regressions += u32::from(stamp < self.last);
        self.last = stamp;
        self.applied += 1;
        if self.first.is_none() && stamp >= end {
            self.first = Some(now - end);
        }
    }

    pub(super) fn record(&mut self, now: u32) {
        let age = now - self.last;
        self.ages.push(age);
        if now < WARM {
            self.warm_peak = self.warm_peak.max(age);
        } else if self.first.is_some() {
            self.resumed_peak = Some(self.resumed_peak.unwrap_or(0).max(age));
        }
    }
}

#[test]
fn actor_frames_are_equal_before_framing_and_motion_is_independent_of_actions() {
    let m = Motion::new(20);
    for ms in [0, 20, 500, 980, 1000, 25100] {
        let old = m.sample(ms, false).unwrap();
        let new = m.sample(ms, true).unwrap();
        let NetMsg::ModRaw { data: a } = protocol::decode(&old.wire).unwrap() else {
            panic!()
        };
        let NetMsg::PlayerFrame { data: b } = protocol::decode(&new.wire).unwrap() else {
            panic!()
        };
        assert_eq!(&a[28..107], &b[4..83]);
        assert_eq!(&a[119..140], &b[83..104]);
        assert_eq!(new.kind == "player_change", ms % 500 == 0);
    }
    let case = Case {
        players: 2,
        kbps: 128,
        outage: 5,
        ..SAMPLE
    };
    let result = run(case, true, Some(&m));
    assert!(!result.failed && result.motion_first.is_some());
    assert_eq!(
        (
            result.missing,
            result.duplicates,
            result.inversions,
            result.motion_backwards
        ),
        (0, 0, 0, 0)
    );
    assert!(result.motion_applied > 50);
    assert!(result.motion_age > 0 && result.motion_age < 5000);
}

#[test]
fn seven_destinations_on_a_thin_link_receive_input_before_and_after_a_cut() {
    // At 571 B/s per peer the reliable floor (256) exceeds the transient
    // admission limit (114). Sending reliable first used to prevent *any*
    // motion in the first eight seconds even with only 1% packet loss.
    let p = Case {
        players: 8,
        kbps: 32,
        rtt: 50,
        loss: 1,
        outage: 5,
        ..SAMPLE
    };
    let r = run(p, true, Some(&Motion::new(20)));
    assert_eq!(
        (
            r.failed,
            r.missing,
            r.duplicates,
            r.inversions,
            r.motion_backwards
        ),
        (false, 0, 0, 0, 0)
    );
    assert!(r.motion_first.is_some_and(|x| x < 2000), "{r:?}");
    assert!(
        r.motion_warm_peak < 5000 && r.motion_resumed_peak.is_some_and(|x| x < 5000),
        "{r:?}"
    );
    assert!(
        r.action_p95 < 24000 && r.convergence.is_some_and(|x| x < 24000),
        "{r:?}"
    );
}

#[test]
#[ignore = "explicit player workload via tools/network-bench.py --motion"]
fn matrix() {
    let path = std::env::var("FOXY_BENCH_CSV").unwrap();
    let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let build = std::env::var("FOXY_BENCH_BUILD").unwrap();
    assert!(matches!(build.as_str(), "few5" | "v417"));
    let few = build == "few5";
    writeln!(out,"build,profile,players,kbps,rtt_ms,loss_pct,outage_s,seed,age_p95_ms,critical_p95_ms,max_bytes,max_age_ms,fresh_ms,converged_ms,drain_ms,expected,missing,duplicates,inversions,wire_bytes,failed,actor_age_ms,actor_fresh_ms,actor_applied,actor_backwards,actor_skipped,unsent_bytes,unsent_age_ms,actor_warm_peak_ms,actor_resumed_peak_ms").unwrap();
    for period in [20, 200] {
        let motion = Motion::new(period);
        for players in [2, 4, 8] {
            for kbps in [32, 64, 128, 256] {
                for (rtt, loss) in [(50, 1), (200, 5), (500, 15)] {
                    for outage in [5, 30] {
                        let p = Case {
                            players,
                            kbps,
                            rtt,
                            loss,
                            outage,
                            ..SAMPLE
                        };
                        let r = run(p, few, Some(&motion));
                        writeln!(out,"{build},{}Hz,{players},{kbps},{rtt},{loss},{outage},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                            1000/period,p.seed(),r.age_p95,r.action_p95,r.max_bytes,r.max_age,optional(r.first_fresh),optional(r.convergence),optional(r.drained),
                            r.expected,r.missing,r.duplicates,r.inversions,r.wire,u8::from(r.failed),
                            r.motion_age,optional(r.motion_first),r.motion_applied,r.motion_backwards,(players-1)*p.stop()/period-r.motion_applied,r.max_unsent_bytes,r.max_unsent_age,r.motion_warm_peak,optional(r.motion_resumed_peak)).unwrap();
                    }
                }
            }
        }
    }
    out.flush().unwrap();
}
