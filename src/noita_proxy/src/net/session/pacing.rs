//! Bound ordinary position traffic before a congested QUIC path starts
//! queuing fresh frames behind old datagrams. The application cannot
//! control the order of reliable streams and DATAGRAM delivery.
use super::{Duration, OmniPeerId, Session};
use tangled::DirectPath;

mod early;
mod fanout;

fn interval(rtt: Duration, window: u64, recipients: usize) -> Duration {
    if rtt < Duration::from_millis(80) || window == 0 {
        return Duration::ZERO;
    }
    // A small motion sample with all outer headers costs about 160 bytes.
    // Aim for one sixth of the current window per RTT. Bound the estimate
    // so even the weakest path gets regular opportunities, and avoid a
    // sub-frame delay on healthy links.
    let micros = rtt.as_micros().saturating_mul(160 * 6 * recipients as u128) / u128::from(window);
    if micros < 16_000 {
        Duration::ZERO
    } else {
        Duration::from_micros(micros.min(190_000) as u64)
    }
}

// Congestion control can keep a large window during sustained packet loss.
// Estimate recent loss on the physical hop, never the end-to-end relay.
// Allow three clean sample periods before releasing the floor.
#[derive(Default)]
pub(super) struct Loss {
    sent: u64,
    lost: u64,
    hold: u8,
}

impl Loss {
    fn sample(&mut self, sent: u64, lost: u64) -> bool {
        if sent < self.sent || lost < self.lost {
            *self = Self::default();
        }
        let count = sent - self.sent;
        let missed = lost - self.lost;
        if count >= 12 || missed >= 2 {
            self.hold = if missed >= 2 && missed.saturating_mul(20) >= count {
                3
            } else {
                self.hold.saturating_sub(1)
            };
            self.sent = sent;
            self.lost = lost;
        }
        self.hold > 0
    }

    fn spacing(&mut self, path: DirectPath, count: usize) -> Duration {
        let normal = interval(path.rtt, path.window_bytes, count);
        if self.sample(path.sent_packets, path.lost_packets)
            && path.rtt >= Duration::from_millis(180)
        {
            normal.max((path.rtt / 3).min(Duration::from_millis(190)))
        } else {
            normal
        }
    }
}

// Track application admission separately from QUIC's internal TX buffer.
// A large unconfirmed suffix can otherwise be copied into every new path
// before we have an ACK from it. Old frames keep their original sequence
// and size. Only a *new* fragment can be shortened.
#[derive(Default)]
pub(super) struct Window {
    observation: early::Observation,
    fanout: fanout::Fanout,
    hint_pressure: u32,
    congestion: u32,
    response_time: Duration,
    delayed_until: Option<super::Instant>,
    normal: Option<usize>,
    pub(super) sdk: super::steam::Bulk,
    recovering_until: Option<super::Instant>,
}

impl Window {
    fn slow(&mut self, now: super::Instant) {
        self.delayed_until = Some(now + Duration::from_millis(1350));
    }

    fn sample(&mut self, path: DirectPath, recipients: usize, loss: bool) {
        let remote = path.rtt >= Duration::from_millis(180);
        self.response_time = path
            .rtt
            .saturating_mul(2)
            .clamp(Duration::from_millis(120), Duration::from_millis(850));
        // RTT is a smoothed transport reading. Don't wait for a backlog
        // of reliable events before pacing the independent DATAGRAM hints.
        self.hint_pressure = match path.rtt.as_millis() {
            850.. => 3,
            500.. => 2,
            300.. => 1,
            180.. if loss => 1,
            _ => 0,
        };
        // The QUIC window may still reflect the former fast path when a
        // mobile link degrades. A deep RTT alone should not rate-limit a
        // healthy long-distance path. Require loss or an extreme delay.
        self.congestion = if loss || path.rtt >= Duration::from_millis(850) {
            self.hint_pressure
        } else {
            0
        };
        let budget = if self.congestion >= 3 {
            2048
        } else if self.congestion == 2 {
            3072
        } else if self.congestion == 1 {
            4096
        } else if remote && path.window_bytes > 0 {
            path.window_bytes.min(super::MAX_FLIGHT_BYTES as u64) as usize
        } else {
            super::MAX_FLIGHT_BYTES
        };
        self.normal = Some(if remote {
            (budget / recipients.max(1)).max(2048)
        } else {
            budget
        });
    }

    // Steam uses the SDK queue bound, without the Direct flight window
    // or silent-path replacement mechanism.
    pub(super) fn sdk_pressure(&mut self, congestion: u32, hints: u32, bulk: super::steam::Bulk) {
        debug_assert!(self.normal.is_none());
        self.sdk = bulk;
        self.congestion = congestion;
        self.hint_pressure = hints;
    }

    /// Only consulted when assigning a new sequence. Outstanding records
    /// retain their boundaries even if the rate changes during a replay.
    pub(super) fn fragment(&self, limit: usize) -> usize {
        use super::{MAX_FLIGHT_BYTES, protocol::FRAGMENT};
        if limit < MAX_FLIGHT_BYTES {
            (limit / 2).clamp(1024, FRAGMENT)
        } else {
            self.sdk.payload
        }
    }

    pub(super) fn hint_pressure(&self) -> u32 {
        self.hint_pressure.max(self.fanout.pressure())
    }

    /// Detect a sudden slowdown before the first delayed ACK can raise
    /// the smoothed RTT. Only account for already admitted records. An
    /// idle peer or an old unsent snapshot must not trigger the brake.
    pub(super) fn feedback(
        &mut self,
        now: super::Instant,
        last_progress: super::Instant,
        in_flight: usize,
    ) {
        if self.normal.is_none() {
            return;
        }
        if in_flight >= 1024 && now.saturating_duration_since(last_progress) >= self.response_time {
            self.slow(now);
        } else if self.delayed_until.is_some_and(|until| now >= until) {
            self.delayed_until = None;
        }
    }

    /// Release temporary backoff immediately after a genuine short round
    /// trip. A retransmitted old frame, stale ACK or unverified packet does
    /// not count. The transport's own loss response still applies.
    pub(super) fn acknowledged(&mut self, now: super::Instant, first_sent: super::Instant) {
        self.fanout
            .confirmed(now.saturating_duration_since(first_sent));
        if self.delayed_until.is_some()
            && now.saturating_duration_since(first_sent) < Duration::from_millis(80)
        {
            self.delayed_until = None;
        }
    }

    pub(super) fn congestion(&self) -> u32 {
        if self.delayed_until.is_some() {
            3
        } else {
            self.congestion
        }
    }

    /// Only Direct estimates control the shared Lua producer. One Steam
    /// peer with a tiny rate should not indefinitely disable terrain checks
    /// and skin refresh for an otherwise healthy room. Real queue pressure
    /// and stalled acknowledgements still apply on both transports.
    pub(super) fn producer_pressure(&self) -> u32 {
        if self.normal.is_some() {
            self.congestion()
        } else {
            0
        }
    }

    pub(super) fn motion_floor(&self) -> Duration {
        let ordinary = if self.congestion() == 3 {
            Duration::from_millis(210)
        } else {
            Duration::ZERO
        };
        ordinary.max(self.fanout.floor(self.congestion()))
    }

    /// The deadline belongs to the oldest constituent, never to the newest
    /// overwrite. Event and ownership records bypass this wait immediately.
    pub(super) fn coalescing_time(&self) -> Duration {
        Duration::from_millis(match self.congestion() {
            0 => 0,
            1 => 42,
            2 => 105,
            _ => 225,
        })
    }

    pub(super) fn replaced(&mut self, now: super::Instant) {
        self.recovering_until = Some(now + Duration::from_secs(5));
    }

    pub(super) fn limit(&mut self, now: super::Instant, heard: super::Instant) -> usize {
        let Some(normal) = self.normal else {
            return super::MAX_FLIGHT_BYTES;
        };
        if now.saturating_duration_since(heard) >= Duration::from_secs(3) {
            self.replaced(now);
            return 0;
        }
        if self.delayed_until.is_some() {
            return normal.min(2048);
        }
        if self.recovering_until.is_some_and(|until| now < until) {
            return normal.min(4096);
        }
        normal
    }
}

impl Session {
    pub(in crate::net) fn pace_direct(
        &mut self,
        sample: impl Fn(OmniPeerId) -> Option<DirectPath>,
    ) {
        // The last hop to a guest also carries copies from the other
        // guests. Count only live paths, never empty seats or spectators
        // disconnected during a grace period.
        let count = self
            .peers
            .values()
            .filter(|s| s.ready && !s.suspended)
            .count();
        if self.is_host {
            for (&raw, stream) in &mut self.peers {
                if let Some(path) = sample(OmniPeerId(raw)) {
                    stream.window.fanout.configure(count, false);
                    stream.path_interval = stream.path_loss.spacing(path, 1);
                    stream.window.sample(path, 1, stream.path_loss.hold > 0);
                }
            }
        } else if let Some(path) = sample(self.host) {
            // Every destination on a guest shares the one hop to the host.
            let Some(host) = self.peers.get_mut(&self.host.0) else {
                return;
            };
            let spacing = host.path_loss.spacing(path, count);
            let loss = host.path_loss.hold > 0;
            for (&raw, stream) in &mut self.peers {
                stream.window.fanout.configure(count, raw != self.host.0);
                stream.path_interval = spacing;
                stream.window.sample(path, count, loss);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_loss_survives_short_empty_periods_and_resets_on_replacement() {
        let mut path = Loss::default();
        assert!(!path.sample(15, 0));
        assert!(path.sample(47, 2));
        assert!(path.sample(49, 2));
        assert!(path.sample(65, 2));
        assert!(path.sample(90, 3));
        assert!(!path.sample(108, 3));
        assert!(path.sample(120, 7));
        assert!(!path.sample(10, 0));
        assert!(!path.sample(150, 2));
    }

    #[test]
    fn spacing_ignores_fast_and_unmeasured_links_and_bounds_both_extremes() {
        let ms = Duration::from_millis;
        assert_eq!(interval(ms(8), 2400, 7), ms(0));
        assert_eq!(interval(ms(500), 0, 1), ms(0));
        assert_eq!(interval(ms(200), 30_000, 1), ms(0));
        assert_eq!(interval(ms(200), 4800, 1), ms(40));
        assert_eq!(interval(ms(200), 4800, 3), ms(120));
        assert_eq!(interval(ms(500), 2400, 1), ms(190));
        assert_eq!(interval(Duration::MAX, 1, 250), ms(190));
    }
}
