//! Optional private lab trace of position age in both directions. The
//! abbreviated context changes with the run. Never log the body, sender,
//! target, lobby, epoch, or the long-lived identity of a player.
use super::super::{Header, Instant};
use std::time::{SystemTime, UNIX_EPOCH};

pub(in crate::net::session) struct Stamp {
    micros: u128,
    queued: u128,
}

impl Stamp {
    pub(in crate::net::session) fn capture(queued: Option<Instant>) -> Option<Self> {
        if !tracing::enabled!(target: "foxy_position", tracing::Level::DEBUG) {
            return None;
        }
        let micros = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_micros();
        let queued = queued.map_or(0, |t| t.elapsed().as_micros());
        Some(Self { micros, queued })
    }

    pub(in crate::net::session) fn record(self, h: Header, phase: &'static str) {
        tracing::debug!(target:"foxy_position",
            "phase={} stream={:016x} seq={} utc_us={} queue_us={}",
            phase, h.trace_stream(), h.sequence, self.micros, self.queued);
    }
}
