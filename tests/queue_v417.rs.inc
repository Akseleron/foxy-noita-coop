// Test-only snapshot from 64f5d65, steam_networking.rs. MIT OR Apache-2.0.
/// Grace period without any accepted reliable message, not total queue age.
const SEND_BACKLOG_TIMEOUT: Duration = Duration::from_secs(180);
const SEND_BACKLOG_HARD_TIMEOUT: Duration = Duration::from_secs(600);
const SEND_BACKLOG_MAX_BYTES: usize = 16 * 1024 * 1024;
const SEND_BACKLOG_MAX_MESSAGES: usize = 32768;

const SEND_BACKLOG_REPORT_INTERVAL: Duration = Duration::from_secs(5);

/// Reliable messages Steam refused with `LimitExceeded`, held in order until it has room.
struct SendBacklog {
    messages: VecDeque<Vec<u8>>,
    kinds: VecDeque<&'static str>,
    merged_messages: usize,
    saved_bytes: usize,
    bytes: usize,
    peak_messages: usize,
    peak_bytes: usize,
    /// Time of the first refusal.
    since: Instant,
    last_progress: Instant,
    overflowed: bool,
    last_report: Instant,
    last_error: Option<SteamError>,
}

enum BacklogState {
    Drained,
    Waiting,
    Stuck,
}

impl SendBacklog {
    #[cfg(test)]
    fn new(first: Vec<u8>, now: Instant) -> Self {
        Self::new_typed(first, "unknown", now)
    }

    fn new_typed(first: Vec<u8>, kind: &'static str, now: Instant) -> Self {
        let mut backlog = Self {
            messages: VecDeque::new(),
            kinds: VecDeque::new(),
            merged_messages: 0,
            saved_bytes: 0,
            bytes: 0,
            peak_messages: 0,
            peak_bytes: 0,
            since: now,
            last_progress: now,
            overflowed: false,
            last_report: now,
            last_error: Some(SteamError::LimitExceeded),
        };
        backlog.push_typed(first, kind);
        backlog
    }

    #[cfg(test)]
    fn push(&mut self, msg: Vec<u8>) {
        self.push_typed(msg, "unknown")
    }

    fn push_typed(&mut self, msg: Vec<u8>, kind: &'static str) {
        const MERGE_WIRE_LIMIT: usize = 96 * 1024;
        fn replaceable(kind: &str) -> bool {
            matches!(kind, "terrain_delta" | "entity_checkpoint" | "entity_kinematic")
        }
        if !self.overflowed && replaceable(kind) && msg.len() <= MERGE_WIRE_LIMIT {
            // Different state domains can be interleaved at frame boundaries.
            // Look back a bounded distance across *only* known state snapshots.
            // A firing, HP, authority, join, flag or other event is a barrier.
            let index = self.kinds.iter().enumerate().rev().take(12)
                .take_while(|(_,k)| replaceable(**k))
                .find_map(|(i,k)| (*k==kind).then_some(i));
            if let Some(i)=index {
                if let Some(previous)=self.messages.get(i).filter(|p|p.len()<=MERGE_WIRE_LIMIT) {
                    let before=previous.len()+msg.len();
                    let previous_len=previous.len();
                    let merged=decompress_bounded(previous)
                        .and_then(|d|bitcode::decode::<NetMsg>(&d).ok())
                        .zip(decompress_bounded(&msg).and_then(|d|bitcode::decode::<NetMsg>(&d).ok()))
                        .and_then(|(previous,next)|previous.coalesce_with(next))
                        .map(|m|lz4_flex::compress_prepend_size(&bitcode::encode(&m)));
                    if let Some(merged)=merged.filter(|m|m.len()<=MERGE_WIRE_LIMIT && m.len()<=before &&
                        self.bytes-previous_len+m.len()<=SEND_BACKLOG_MAX_BYTES) {
                        self.messages.remove(i);
                        self.kinds.remove(i);
                        self.bytes=self.bytes-previous_len+merged.len();
                        self.merged_messages+=1;
                        self.saved_bytes+=before-merged.len();
                        self.messages.push_back(merged);
                        self.kinds.push_back(kind);
                        self.peak_bytes=self.peak_bytes.max(self.bytes);
                        return;
                    }
                }
            }
        }
        if self.overflowed || self.messages.len() >= SEND_BACKLOG_MAX_MESSAGES ||
            msg.len() > SEND_BACKLOG_MAX_BYTES.saturating_sub(self.bytes) {
            // Ordered game state cannot be recovered safely after discarding a reliable packet.
            self.overflowed = true;
            return;
        }
        self.bytes += msg.len();
        self.messages.push_back(msg);
        self.kinds.push_back(kind);
        self.peak_messages = self.peak_messages.max(self.messages.len());
        self.peak_bytes = self.peak_bytes.max(self.bytes);
    }

    /// Sends oldest first. Progress extends the grace window, while a hard
    /// time/size cap prevents an indefinitely stale and unbounded backlog.
    fn drain(
        &mut self,
        now: Instant,
        mut send: impl FnMut(&[u8]) -> Result<(), SteamError>,
    ) -> BacklogState {
        if self.overflowed {
            return BacklogState::Stuck;
        }
        while let Some(msg) = self.messages.front() {
            let len = msg.len();
            if let Err(err) = send(msg) {
                self.last_error = Some(err);
                break;
            }
            self.messages.pop_front();
            self.kinds.pop_front();
            self.bytes -= len;
            self.last_progress = now;
        }
        if self.messages.is_empty() {
            BacklogState::Drained
        } else if now.duration_since(self.last_progress) >= SEND_BACKLOG_TIMEOUT ||
            now.duration_since(self.since) >= SEND_BACKLOG_HARD_TIMEOUT {
            BacklogState::Stuck
        } else {
            BacklogState::Waiting
        }
    }

    fn discard_ended_run(&mut self, now: Instant) -> usize {
        let before = self.messages.len();
        let mut kept = VecDeque::new();
        let mut kept_kinds = VecDeque::new();
        while let (Some(packet), Some(kind)) = (self.messages.pop_front(), self.kinds.pop_front()) {
            // An unrecognized message is retained rather than dropped.
            if !decompress_bounded(&packet).and_then(|d| bitcode::decode::<NetMsg>(&d).ok())
                .is_some_and(|m| m.is_run_payload()) {
                kept.push_back(packet);
                kept_kinds.push_back(kind);
            }
        }
        self.messages=kept;
        self.kinds=kept_kinds;
        self.bytes = self.messages.iter().map(Vec::len).sum();
        self.since = now;
        self.last_progress = now;
        self.last_report = now;
        self.peak_messages = self.messages.len();
        self.peak_bytes = self.bytes;
        before - self.messages.len()
    }

    fn traffic_report(&self) -> String {
        let mut by_kind: HashMap<&str,(usize,usize)>=HashMap::new();
        for (msg,kind) in self.messages.iter().zip(&self.kinds) {
            let item=by_kind.entry(kind).or_default();
            item.0+=1; item.1+=msg.len();
        }
        let mut by_kind=by_kind.into_iter().collect::<Vec<_>>();
        by_kind.sort_unstable_by_key(|(_,(_,bytes))| std::cmp::Reverse(*bytes));
        let top=by_kind.into_iter().take(6).map(|(k,(n,b))| format!("{k}={n}/{b}B")).collect::<Vec<_>>().join(", ");
        format!("merged {} packets, saved {} bytes; queued: {top}",self.merged_messages,self.saved_bytes)
    }

    fn report_due(&mut self, now: Instant) -> bool {
        if now.duration_since(self.last_report) >= SEND_BACKLOG_REPORT_INTERVAL {
            self.last_report = now;
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SendBudget {
    remaining: usize,
    empty: bool,
}
impl SendBudget {
    fn new(rate: i32, pending: i32) -> Self {
        // Up to 200ms estimated transmission work, bounded even on fast links.
        // Leave the bulk of Steam's 512KiB buffer unused, allowing recovery
        // traffic in our compactable queue rather than the opaque SDK queue.
        let limit=(rate.max(0) as usize / 5).clamp(4*1024,48*1024);
        let pending=pending.max(0) as usize;
        Self { remaining:limit.saturating_sub(pending),empty:pending==0 }
    }
    fn can_send(&self, len: usize) -> bool { self.empty || len<=self.remaining }
    fn consume(&mut self, len: usize) { self.remaining=self.remaining.saturating_sub(len);self.empty=false; }
}

