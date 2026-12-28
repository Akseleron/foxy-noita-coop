//! A previously fast QUIC path can become a slow link in one frame. The
//! last RTT and congestion window stay optimistic until a new ACK arrives.
//! Use transport counters from the actual hop, including QUIC ACK traffic.
//! Never assume that a silent Lua player or a distant relay is offline.
use super::{DirectPath, Duration, OmniPeerId, Session, Window};
use std::time::Instant;

const SAMPLE: Duration = Duration::from_millis(40);
const MAX_POLL_GAP: Duration = Duration::from_millis(120);

#[derive(Clone, Copy)]
struct Mark {
    time: Instant,
    sent: u64,
    packets: u64,
    heard: u64,
}

impl Mark {
    fn new(time: Instant, path: DirectPath) -> Self {
        Self {
            time,
            sent: path.sent_bytes,
            packets: path.sent_packets,
            heard: path.received_bytes,
        }
    }
}

#[derive(Default)]
pub(super) struct Observation {
    start: Option<Mark>,
    previous: Option<Mark>,
}

impl Observation {
    fn pressure(&mut self, now: Instant, path: DirectPath) -> bool {
        let point = Mark::new(now, path);
        let last = self.previous.replace(point);
        let start = *self.start.get_or_insert(point);
        if path.rtt >= Duration::from_millis(160)
            || last.is_none_or(|p| {
                now < p.time
                    || now.duration_since(p.time) > MAX_POLL_GAP
                    || p.heard != point.heard
                    || p.sent > point.sent
                    || p.packets > point.packets
            })
        {
            self.start = Some(point);
            return false;
        }
        let wait = (path.rtt * 2 + SAMPLE).max(MAX_POLL_GAP);
        let age = now.saturating_duration_since(start.time);
        // Ignore an idle source, a single large datagram and slow trickles.
        // Renew the measurement rather than reuse a stale burst indefinitely.
        if point.sent == start.sent || age >= wait * 2 {
            self.start = Some(point);
        }
        age >= wait && point.sent - start.sent >= 1024 && point.packets - start.packets >= 4
    }
}

impl Window {
    fn probe(&mut self, now: Instant, path: Option<DirectPath>) -> bool {
        match path {
            Some(path) if self.normal.is_some() => self.observation.pressure(now, path),
            _ => {
                self.observation = Observation::default();
                false
            }
        }
    }
}

impl Session {
    pub(in crate::net) fn probe_direct(
        &mut self,
        now: Instant,
        sample: impl Fn(OmniPeerId) -> Option<DirectPath>,
    ) {
        if self.next_direct_probe.is_some_and(|due| now < due) {
            return;
        }
        self.next_direct_probe = Some(now + SAMPLE);
        if self.is_host {
            for (&raw, stream) in &mut self.peers {
                let path = (stream.ready && !stream.suspended)
                    .then(|| sample(OmniPeerId(raw)))
                    .flatten();
                if stream.window.probe(now, path) {
                    stream.window.slow(now);
                }
            }
        } else if let Some(host) = self.peers.get_mut(&self.host.0) {
            let path = (host.ready && !host.suspended)
                .then(|| sample(self.host))
                .flatten();
            if host.window.probe(now, path) {
                // All of this client's destinations share a single uplink.
                for stream in self.peers.values_mut() {
                    if stream.ready && !stream.suspended {
                        stream.window.slow(now);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(n: u64) -> DirectPath {
        DirectPath {
            rtt: Duration::from_millis(5),
            window_bytes: 560_000,
            sent_packets: 100 + 4 * n,
            sent_bytes: 5_000 + 550 * n,
            received_bytes: 2000,
            lost_packets: 0,
            sent_datagrams: n,
            received_datagrams: 0,
            datagram_space: 2176,
            counters: Default::default(),
        }
    }

    #[test]
    fn fast_path_with_unanswered_burst_slows_before_the_first_new_rtt() {
        let start = Instant::now();
        let mut watch = Observation::default();
        for n in 0..=4 {
            assert_eq!(watch.pressure(start + SAMPLE * n, path(n.into())), n >= 3);
        }
        let mut replied = path(5);
        // Even a small transport ACK counts, no reverse game data needed.
        replied.received_bytes += 25;
        assert!(!watch.pressure(start + SAMPLE * 5, replied));
    }

    #[test]
    fn quiet_slow_replaced_or_regularly_acknowledged_paths_do_not_trigger() {
        let start = Instant::now();
        for case in 0..6 {
            let mut watch = Observation::default();
            for n in 0..50 {
                let mut p = path(n.into());
                match case {
                    0 => p.sent_bytes = 5000,
                    1 => p.rtt = Duration::from_millis(160),
                    2 => p.received_bytes += u64::from(n / 2),
                    3 => p.sent_packets = 100,
                    4 => p.sent_bytes = 5000 + 20 * u64::from(n),
                    _ => p.sent_bytes = path((n % 2).into()).sent_bytes,
                }
                assert!(!watch.pressure(start + SAMPLE * n, p));
            }
        }
        let mut watch = Observation::default();
        assert!(!watch.pressure(start, path(0)));
        assert!(!watch.pressure(start + Duration::from_millis(301), path(50)));
        assert!(!watch.pressure(start + Duration::from_millis(340), path(55)));
        assert!(!watch.pressure(start, path(9)));
    }

    #[test]
    fn missing_measurements_forget_a_previous_burst() {
        let mut w = Window::default();
        let start = Instant::now();
        for n in 0..=5 {
            assert!(!w.probe(start + SAMPLE * n, Some(path(n.into()))));
        }
        w.sample(path(5), 1, false);
        for n in 0..=9 {
            let p = (n % 4 != 2).then(|| path(n.into()));
            assert!(!w.probe(start + SAMPLE * n, p));
        }
        assert_eq!(w.congestion(), 0);
    }
}
