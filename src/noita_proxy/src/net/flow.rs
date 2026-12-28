//! Ordered admission queue. Only state that has never been assigned a sequence can merge.
//! SDK admission is a transport milestone. It does not confirm remote processing.
use super::{decompress_bounded, messages::NetMsg};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};
#[cfg(test)]
use steamworks::SteamError;

pub(super) const SEND_BACKLOG_TIMEOUT: Duration = Duration::from_secs(180);
pub(super) const SEND_BACKLOG_MAX_BYTES: usize = 16 * 1024 * 1024;
const SEND_BACKLOG_MAX_MESSAGES: usize = 32768;
const MERGE_WIRE_LIMIT: usize = 96 * 1024;

pub(super) struct Queued {
    pub data: Vec<u8>,
    pub kind: &'static str,
    pub at: Instant,
}

pub(super) struct SendBacklog {
    pub items: VecDeque<Queued>,
    merged: usize,
    saved: usize,
    pub bytes: usize,
    pub peak_messages: usize,
    pub peak_bytes: usize,
    pub since: Instant,
    last_progress: Instant,
    pub overflowed: bool,
    last_report: Instant,
    #[cfg(test)]
    pub last_error: Option<SteamError>,
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum BacklogState {
    Drained,
    Waiting,
    Stuck,
}

fn replaceable(kind: &str) -> bool {
    matches!(
        kind,
        "terrain_delta" | "entity_checkpoint" | "entity_kinematic" | "map"
    )
}

fn decode(data: &[u8]) -> Option<NetMsg> {
    bitcode::decode(&decompress_bounded(data)?).ok()
}

impl SendBacklog {
    pub(super) fn empty(now: Instant) -> Self {
        Self {
            items: VecDeque::new(),
            merged: 0,
            saved: 0,
            bytes: 0,
            peak_messages: 0,
            peak_bytes: 0,
            since: now,
            last_progress: now,
            overflowed: false,
            last_report: now,
            #[cfg(test)]
            last_error: None,
        }
    }

    #[cfg(test)]
    pub(super) fn new_typed(first: Vec<u8>, kind: &'static str, now: Instant) -> Self {
        let mut queue = Self::empty(now);
        queue.enqueue(first, kind, now);
        queue
    }

    #[cfg(test)]
    pub(super) fn new(first: Vec<u8>, now: Instant) -> Self {
        Self::new_typed(first, "unknown", now)
    }

    #[cfg(test)]
    pub(super) fn push(&mut self, data: Vec<u8>) {
        self.push_typed(data, "unknown")
    }

    #[cfg(test)]
    pub(super) fn push_typed(&mut self, data: Vec<u8>, kind: &'static str) {
        self.enqueue(data, kind, Instant::now());
    }

    pub(super) fn merged_count(&self) -> usize {
        self.merged
    }

    pub(super) fn len(&self) -> usize {
        self.items.len()
    }
    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    // A snapshot represents changes since the oldest constituent, even after composition.
    pub(super) fn oldest_age(&self, now: Instant) -> Duration {
        self.items
            .front()
            .map_or(Duration::ZERO, |q| now.saturating_duration_since(q.at))
    }

    fn merge(&mut self, data: &[u8], kind: &'static str) -> bool {
        if data.len() > MERGE_WIRE_LIMIT || self.items.is_empty() {
            return false;
        }
        let mut pose = kind == "entity_pose";
        if !pose && !replaceable(kind) {
            return false;
        }
        let transform = |k| matches!(k, "entity_pose" | "entity_kinematic");
        let mut hit = None;
        // A checkpoint updates only the proxy's spatial index and saved
        // entity, while a pose only updates the remote game's live body.
        // Look through these independent records, never through an event,
        // upload, owner change, or entity lifetime boundary. A physics pose
        // still cannot move across terrain. Stop at the first matching
        // record even if it is too large or incompatible to compose.
        let mut crossed_terrain = false;
        for (index, item) in self.items.iter().enumerate().rev().take(12) {
            if item.kind == kind || transform(kind) && transform(item.kind) {
                pose |= item.kind == "entity_pose";
                if !pose || !crossed_terrain {
                    hit = Some(index);
                }
                break;
            }
            if !replaceable(item.kind)
                && !(kind == "entity_checkpoint" && item.kind == "entity_pose")
            {
                break;
            }
            crossed_terrain |= matches!(item.kind, "map" | "terrain_delta");
        }
        let Some(index) = hit else {
            return false;
        };
        let old = &self.items[index];
        if old.data.len() > MERGE_WIRE_LIMIT {
            return false;
        }
        let Some(composed) = decode(&old.data)
            .zip(decode(data))
            .and_then(|(a, b)| a.coalesce_with(b))
        else {
            return false;
        };
        let merged = lz4_flex::compress_prepend_size(&bitcode::encode(&composed));
        let before = old.data.len() + data.len();
        let size = self.bytes - old.data.len() + merged.len();
        if merged.len() > MERGE_WIRE_LIMIT || merged.len() > before || size > SEND_BACKLOG_MAX_BYTES
        {
            return false;
        }
        self.merged += 1;
        self.saved += before - merged.len();
        self.bytes = size;
        self.peak_bytes = self.peak_bytes.max(size);
        // Keep the entry in its original slot. Only independent snapshot domains can be crossed.
        self.items[index].data = merged;
        if pose {
            self.items[index].kind = "entity_pose";
        }
        true
    }

    pub(super) fn enqueue(&mut self, data: Vec<u8>, kind: &'static str, now: Instant) -> bool {
        if self.overflowed {
            return false;
        }
        if self.merge(&data, kind) {
            return true;
        }
        if self.len() >= SEND_BACKLOG_MAX_MESSAGES
            || data.len() > SEND_BACKLOG_MAX_BYTES.saturating_sub(self.bytes)
        {
            self.overflowed = true;
            return false;
        }
        if self.is_empty() {
            self.since = now;
            self.last_progress = now;
        }
        self.bytes += data.len();
        self.items.push_back(Queued {
            data,
            kind,
            at: now,
        });
        self.peak_messages = self.peak_messages.max(self.len());
        self.peak_bytes = self.peak_bytes.max(self.bytes);
        true
    }

    pub(super) fn pop(&mut self, now: Instant) -> Option<Queued> {
        let item = self.items.pop_front()?;
        self.bytes -= item.data.len();
        self.last_progress = now;
        Some(item)
    }

    #[cfg(test)]
    pub(super) fn drain(
        &mut self,
        now: Instant,
        mut send: impl FnMut(&[u8]) -> Result<(), SteamError>,
    ) -> BacklogState {
        if self.overflowed {
            return BacklogState::Stuck;
        }
        while let Some(item) = self.items.front() {
            if let Err(e) = send(&item.data) {
                self.last_error = Some(e);
                break;
            }
            self.pop(now);
        }
        // Never expel a peer just because the queue hasn't been *empty* recently.
        // The size cap remains absolute, even if a single packet keeps making progress.
        if self.is_empty() {
            BacklogState::Drained
        } else if now.saturating_duration_since(self.last_progress) >= SEND_BACKLOG_TIMEOUT {
            BacklogState::Stuck
        } else {
            BacklogState::Waiting
        }
    }

    #[cfg(test)]
    pub(super) fn discard_ended_run(&mut self, now: Instant) -> usize {
        let before = self.len();
        self.items
            .retain(|p| !decode(&p.data).is_some_and(|msg| msg.is_run_payload()));
        self.bytes = self.items.iter().map(|p| p.data.len()).sum();
        self.since = self.items.front().map_or(now, |q| q.at);
        if self.items.is_empty() {
            self.last_progress = now;
        }
        self.last_report = now;
        self.peak_messages = self.len();
        self.peak_bytes = self.bytes;
        before - self.len()
    }

    pub(super) fn traffic_report(&self) -> String {
        let mut kinds = HashMap::<_, (usize, usize)>::new();
        for p in &self.items {
            let item = kinds.entry(p.kind).or_default();
            item.0 += 1;
            item.1 += p.data.len();
        }
        let mut kinds = kinds.into_iter().collect::<Vec<_>>();
        kinds.sort_unstable_by_key(|(_, (_, bytes))| std::cmp::Reverse(*bytes));
        let top = kinds
            .into_iter()
            .take(6)
            .map(|(k, (n, b))| format!("{k}={n}/{b}B"))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "merged {} packets, saved {} bytes, queued {top}",
            self.merged, self.saved
        )
    }
    pub(super) fn report_due(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.last_report) < Duration::from_secs(5) {
            return false;
        }
        self.last_report = now;
        true
    }
}

/// Local scheduling information only. A long-lived item may have
/// advanced a fragment moments ago. Only continuous refusal of the next
/// admission qualifies for the short-tail rule.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Admission {
    pub age: Duration,
    pub blocked: Duration,
}

/// Prevent a busy stream of best-effort packets from permanently keeping
/// the SDK queue above empty. A complete blackout cannot earn this credit.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Contention {
    #[default]
    Idle,
    Refused,
    Overtaken {
        first: Instant,
        last: Instant,
    },
}

impl Contention {
    pub(super) fn wait(&self, now: Instant, age: Duration) -> Admission {
        let blocked = match *self {
            Self::Overtaken { first, last }
                if now.saturating_duration_since(last) < Duration::from_secs(1) =>
            {
                now.saturating_duration_since(first)
            }
            _ => Duration::ZERO,
        };
        Admission { age, blocked }
    }

    pub(super) fn note(&mut self, now: Instant, ordered: bool, accepted: bool) {
        if ordered {
            if accepted {
                *self = Self::Idle;
            } else if *self == Self::Idle {
                *self = Self::Refused;
            }
        } else if accepted && *self != Self::Idle {
            let first = match *self {
                Self::Overtaken { first, last }
                    if now.saturating_duration_since(last) < Duration::from_secs(1) =>
                {
                    first
                }
                _ => now,
            };
            *self = Self::Overtaken { first, last: now };
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct SendBudget {
    remaining: usize,
    single: usize,
}

impl SendBudget {
    #[cfg(test)]
    pub(super) fn new(rate: i32, pending: i32) -> Self {
        Self::measured(rate, pending, 100, Admission::default())
    }
    pub(super) fn sdk(
        rate: i32,
        reliable: i32,
        best_effort: i32,
        ping_ms: i32,
        mut wait: Admission,
    ) -> Self {
        // An unavailable counter must neither subtract known bytes nor
        // make an unknown queue qualify as a short known tail.
        if reliable < 0 || best_effort < 0 {
            wait.blocked = Duration::ZERO;
        }
        let pending = reliable.max(0).saturating_add(best_effort.max(0));
        Self::measured(rate, pending, ping_ms, wait)
    }

    pub(super) fn measured(rate: i32, pending: i32, ping_ms: i32, wait: Admission) -> Self {
        // Keep headroom outside the opaque SDK. A congested link should be managed
        // in our compactable queue while a fast link still has room for a useful burst.
        let horizon = if wait.age >= Duration::from_secs(2) {
            100
        } else {
            (100 + ping_ms.clamp(0, 200)) as usize
        };
        let limit = (rate.max(0) as usize)
            .saturating_mul(horizon)
            .saturating_div(1000)
            .clamp(if rate > 0 { 256 } else { 4096 }, 48 * 1024);
        // An urgent input stream can keep a small tail in the SDK forever.
        // After 1 s of best-effort overtakes let one record join at most 200 ms
        // (and at most 1 KiB) of queued bytes. Success resets this permission.
        let tail = rate > 0
            && (0..=(rate / 5).min(1024)).contains(&pending)
            && wait.blocked.min(wait.age) >= Duration::from_secs(1);
        let pending = pending.max(0) as usize;
        let single = if pending == 0 {
            usize::MAX
        } else if tail {
            // A replay can predate the narrow path. Its sequence still
            // refers to the original, indivisible range of bytes.
            super::protocol::FRAGMENT + super::protocol::HEADER + 8
        } else {
            0
        };
        Self {
            remaining: limit.saturating_sub(pending),
            single,
        }
    }
    pub(super) fn can_send(&self, len: usize) -> bool {
        len <= self.single.max(self.remaining)
    }
    #[cfg(test)]
    pub(super) fn consume(&mut self, len: usize) {
        self.remaining = self.remaining.saturating_sub(len);
        self.single = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_steam_counter_neither_erases_a_known_queue_nor_allows_an_overtake() {
        let wait = Admission {
            age: Duration::from_secs(8),
            blocked: Duration::from_secs(2),
        };
        for (reliable, live) in [(-1, 1), (12, -1), (i32::MIN, 400), (i32::MAX, 10)] {
            assert!(!SendBudget::sdk(4000, reliable, live, 200, wait).can_send(770));
        }
        assert!(SendBudget::sdk(4000, 0, 1, 200, wait).can_send(770));
        assert!(SendBudget::sdk(4000, -1, 1, 200, wait).can_send(300));
    }

    #[test]
    fn silence_and_isolated_acks_cannot_accrue_steam_admission_credit() {
        let mut clock = Contention::default();
        let start = Instant::now();
        let age = Duration::from_secs(120);
        clock.note(start, true, false);
        clock.note(start, false, true);
        clock.note(start + Duration::from_millis(100), false, true);
        let back = start + age;
        clock.note(back, true, false);
        assert!(clock.wait(back, age).blocked.is_zero());
        for tick in 0..4 {
            let now = back + Duration::from_secs(tick);
            clock.note(now, false, true);
            assert!(clock.wait(now, age).blocked.is_zero());
        }
        let busy = back + Duration::from_secs(5);
        for tick in 0..5 {
            let now = busy + Duration::from_millis(tick * 400);
            clock.note(now, true, false);
            clock.note(now, false, true);
        }
        let end = busy + Duration::from_millis(1600);
        assert_eq!(clock.wait(end, age).blocked, Duration::from_millis(1600));
        clock.note(end, true, true);
        assert!(clock.wait(end, age).blocked.is_zero());
    }

    #[test]
    fn short_steam_tail_cannot_hold_an_old_action_forever_or_admit_a_second_burst() {
        let due = Duration::from_secs(1);
        let early = due - Duration::from_millis(1);
        let oldest = Duration::from_secs(8);
        let max_frame = super::super::protocol::FRAGMENT + super::super::protocol::HEADER + 8;
        let budget = |rate, pending, age, blocked| {
            SendBudget::measured(rate, pending, 500, Admission { age, blocked })
        };
        assert!(!budget(571, 114, oldest, early).can_send(546));
        assert!(!budget(571, 114, early, oldest).can_send(546));
        assert!(!budget(571, 115, oldest, due).can_send(546));
        assert!(!budget(0, 1, oldest, due).can_send(max_frame));
        assert!(!budget(100_000, 1025, oldest, due).can_send(max_frame));
        assert!(budget(100_000, 1024, oldest, due).can_send(max_frame));
        let mut b = budget(571, 114, oldest, due);
        assert!(b.can_send(max_frame));
        assert!(!b.can_send(max_frame + 1));
        b.consume(546);
        assert!(!b.can_send(1));
    }

    #[allow(dead_code)]
    mod original {
        use super::*;
        include!("../../../../tests/queue_v417.rs.inc");

        pub(super) fn first_false_disconnect(start: Instant) -> Option<u64> {
            let mut queue = SendBacklog::new(vec![0], start);
            for tick in 1..=1200 {
                queue.push(vec![1]);
                let mut sent = false;
                let state = queue.drain(start + Duration::from_secs(tick), |_| {
                    if std::mem::replace(&mut sent, true) {
                        Err(SteamError::LimitExceeded)
                    } else {
                        Ok(())
                    }
                });
                assert_eq!(queue.messages.len(), 1);
                if matches!(state, BacklogState::Stuck) {
                    return Some(tick);
                }
            }
            None
        }
    }

    #[test]
    fn slow_nonempty_stream_outlives_the_old_hard_deadline() {
        let start = Instant::now();
        assert_eq!(original::first_false_disconnect(start), Some(600));
        let mut queue = SendBacklog::new(vec![0], start);
        for tick in 1..=1200 {
            let now = start + Duration::from_secs(tick);
            assert!(queue.enqueue(vec![1], "event", now));
            let mut sent = false;
            assert_eq!(
                queue.drain(now, |_| {
                    if std::mem::replace(&mut sent, true) {
                        Err(SteamError::LimitExceeded)
                    } else {
                        Ok(())
                    }
                }),
                BacklogState::Waiting
            );
            assert_eq!(queue.len(), 1);
            assert_eq!(queue.oldest_age(now), Duration::ZERO);
        }
        assert_eq!(
            queue.drain(start + Duration::from_secs(1201), |_| Ok(())),
            BacklogState::Drained
        );
        assert_eq!(queue.peak_bytes, 2);
    }

    #[test]
    fn no_progress_and_short_outage_are_different() {
        let start = Instant::now();
        let mut queue = SendBacklog::new(vec![1], start);
        assert_eq!(
            queue.drain(start + Duration::from_secs(120), |_| Err(
                SteamError::NoConnection
            )),
            BacklogState::Waiting
        );
        assert_eq!(
            queue.drain(start + Duration::from_secs(121), |_| Ok(())),
            BacklogState::Drained
        );
        queue.enqueue(vec![2], "event", start + Duration::from_secs(200));
        assert_eq!(
            queue.drain(start + Duration::from_secs(380), |_| Err(
                SteamError::NoConnection
            )),
            BacklogState::Stuck
        );
        assert_eq!(queue.bytes, 1);
    }
}
