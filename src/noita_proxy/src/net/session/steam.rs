//! Use the negotiated Steam socket's own estimate. The SDK already deals
//! with reliable queue admission, retransmission, and bandwidth allocation.
//! Only pace unsent replaceable state and size new reliable fragments.
//! No cross-lane ordering.
use super::{Duration, HEADER, OmniPeerId, Session, protocol::FRAGMENT};

const MOTION_MICROS: u64 = 390_000_000; // 130 bytes * three shares * µs/s

/// Precompute once per SDK report. The regular poll path does not need
/// any SDK calls or divisions to choose its next fragment.
#[derive(Clone, Copy)]
pub(super) struct Bulk {
    pub(super) payload: usize,
    pub(super) spacing: Duration,
}

impl Default for Bulk {
    fn default() -> Self {
        Self {
            payload: FRAGMENT,
            spacing: Duration::ZERO,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(in crate::net) struct SteamPath {
    pub rate: i32,
    pub pending: i32,
    pub ping: i32,
}

impl SteamPath {
    fn bytes_per_second(self) -> Option<u64> {
        (self.rate > 0 && self.pending >= 0).then_some(self.rate as u64)
    }

    fn bulk(self) -> Bulk {
        let Some(bytes) = self.bytes_per_second() else {
            return Bulk::default();
        };
        // SendBudget admits one oversized record to an empty queue to avoid
        // deadlock. Aim for 200 ms of data including the long FEW5 header
        // and the 8-byte (total, offset) prefix. Retain a payload floor so
        // a very slow socket still makes useful progress per ordered ACK.
        let payload = (bytes as usize / 5)
            .saturating_sub(HEADER + 8)
            .clamp(512, FRAGMENT);
        // A 571 B/s link can fit less than five poses/s before any actions.
        // Leave the SDK tail a chance to empty between large fragments.
        // Only ordinary repeat positions use this floor during a split.
        let spacing = if bytes < 2000 {
            Duration::from_micros((MOTION_MICROS / bytes).min(800_000))
        } else {
            Duration::ZERO
        };
        Bulk { payload, spacing }
    }

    // At most about one third of the measured budget for ordinary 130 B
    // motion samples. Never throttle button/slot edges or ordered events.
    fn pacing(self) -> (Duration, u32, u32) {
        let Some(bytes) = self.bytes_per_second() else {
            return (Duration::ZERO, 0, 0);
        };
        // An ordinary Steam packet can be waiting at the time of this
        // sample even on a healthy path. Only count backlog beyond it.
        let millis = (self.pending as u64).saturating_sub(1200) * 1000 / bytes;
        let pressure = if bytes < 1000 || millis >= 1000 {
            3
        } else if millis >= 500 {
            2
        } else if millis >= 250 {
            1
        } else {
            0
        };
        let rate_hint = match bytes {
            ..=2999 => 3,
            ..=6000 => 2,
            ..=16000 => 1,
            _ => 0,
        };
        let hints = match self.ping {
            850.. => 3,
            500.. => 2,
            300.. => 1,
            _ => 0,
        };
        let micros = MOTION_MICROS / bytes;
        let spacing = if bytes <= 9000 {
            Duration::from_micros(micros.min(190_000))
        } else {
            Duration::ZERO
        };
        (spacing, pressure, rate_hint.max(pressure).max(hints))
    }
}

impl super::Stream {
    fn apply_steam_path(&mut self, measured: Option<SteamPath>) {
        let (spacing, congestion, hints) = measured.map(SteamPath::pacing).unwrap_or_default();
        self.path_interval = spacing;
        self.window.sdk_pressure(
            congestion,
            hints,
            measured.map(SteamPath::bulk).unwrap_or_default(),
        );
    }
}

impl Session {
    pub(in crate::net) fn prime_steam(&mut self, id: OmniPeerId, measured: Option<SteamPath>) {
        if let Some(stream) = self.peers.get_mut(&id.0) {
            stream.apply_steam_path(measured);
        }
    }

    pub(in crate::net) fn pace_steam(&mut self, sample: impl Fn(OmniPeerId) -> Option<SteamPath>) {
        for (&raw, stream) in &mut self.peers {
            stream.apply_steam_path(sample(OmniPeerId(raw)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steam_payload_includes_the_worst_case_header_and_validates_rate_and_queue() {
        for (rate, pending, payload, micros) in [
            (-1, 200, FRAGMENT, 0),
            (0, 0, FRAGMENT, 0),
            (4_000, -1, FRAGMENT, 0),
            (1, 0, 512, 800_000),
            (571, 120, 512, 683_012),
            (1000, 0, 512, 390_000),
            (4000, 100, 736, 0),
            (16_000, 500, 3_136, 0),
            (i32::MAX, 1, FRAGMENT, 0),
        ] {
            let b = SteamPath {
                rate,
                pending,
                ping: 400,
            }
            .bulk();
            assert_eq!(b.payload, payload);
            assert_eq!(b.spacing, Duration::from_micros(micros));
        }
    }

    #[test]
    fn idle_fast_steam_and_unknown_rates_do_not_borrow_direct_limits() {
        for (rate, pending) in [(0, 999), (-1, 200), (10_000, -1), (250_000, 2048)] {
            let path = SteamPath {
                rate,
                pending,
                ping: 64,
            };
            assert_eq!(path.pacing(), (Duration::ZERO, 0, 0));
        }
        let path = SteamPath {
            rate: i32::MAX,
            pending: i32::MAX,
            ping: 951,
        };
        assert_eq!(path.pacing(), (Duration::ZERO, 2, 3));
        let path = SteamPath { pending: 0, ..path };
        assert_eq!(path.pacing(), (Duration::ZERO, 0, 3));
    }

    #[test]
    fn steam_budget_is_in_bytes_and_latency_does_not_impose_congestion_alone() {
        let path = SteamPath {
            rate: 4000,
            pending: 10,
            ping: 500,
        };
        assert_eq!(path.pacing(), (Duration::from_micros(97_500), 0, 2));
        let slow = SteamPath {
            rate: 600,
            pending: 0,
            ..path
        };
        assert_eq!(slow.pacing(), (Duration::from_millis(190), 3, 3));
        let full = SteamPath {
            rate: 100_000,
            pending: 30_000,
            ..path
        };
        assert_eq!(full.pacing(), (Duration::ZERO, 1, 2));
    }
}
