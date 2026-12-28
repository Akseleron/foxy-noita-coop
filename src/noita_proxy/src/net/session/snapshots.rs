//! Only absolute Lua snapshots and typed position hints qualify. Never
//! merge opaque RPCs. Keep the first repeat for loss, then bound identical
//! refreshes independently for each destination and topic. No extra decode,
//! digest, history on the wire, or change to the reliable queue.
use super::{Duration, Instant};
use crate::net::messages::RealtimeClass;

const HINTS: usize = 3;
const TOPICS: usize = RealtimeClass::SNAPSHOTS.len() + HINTS;
const MAX_SAMPLE: usize = 256;

struct Sample {
    bytes: Box<[u8]>,
    admitted: Instant,
    repeated: bool,
}

#[derive(Default)]
pub(super) struct History(Option<Box<[Option<Sample>; TOPICS]>>);

pub(super) enum Admission {
    Ordinary,
    Remember(usize),
    SuppressRepeat,
}

fn slot(kind: &str) -> Option<usize> {
    if !kind.starts_with("snapshot_") {
        return match kind {
            "coordinates" => Some(TOPICS - HINTS),
            "camera" => Some(TOPICS - HINTS + 1),
            "interest" => Some(TOPICS - HINTS + 2),
            _ => None,
        };
    }
    RealtimeClass::SNAPSHOTS
        .iter()
        .position(|&(_, name)| name == kind)
}

impl History {
    pub(super) fn forget(&mut self, kind: &str) {
        if let Some(history) = &mut self.0
            && let Some(i) = slot(kind)
        {
            history[i] = None;
        }
    }

    pub(super) fn classify(
        &mut self,
        kind: &str,
        data: &[u8],
        refresh: Option<Duration>,
        now: Instant,
    ) -> Admission {
        let Some(delay) = refresh else {
            // A healthy interval or a smaller room may have sent a change.
            self.0 = None;
            return Admission::Ordinary;
        };
        let Some(i) = slot(kind) else {
            return Admission::Ordinary;
        };
        if data.len() > MAX_SAMPLE {
            self.forget(kind);
            return Admission::Ordinary;
        }
        if let Some(sent) = self.0.as_ref().and_then(|history| history[i].as_ref())
            && sent.repeated
            && now.saturating_duration_since(sent.admitted) < delay
            && sent.bytes.as_ref() == data
        {
            return Admission::SuppressRepeat;
        }
        Admission::Remember(i)
    }

    pub(super) fn sent(&mut self, index: usize, data: &[u8], now: Instant) {
        let slots = self.0.get_or_insert_with(Default::default);
        let sample = &mut slots[index];
        if let Some(existing) = sample
            && existing.bytes.as_ref() == data
        {
            existing.repeated = true;
            existing.admitted = now;
            return;
        }
        *sample = Some(Sample {
            bytes: data.into(),
            admitted: now,
            repeated: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::Admission::*;
    use super::*;

    #[test]
    fn each_absolute_topic_has_an_independent_slot_across_the_first_slow_tick() {
        let start = Instant::now();
        let healthy = Some(Duration::ZERO);
        let delayed = Some(Duration::from_millis(1350));
        let mut history = History::default();
        let mut topics = RealtimeClass::SNAPSHOTS
            .iter()
            .map(|t| t.1)
            .collect::<Vec<_>>();
        topics.extend(["coordinates", "camera", "interest"]);
        let mut slots = std::collections::BTreeSet::new();
        for &kind in &topics {
            let Remember(index) = history.classify(kind, &[9], healthy, start) else {
                panic!("{kind}");
            };
            assert!(slots.insert(index));
            history.sent(index, &[9], start);
            assert!(matches!(
                history.classify(kind, &[9], delayed, start),
                Remember(_)
            ));
            history.sent(index, &[9], start);
        }
        assert_eq!(slots.len(), TOPICS);
        for &kind in &topics {
            assert!(matches!(
                history.classify(kind, &[9], healthy, start),
                Remember(_)
            ));
            assert!(matches!(
                history.classify(kind, &[9], delayed, start),
                SuppressRepeat
            ));
            assert!(matches!(
                history.classify(kind, &[0], delayed, start),
                Remember(_)
            ));
        }
        for kind in [
            "voice",
            "player_motion",
            "player_change",
            "lua_rpc",
            "entity_event",
        ] {
            assert!(matches!(
                history.classify(kind, &[9], delayed, start),
                Ordinary
            ));
        }
        // Losing the shared route invalidates all slots, even if the
        // intervening packet has no snapshot topic of its own.
        assert!(matches!(
            history.classify("voice", &[9], None, start),
            Ordinary
        ));
        for kind in topics {
            assert!(matches!(
                history.classify(kind, &[9], delayed, start),
                Remember(_)
            ));
        }
    }

    #[test]
    fn exact_bytes_bounded_and_only_successful_admissions_count() {
        let mut h = History::default();
        let kind = RealtimeClass::SNAPSHOTS[0].1;
        let delay = Duration::from_secs(2);
        let now = Instant::now();
        let sample = [7; MAX_SAMPLE];
        assert!(matches!(h.classify(kind, &sample, None, now), Ordinary));
        assert!(matches!(
            h.classify("lua_rpc", &sample, Some(delay), now),
            Ordinary
        ));
        assert!(matches!(
            h.classify("snapshot_unknown", &sample, Some(delay), now),
            Ordinary
        ));
        assert!(h.0.is_none());
        for attempt in 0..3 {
            let Remember(slot) = h.classify(kind, &sample, Some(delay), now) else {
                panic!()
            };
            if attempt != 1 {
                h.sent(slot, &sample, now);
            }
        }
        assert!(matches!(
            h.classify(
                kind,
                &sample,
                Some(delay),
                now + delay - Duration::from_nanos(1)
            ),
            SuppressRepeat
        ));
        assert!(matches!(
            h.classify(kind, &sample, Some(delay), now + delay),
            Remember(_)
        ));
        let mut changed = sample;
        changed[MAX_SAMPLE - 1] += 1;
        assert!(matches!(
            h.classify(kind, &changed, Some(delay), now),
            Remember(_)
        ));
        assert!(matches!(
            h.classify(kind, &[7; MAX_SAMPLE + 1], Some(delay), now),
            Ordinary
        ));
        assert!(matches!(
            h.classify(kind, &sample, Some(delay), now),
            Remember(_)
        ));
        for _ in 0..2 {
            let Remember(slot) = h.classify(kind, &sample, Some(delay), now) else {
                panic!()
            };
            h.sent(slot, &sample, now);
        }
        h.forget(kind);
        assert!(matches!(
            h.classify(kind, &sample, Some(delay), now),
            Remember(_)
        ));
    }
}
