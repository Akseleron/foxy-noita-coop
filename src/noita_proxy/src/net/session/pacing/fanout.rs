//! Direct has a star topology. A guest knows the QUIC statistics of the
//! host, not those of the final recipient of a relayed record. A fast first
//! hop is not evidence that the final hop can carry a full-rate stream.
//! These hints pace replaceable samples only. They never acknowledge a
//! record, invalidate a body or put a player into recovery.
use super::{Duration, Window};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Fanout {
    contributors: u8,
    indirect: bool,
    moves: u8,
    unanswered: usize,
    until: Option<Instant>,
}

impl Fanout {
    pub(super) fn configure(&mut self, peers: usize, indirect: bool) {
        let path = indirect && peers > 1;
        let count = peers.min(8) as u8;
        if path != self.indirect || count != self.contributors {
            self.moves = 0;
            self.unanswered = 0;
        }
        if path != self.indirect {
            self.until = None;
        }
        self.contributors = count;
        self.indirect = path;
    }

    pub(super) fn pressure(&self) -> u32 {
        if self.until.is_some() { 3 } else { 0 }
    }

    pub(super) fn confirmed(&mut self, elapsed: Duration) {
        if elapsed < Duration::from_millis(80) {
            self.until = None;
        }
    }

    pub(super) fn floor(&self, pressure: u32) -> Duration {
        if self.contributors < 2 {
            return Duration::ZERO;
        }
        let per_source = match pressure.max(self.pressure()) {
            0 => 0,
            1 => 20,
            2 => 55,
            _ => 110,
        };
        Duration::from_millis((per_source * u64::from(self.contributors)).min(650))
    }
}

impl Window {
    pub(in crate::net::session) fn repeat_delay(
        &self,
        now: Instant,
        heard: Instant,
    ) -> Option<Duration> {
        if self.fanout.contributors < 2 {
            return None;
        }
        match self.congestion().max(self.fanout.pressure()) {
            // Warm history on healthy shared routes, without delaying any
            // packet. At a suspected transition the only candidates are
            // byte-identical copies already admitted at least twice.
            0 | 1 if self.await_motion_reply(now, heard) => Some(Duration::from_millis(1350)),
            0 | 1 if self.fanout.contributors >= 3 => Some(Duration::ZERO),
            0 | 1 => None,
            2 => Some(Duration::from_millis(1350)),
            _ => Some(Duration::from_millis(2200)),
        }
    }

    pub(in crate::net::session) fn note_return(&mut self) {
        self.fanout.moves = 0;
        self.fanout.unanswered = 0;
    }

    pub(in crate::net::session) fn note_motion(&mut self, bytes: usize) {
        let path = &mut self.fanout;
        if path.indirect || path.contributors >= 3 {
            path.moves = path.moves.saturating_add(1);
            path.unanswered = path.unanswered.saturating_add(bytes);
        }
    }

    // Before the first regular path observation, limit the speculative
    // motion burst to roughly one datagram across a shared hop. This is
    // not an ACK. Return traffic from that recipient immediately ends the
    // hold. At 120 ms the ordinary backoff and liveness rules take over.
    pub(in crate::net::session) fn await_motion_reply(&self, now: Instant, heard: Instant) -> bool {
        let p = &self.fanout;
        p.contributors >= 3
            && p.moves >= 2
            && p.unanswered.saturating_mul(usize::from(p.contributors)) >= 1200
            && (Duration::from_millis(45)..Duration::from_millis(120))
                .contains(&now.saturating_duration_since(heard))
    }

    pub(in crate::net::session) fn probe_relay(
        &mut self,
        now: Instant,
        heard: Instant,
        pending: Option<Instant>,
    ) {
        let path = &mut self.fanout;
        if !path.indirect {
            return;
        }
        let quiet =
            path.moves >= 4 && now.saturating_duration_since(heard) >= Duration::from_millis(120);
        // A 200–300 ms RTT with a steady stream in both directions is
        // normal on some links. Do not equate it with an unanswered hop.
        let waiting = pending.is_some_and(|sent| {
            let age = now.saturating_duration_since(sent);
            age >= Duration::from_millis(600)
                || (age >= Duration::from_millis(180)
                    && now.saturating_duration_since(heard) >= Duration::from_millis(80))
        });
        if quiet || waiting {
            path.until = Some(now + Duration::from_millis(1350));
            path.moves = 0;
        } else if path.until.is_some_and(|until| now >= until) {
            path.until = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unanswered_motion_budget_is_per_recipient_bounded_and_only_for_shared_direct() {
        let t = Instant::now();
        let held = |w: &Window, ms| w.await_motion_reply(t + Duration::from_millis(ms), t);
        for n in 0..=8 {
            for relay in [false, true] {
                let mut w = Window::default();
                w.fanout.configure(n, relay);
                w.note_motion(149);
                w.note_motion(150);
                assert_eq!(held(&w, 60), n > 4);
                w.note_motion(1);
                assert!(!held(&w, 44));
                assert_eq!(held(&w, 45), n >= 4);
                assert_eq!(held(&w, 119), n >= 4);
                assert!(!held(&w, 120));
                w.note_motion(usize::MAX);
                assert_eq!(held(&w, 60), n >= 3);
                w.note_return();
                assert!(!held(&w, 60));
                w.note_motion(1600);
                assert!(!held(&w, 60));
                w.note_motion(1);
                w.fanout.configure(6 - (n % 2), !relay);
                assert!(!held(&w, 60));
                assert_eq!(w.fanout.pressure(), 0);
            }
        }
    }

    #[test]
    fn only_a_busy_unanswered_relay_pauses_and_a_short_confirmation_releases_it() {
        let start = Instant::now();
        let mut w = Window::default();
        for (peers, indirect) in [(1, false), (1, true), (4, false), (4, true)] {
            w.fanout.configure(peers, indirect);
            let tight = peers > 1 && indirect;
            for step in 0..4 {
                w.note_motion(100);
                w.probe_relay(start + Duration::from_millis(119), start, None);
                assert_eq!(w.fanout.pressure(), 0);
                if step != 3 {
                    w.probe_relay(start + Duration::from_millis(120), start, None);
                    assert_eq!(w.fanout.pressure(), 0);
                }
            }
            w.probe_relay(start + Duration::from_millis(120), start, None);
            assert_eq!(w.fanout.pressure(), if tight { 3 } else { 0 });
            w.fanout.confirmed(Duration::from_millis(80));
            assert_eq!(w.fanout.pressure(), if tight { 3 } else { 0 });
            w.fanout.confirmed(Duration::from_millis(79));
            assert_eq!(w.fanout.pressure(), 0);
            w.probe_relay(start + Duration::from_millis(179), start, Some(start));
            assert_eq!(w.fanout.pressure(), 0);
            w.probe_relay(start + Duration::from_millis(180), start, Some(start));
            assert_eq!(w.fanout.pressure(), if tight { 3 } else { 0 });
            w.probe_relay(start + Duration::from_millis(1530), start, None);
            assert_eq!(w.fanout.pressure(), 0);
        }
    }

    #[test]
    fn uninterrupted_returns_with_normal_mobile_rtt_do_not_penalize_a_relay() {
        let start = Instant::now();
        let mut window = Window::default();
        window.fanout.configure(4, true);
        for n in 1..=140 {
            let now = start + Duration::from_millis(n * 20);
            window.note_motion(100);
            let pending = now - Duration::from_millis((n * 20).min(260));
            window.probe_relay(now, now - Duration::from_millis(20), Some(pending));
            window.note_return();
            assert_eq!(window.fanout.pressure(), 0, "frame {n}");
        }
    }

    #[test]
    fn a_valid_return_restarts_the_burst_and_a_new_route_removes_the_penalty() {
        let now = Instant::now();
        let mut w = Window::default();
        w.fanout.configure(8, true);
        for _ in 0..8 {
            for _ in 0..4 {
                w.note_motion(100);
            }
            w.note_return();
            w.probe_relay(now + Duration::from_secs(3), now, None);
            assert_eq!(w.fanout.pressure(), 0);
        }
        w.probe_relay(now + Duration::from_secs(4), now, Some(now));
        assert_eq!(w.fanout.floor(0), Duration::from_millis(650));
        w.fanout.configure(1, false);
        assert_eq!(w.fanout.floor(3), Duration::ZERO);
        assert_eq!(w.fanout.pressure(), 0);
    }
}
