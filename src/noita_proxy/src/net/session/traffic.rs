//! Opt-in lab counters. Count encoded payloads offered to one session and
//! first admissions separately. No message bodies, addresses or player IDs.
use super::{BTreeMap, Duration, Instant};
pub(super) mod order;
pub(super) mod position;
pub(super) mod wait;

#[derive(Debug, Default, PartialEq, Eq)]
struct Bucket {
    count: u64,
    bytes: u64,
}

type Totals = BTreeMap<(&'static str, &'static str), Bucket>;

pub(super) struct Meter {
    start: Instant,
    totals: Totals,
    pub(super) wait: Option<wait::Ledger>,
}

impl Meter {
    pub(super) fn enabled(now: Instant) -> Option<Box<Self>> {
        tracing::enabled!(target: "foxy_traffic", tracing::Level::DEBUG)
            .then(|| Box::new(Self::new(now)))
    }

    fn new(start: Instant) -> Self {
        Self {
            start,
            totals: BTreeMap::new(),
            wait: wait::Ledger::enabled(),
        }
    }

    pub(super) fn add(&mut self, phase: &'static str, kind: &'static str, bytes: usize) {
        let b = self.totals.entry((phase, kind)).or_default();
        b.count += 1;
        b.bytes = b.bytes.saturating_add(bytes as u64);
    }

    /// Only active on a diagnostic run. A mixed packet often contains dozens
    /// of position changes and just one other field. Count the latter without
    /// reporting any values or identifiers.
    pub(super) fn entity_fields(&mut self, encoded: &[u8]) {
        use super::{NetMsg, protocol};
        use shared::{
            RemoteMessage,
            des::{EntityUpdate::*, RemoteDes},
        };
        let Ok(NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(items)))) =
            protocol::decode(encoded)
        else {
            return;
        };
        for item in items {
            let field = match item {
                CurrentEntity(_) | SetPosition(..) | SetRotation(..) | SetVelocity(..)
                | SetAiRotation(..) | SetWandRotation(..) => continue,
                SetFacingDirection(..) => "facing",
                SetAnimations(..) => "animation",
                SetPhysInfo(..) => "physics",
                SetLimbs(..) => "limbs",
                SetHp(..) | SetMaxHp(..) => "health",
                SetStains(..) => "stains",
                SetGameEffects(..) => "effects",
                SetWand(..) => "wand",
                SetAiState(..) => "ai",
                SetLaser(..) => "laser",
                SetSyncedVar(..) => "vars",
                _ => "other",
            };
            self.add("field", field, 0);
        }
    }

    pub(super) fn poll(&mut self, now: Instant) {
        if let Some(wait) = &mut self.wait {
            wait.poll(now);
        }
        let elapsed = now.saturating_duration_since(self.start);
        if elapsed < Duration::from_secs(1) {
            return;
        }
        for (&(phase, kind), usage) in &mut self.totals {
            if usage.count == 0 {
                continue;
            }
            tracing::debug!(target:"foxy_traffic", "period_ms={} phase={} kind={} count={} bytes={}",
                elapsed.as_millis(),phase,kind,usage.count,usage.bytes);
            *usage = Bucket::default();
        }
        self.start = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_only_newly_useful_reordered_snapshots() {
        use super::super::{NetMsg, protocol, realtime::Realtime};
        let mut m = Meter::new(Instant::now());
        let mut rx = Realtime::default();
        for (sequence, topic, accept) in [
            (30, 30, true),  // FPS
            (28, 28, true),  // late health
            (27, 28, false), // obsolete health
            (28, 29, false), // reused sequence
            (29, 29, true),  // late wallet
            (31, 28, true),  // newer health
            (32, 27, true),  // ordinary Lua
        ] {
            let packet = protocol::encode(&NetMsg::ModRaw {
                data: vec![240, 28, topic, 29, 1],
            });
            assert_eq!(
                rx.admit(sequence, &packet, Some(&mut m)).unwrap().is_some(),
                accept
            );
        }
        let count = |phase, kind| m.totals.get(&(phase, kind)).map_or(0, |row| row.count);
        assert_eq!(count("lua_received", "health"), 2);
        for kind in ["health", "wallet"] {
            assert_eq!(count("lua_preserved", kind), 1);
        }
        for kind in ["fps", "other"] {
            assert_eq!(count("lua_received", kind), 1);
            assert_eq!(count("lua_preserved", kind), 0);
        }
    }

    #[test]
    fn separate_source_work_from_accepted_and_retry_bytes() {
        let now = Instant::now();
        let mut m = Meter::new(now);
        m.add("source_live", "camera", 21);
        m.add("source_live", "camera", 21);
        m.add("live", "camera", 74);
        m.poll(now + Duration::from_millis(999));
        assert_eq!(m.totals[&("source_live", "camera")].bytes, 42);
        assert_eq!(m.totals[&("live", "camera")].count, 1);
        m.poll(now + Duration::from_secs(1));
        assert_eq!(m.totals[&("live", "camera")], Bucket::default());
        assert_eq!(m.totals[&("source_live", "camera")], Bucket::default());
        m.add("ordered", "batch", 1904);
        assert_eq!(m.totals[&("ordered", "batch")].bytes, 1904);
    }
}
