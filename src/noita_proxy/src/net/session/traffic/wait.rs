//! Private clock for ordered action diagnostics. Observing the stopping
//! condition of the FIFO does not establish what happened inside the SDK.
//! The last observed stop labels at most 50 ms until the next session poll.
//! Charge the rest, the initial wait, and polls with no verdict to Other.
//! No player identity, payload, control over admission, or wire changes.
use super::{Duration, Instant};
use crate::net::protocol::Header;
use std::collections::VecDeque;

const LIMIT: usize = 128;
const SAMPLE: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::net::session) enum Stop {
    Budget,
    Closed,
    Count,
    Transport,
    Replay,
    Probe,
    Motion,
    Burst,
    #[default]
    Other,
}

const N: usize = Stop::Other as usize + 1;

struct Shot {
    at: Instant,
    last: Instant,
    observed: bool,
    spent: [Duration; N],
}

impl Shot {
    fn advance(&mut self, now: Instant, stop: Stop) {
        let span = now.saturating_duration_since(self.last);
        let covered = span.min(SAMPLE);
        self.spent[stop as usize] += covered;
        self.spent[Stop::Other as usize] += span - covered;
        self.last = self.last.max(now);
    }
}

#[derive(Default)]
pub(in crate::net::session) struct Ledger {
    pending: VecDeque<Shot>,
    stop: Stop,
    invalid: bool,
}

impl Ledger {
    pub(in crate::net::session) fn enabled() -> Option<Self> {
        (tracing::enabled!(target: "foxy_order", tracing::Level::DEBUG)
            && tracing::enabled!(target: "foxy_wait", tracing::Level::DEBUG))
        .then(Self::default)
    }

    pub(in crate::net::session) fn offered(&mut self, data: &[u8], now: Instant) {
        if self.invalid || !super::order::queued_fire(data) {
            return;
        }
        if self.pending.len() >= LIMIT {
            self.invalidate();
            return;
        }
        self.pending.push_back(Shot {
            at: now,
            last: now,
            observed: false,
            spent: [Duration::ZERO; N],
        });
    }

    fn invalidate(&mut self) {
        // Never guess that later markers match after losing a sample.
        self.invalid = true;
        self.pending.clear();
        tracing::debug!(target:"foxy_wait", "shot invalid");
    }

    pub(in crate::net::session) fn poll(&mut self, now: Instant) {
        for shot in &mut self.pending {
            // A shot that arrived after a blocked poll has not seen a
            // verdict yet, even if an earlier shot is still in that queue.
            let stop = if !shot.observed {
                Stop::Other
            } else {
                self.stop
            };
            shot.advance(now, stop);
            shot.observed = true;
        }
        self.stop = Stop::Other;
    }

    pub(in crate::net::session) fn ended(&mut self, stop: Stop) {
        self.stop = stop;
    }

    fn take(&mut self, at: Instant) -> Option<Shot> {
        if self.invalid {
            return None;
        }
        match self.pending.pop_front() {
            Some(shot) if shot.at == at => Some(shot),
            _ => {
                self.invalidate();
                None
            }
        }
    }

    pub(in crate::net::session) fn admitted(&mut self, at: Instant, header: &Header, index: usize) {
        if let Some(shot) = self.take(at) {
            let [
                budget,
                closed,
                count,
                transport,
                replay,
                probe,
                motion,
                burst,
                other,
            ] = shot.spent.map(|d| d.as_micros());
            tracing::debug!(target:"foxy_wait",
                concat!("shot seq={} index={} elapsed_us={} budget_us={} closed_us={} ",
                        "count_us={} transport_us={} replay_us={} probe_us={} motion_us={} ",
                        "burst_us={} other_us={} stream={:016x}"),
                header.sequence, index, shot.last.duration_since(at).as_micros(), budget,
                closed, count, transport, replay, probe, motion, burst, other, header.trace_stream());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{
        protocol::{self, Run},
        session::{MAX_FLIGHT_BYTES, NetMsg, Stream, traffic::Meter},
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn fire() -> Vec<u8> {
        protocol::encode(&NetMsg::ModRaw {
            data: b"\xf0\x1b\x1d\xc3key\xc4fire\xc5value\x1b".to_vec(),
        })
    }

    #[test]
    fn charge_each_action_only_after_its_own_first_observation() {
        let start = Instant::now();
        let data = fire();
        let mut book = Ledger::default();
        book.offered(b"opaque", start);
        book.offered(&data, start);
        book.poll(start);
        book.ended(Stop::Budget);
        book.offered(&data, start + ms(4));
        book.poll(start + ms(9));
        book.ended(Stop::Transport);
        book.poll(start + ms(100));
        book.poll(start + ms(101)); // unready or suspended
        let first = book.take(start).unwrap();
        let second = book.take(start + ms(4)).unwrap();
        for (sample, delay, other) in [(first, 9, 42), (second, 0, 47)] {
            assert_eq!(sample.spent[Stop::Budget as usize], ms(delay));
            assert_eq!(sample.spent[Stop::Transport as usize], ms(50));
            assert_eq!(sample.spent[Stop::Other as usize], ms(other));
            assert_eq!(
                sample.spent.into_iter().sum::<Duration>(),
                sample.last - sample.at
            );
        }
        assert!(!book.invalid && book.pending.is_empty());
    }

    #[test]
    fn exact_ties_are_fifo_and_mismatches_disable_attribution() {
        let now = Instant::now();
        let data = fire();
        let mut book = Ledger::default();
        for _ in 0..3 {
            book.offered(&data, now);
        }
        assert!(book.take(now).is_some());
        assert!(book.take(now).is_some());
        assert!(book.take(now + ms(1)).is_none());
        book.offered(&data, now);
        assert!(book.invalid && book.pending.is_empty());
        let mut full = Ledger::default();
        for _ in 0..LIMIT {
            full.offered(&data, now);
        }
        assert_eq!(full.pending.len(), LIMIT);
        full.offered(&data, now);
        assert!(full.invalid && full.pending.is_empty());
    }

    #[test]
    fn budget_and_decline_leave_the_same_bytes_for_next_admission() {
        let now = Instant::now();
        let run = Run {
            session: 8,
            epoch: 2,
        };
        for count in [1, 3] {
            let capture = |meter: bool| {
                let mut stream = Stream::new(now);
                stream.remote = 4;
                stream.traffic = meter.then(|| {
                    let mut meter = Meter::new(now);
                    meter.wait = Some(Ledger::default());
                    Box::new(meter)
                });
                for _ in 0..count {
                    stream.queue(fire(), "lua_rpc", true, now);
                }
                let mut declined = Vec::new();
                let mut deliver = Vec::new();
                let mut reject = |frame, _, _| {
                    declined.push(frame);
                    false
                };
                for (limit, expected) in [
                    (0, Stop::Closed),
                    (1, Stop::Budget),
                    (MAX_FLIGHT_BYTES, Stop::Transport),
                ] {
                    let stop = stream.send_reliable(2, run, now, limit, &mut reject);
                    assert_eq!(stop, expected);
                    assert_eq!(stream.pending.len(), count);
                    assert_eq!(stream.tx, 1);
                }
                stream.send_reliable(2, run, now + ms(1), MAX_FLIGHT_BYTES, &mut |frame, _, _| {
                    deliver.push(frame);
                    true
                });
                assert_eq!(declined.len(), 1);
                assert_eq!(declined[0], deliver[0]);
                assert!(stream.pending.is_empty());
                deliver
            };
            assert_eq!(capture(false), capture(true));
        }
    }
}
