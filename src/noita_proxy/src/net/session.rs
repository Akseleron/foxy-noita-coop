//! Application-level stream per remote participant, independent of Steam or QUIC.
//! Acknowledgement means ordered admission at the remote proxy, not an engine commit.
//! Message identity is (session, epoch, sender instance, recipient instance, sequence).
use super::{
    flow::{Admission, Contention, Queued, SEND_BACKLOG_MAX_BYTES, SendBacklog},
    messages::NetMsg,
    omni::OmniPeerId,
    protocol::{self, Assembly, Fault, HEADER, Header, Kind, MAX_BODY, REQUIRED, Run, SUPPORT},
};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};
use tangled::Reliability;
use tracing::warn;
use traffic::wait::Stop;
mod biome;
mod hints;
mod membership;
mod pacing;
mod realtime;
mod rebind;
mod recovery;
mod snapshots;
mod steam;
mod traffic;
pub(super) use steam::SteamPath;

const HELLO_INTERVAL: Duration = Duration::from_millis(500);
const MOTION_TURN: Duration = Duration::from_millis(800);
// At 32 kbit/s shared by seven destinations, the SDK budget can
// contain 256 bytes but short records only get admitted below 114.
// 142 bytes at 571 B/s take 249 ms, rounded to the next 20 ms tick.
const MOTION_RELIEF: Duration = Duration::from_millis(260);
const HEARTBEAT: Duration = Duration::from_secs(1);
const SILENCE: Duration = Duration::from_secs(4);
const RETRY: Duration = Duration::from_secs(2);
const ACK_DELAY: Duration = Duration::from_millis(25);
const MAX_FLIGHT_BYTES: usize = 128 * 1024;
const MAX_FLIGHT_MESSAGES: usize = 192;
const MAX_REALTIME_BYTES: usize = 128 * 1024;
const MAX_REALTIME_MESSAGES: usize = 128;
const MAX_PEERS: usize = 250;
const VISUAL_FLIGHT: usize = 8 * 1024;
const SKIN_BACKLOG: usize = 3 * 1024 * 1024;

#[derive(Debug)]
pub(super) enum Event {
    Connected(OmniPeerId),
    Resumed(OmniPeerId),
    NewRun,
    Withdrawn(OmniPeerId),
    Removed,
    Message(OmniPeerId, NetMsg),
    Failed(OmniPeerId, Fault),
}

struct Flight {
    kind: Kind,
    sequence: u64,
    header_bytes: usize,
    payload: Vec<u8>,
    at: Instant,
    // Preserve queue age for diagnostics. A record waiting in the
    // application during an outage can still get a fast *first* trip.
    first_sent: Instant,
    last_sent: Instant,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Stats {
    // Includes unsent payloads and anything the peer has not ACKed.
    pub bytes: usize,
    pub count: usize,
    pub age: Duration,
    // Same measurement boundary as v4.17: before transport admission.
    pub unsent_bytes: usize,
    pub unsent_age: Duration,
    pub pressure: u32,
    pub recovering: bool,
    pub failed: bool,
    pub retransmits: u64,
    pub superseded: u64,
    pub late: u64,
    pub skin_retries: u64,
}

/// Diagnostic sample for the local UI. Times use the local monotonic clock.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PeerHealth {
    pub id: OmniPeerId,
    pub ready: bool,
    pub since_frame: Option<Duration>,
    pub stats: Stats,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Opening {
    Immediate,
    HostGrace,
    AwaitHost,
}

struct Stream {
    traffic: Option<Box<traffic::Meter>>,
    biome: biome::Cursor,
    remote: u64,
    ready: bool,
    suspended: bool,
    placeholder: bool,
    replay: Option<u64>,
    gap: bool,
    // Unlike the Gap request, this fence survives partial replay. A frame
    // beyond a hole is discarded, so it too must be admitted in order.
    missing_through: u64,
    // Last outbound sequence already in flight when the path returned.
    // Later sends must not extend this boundary while the old prefix drains.
    resume_through: u64,
    // First unconfirmed record at capture. Repeated downlink traffic with
    // the same stalled ACK must not move the boundary on every heartbeat.
    resume_from: u64,
    last_gap: Option<(u64, Instant)>,
    recovery: Option<recovery::Check>,
    announced: bool,
    roster_due: Instant,
    roster_ack: u64,
    last_rebind: Option<Instant>,
    hello_due: Instant,
    opening: Opening,
    respond: bool,
    next_ack: Instant,
    ack_dirty: bool,
    // An already processed record was sent again. A new ordered reply
    // can block behind earlier writes, so keep its explicit confirmation.
    repeat_ack: bool,
    last_receive: Instant,
    last_progress: Instant,
    contention: Contention,
    tx: u64,
    rx: u64,
    tx_live: u64,
    motion_due: Instant,
    path_interval: Duration,
    path_loss: pacing::Loss,
    window: pacing::Window,
    hints: hints::Hints,
    motion_turn: Instant,
    motion_credit: bool,
    motion_relief: Option<Instant>,
    rx_live: realtime::Realtime,
    flight: VecDeque<Flight>,
    flight_bytes: usize,
    pending: SendBacklog,
    maps: SendBacklog,
    visual_active: Option<(Queued, usize)>,
    visual_in_flight: usize,
    visual_assembly: Assembly,
    skin_retries: u64,
    active: Option<(Queued, usize)>,
    live: VecDeque<Queued>,
    live_bytes: usize,
    assembly: Assembly,
    fault: Option<Fault>,
    early_reject: Option<Box<Header>>,
    notified: bool,
    retry_count: u64,
    retry_after: Duration,
    batch: Option<(Vec<u8>, usize)>,
    old_live: u64,
}

impl Stream {
    fn new(now: Instant) -> Self {
        Self {
            traffic: traffic::Meter::enabled(now),
            biome: biome::Cursor::default(),
            remote: 0,
            ready: false,
            suspended: false,
            placeholder: false,
            replay: None,
            gap: false,
            missing_through: 0,
            resume_through: 0,
            resume_from: 0,
            last_gap: None,
            recovery: None,
            announced: false,
            roster_due: now,
            roster_ack: 0,
            last_rebind: None,
            hello_due: now,
            opening: Opening::Immediate,
            respond: false,
            next_ack: now + HEARTBEAT,
            ack_dirty: false,
            repeat_ack: false,
            last_receive: now,
            last_progress: now,
            contention: Contention::default(),
            tx: 1,
            rx: 0,
            tx_live: 1,
            motion_due: now,
            path_interval: Duration::ZERO,
            path_loss: pacing::Loss::default(),
            window: pacing::Window::default(),
            hints: hints::Hints::default(),
            motion_turn: now + MOTION_TURN,
            motion_credit: false,
            motion_relief: None,
            rx_live: realtime::Realtime::default(),
            flight: VecDeque::new(),
            flight_bytes: 0,
            pending: SendBacklog::empty(now),
            maps: SendBacklog::empty(now),
            visual_active: None,
            visual_in_flight: 0,
            visual_assembly: Assembly::default(),
            skin_retries: 0,
            active: None,
            live: VecDeque::new(),
            live_bytes: 0,
            assembly: Assembly::default(),
            fault: None,
            early_reject: None,
            notified: false,
            retry_count: 0,
            retry_after: RETRY,
            batch: None,
            old_live: 0,
        }
    }

    fn header(&self, local: u64, run: Run, kind: Kind, sequence: u64) -> Header {
        Header {
            kind,
            features: SUPPORT,
            run,
            sender: local,
            target: self.remote,
            sequence,
            ack: self.rx,
        }
    }

    fn first_pending(&self) -> u64 {
        self.flight.front().map_or(self.tx, |f| f.sequence)
    }

    fn visual_bytes(&self) -> usize {
        self.maps.bytes
            + self
                .visual_active
                .as_ref()
                .map_or(0, |(item, offset)| item.data.len() - offset)
    }

    fn reliable_bytes(&self) -> usize {
        self.pending.bytes
            + self.visual_bytes()
            + self.flight_bytes
            + self
                .active
                .as_ref()
                .map_or(0, |(item, offset)| item.data.len() - offset)
    }

    fn inbound_stalled(&self, now: Instant) -> bool {
        !self.ready
            || self.suspended
            || now.saturating_duration_since(self.last_receive) >= SILENCE
    }

    fn transport_stalled(&self, now: Instant) -> bool {
        self.inbound_stalled(now)
            || (self.reliable_bytes() != 0
                && now.saturating_duration_since(self.last_progress) >= Duration::from_secs(8))
    }

    fn path_stalled(&self, now: Instant) -> bool {
        self.transport_stalled(now)
            || self.first_pending() <= self.resume_through
            || (self.rx < self.missing_through && !self.biome.ahead())
    }

    fn stats(&self, now: Instant) -> Stats {
        let unsent_age = self
            .pending
            .oldest_age(now)
            .max(self.maps.oldest_age(now))
            .max(
                self.visual_active
                    .as_ref()
                    .map_or(Duration::ZERO, |(q, _)| now.saturating_duration_since(q.at)),
            )
            .max(
                self.live
                    .front()
                    .map_or(Duration::ZERO, |q| now.saturating_duration_since(q.at)),
            )
            .max(
                self.active
                    .as_ref()
                    .map_or(Duration::ZERO, |(q, _)| now.saturating_duration_since(q.at)),
            );
        let age = unsent_age.max(
            self.flight
                .iter()
                .map(|f| now.saturating_duration_since(f.at))
                .max()
                .unwrap_or_default(),
        );
        let bytes = self.reliable_bytes() + self.live_bytes;
        let recovering = self.announced && (self.biome.ahead() || self.path_stalled(now));
        let pressure = if recovering
            || self.fault.is_some()
            || bytes >= 1024 * 1024
            || age >= Duration::from_secs(8)
        {
            3
        } else if bytes >= 256 * 1024 || age >= Duration::from_secs(2) {
            2
        } else if bytes >= 64 * 1024 || age >= Duration::from_millis(500) {
            1
        } else {
            0
        };
        Stats {
            bytes,
            unsent_bytes: bytes - self.flight_bytes,
            unsent_age,
            count: self.pending.len()
                + self.maps.len()
                + self.flight.len()
                + self.live.len()
                + usize::from(self.active.is_some())
                + usize::from(self.visual_active.is_some()),
            age,
            pressure: pressure.max(self.window.producer_pressure()),
            recovering,
            failed: self.fault.is_some(),
            retransmits: self.retry_count,
            superseded: self.pending.merged_count() as u64,
            late: self.old_live,
            skin_retries: self.skin_retries,
        }
    }

    fn queue(&mut self, data: Vec<u8>, kind: &'static str, reliable: bool, now: Instant) {
        if self.fault.is_some() {
            return;
        }
        if let Some(t) = &mut self.traffic {
            let phase = if reliable {
                "source_ordered"
            } else {
                "source_live"
            };
            t.add(phase, kind, data.len());
            if reliable && kind == "lua_rpc" && let Some(wait) = &mut t.wait {
                wait.offered(&data, now);
            }
            if kind == "entity_event" {
                t.entity_fields(&data);
            }
        }
        if !reliable {
            // Voice and coordinates have no useful playback semantics after an outage.
            if !self.ready || data.len() > protocol::FRAGMENT {
                self.old_live += 1;
                return;
            }
            // Never merge opaque Lua or transitions. Both a new full state
            // and a button edge can supersede an unsent ordinary movement.
            let replace = match kind {
                "player_motion" | "player_change" => Some("player_motion"),
                "coordinates" | "voice" | "camera" | "interest" => Some(kind),
                _ => None,
            };
            if let Some(kind) = replace {
                if let Some(i) = self.live.iter().position(|q| q.kind == kind) {
                    self.live_bytes -= self.live.remove(i).unwrap().data.len();
                    self.old_live += 1;
                }
            }
            while self.live.len() >= MAX_REALTIME_MESSAGES
                || self.live_bytes + data.len() > MAX_REALTIME_BYTES
            {
                self.live_bytes -= self.live.pop_front().unwrap().data.len();
                self.old_live += 1;
            }
            self.live_bytes += data.len();
            self.live.push_back(Queued {
                data,
                kind,
                at: now,
            });
            return;
        }
        if kind == "game_closed" {
            // A postponed input must not leave after the ordered close.
            // Casts and item transactions already have their own reliable
            // records. Leave that transcript and other live classes intact.
            let before = self.live.len();
            self.live.retain(|q| {
                !matches!(q.kind, "player_motion" | "player_change" | "coordinates")
            });
            self.live_bytes = self.live.iter().map(|q| q.data.len()).sum();
            self.old_live += (before - self.live.len()) as u64;
            self.hints.forget_positions();
            self.hints.snapshots.forget("coordinates");
        }
        // Large absolute snapshots can use the ordered lane. They bypass
        // repetition control but invalidate a previous short value.
        self.hints.snapshots.forget(kind);
        // Asset contents can be requested again by epoch/id. Refuse before
        // assigning sequence numbers or making gameplay compete for its cap.
        if kind == "skin_asset"
            && (self.visual_bytes() + self.visual_in_flight + data.len() > SKIN_BACKLOG
                || self.maps.len() >= 128
                || self.reliable_bytes() + data.len() > SEND_BACKLOG_MAX_BYTES)
        {
            self.skin_retries += 1;
            if self.skin_retries.is_power_of_two() {
                warn!(
                    "Deferred {} optional skin uploads. Missing asset requests will retry",
                    self.skin_retries
                );
            }
            return;
        }
        if self.reliable_bytes() == 0 {
            self.last_progress = now;
        }
        if data.len() > MAX_BODY
            || data.len() > SEND_BACKLOG_MAX_BYTES.saturating_sub(self.reliable_bytes())
        {
            self.fault = Some(Fault::Capacity);
            return;
        }
        // A map or explicitly typed texture can be paused between fragments.
        // No guessed classification of arbitrary Lua data changes its order.
        let visual = matches!(kind, "map" | "skin_asset");
        let queue = if visual {
            &mut self.maps
        } else {
            &mut self.pending
        };
        // An appended snapshot may compose with any recent unsent record.
        // Invalidate a cached refused prefix in that case.
        let merged = queue.merged_count();
        if !queue.enqueue(data, kind, now) {
            self.fault = Some(Fault::Capacity);
        }
        if !visual && queue.merged_count() != merged {
            self.batch = None;
        }
    }

    // Within this stream the peer's admitted prefix cannot shrink. With
    // an empty flight, tx - 1 is still the last confirmed sequence. Equal
    // ACKs are legal: an idle peer sends them as heartbeats.
    fn regressed_ack(&self, ack: u64) -> bool {
        ack < self.first_pending().saturating_sub(1)
    }

    fn acknowledge(&mut self, ack: u64, now: Instant) -> Result<(), Fault> {
        if ack >= self.tx {
            return Err(Fault::History);
        }
        // Capture before updating last_progress or last_receive. A current
        // position can carry a single delayed pre-outage ACK even while
        // the return path is still blocked. Do not resume gameplay on it.
        // Keep accepting and acknowledging data in both directions.
        // A replacement or another period of silence is a new outage, even
        // if the previous prefix has only partially drained. On a continuous
        // downlink recapture only after fresh progress stalls again.
        if self.announced
            && let Some(last) = self.flight.back()
            && (self.inbound_stalled(now)
                || (self.first_pending() != self.resume_from && self.transport_stalled(now)))
        {
            self.resume_from = self.first_pending();
            self.resume_through = last.sequence;
        }
        while self.flight.front().is_some_and(|f| f.sequence <= ack) {
            let flight = self.flight.pop_front().unwrap();
            self.flight_bytes -= flight.payload.len() + flight.header_bytes;
            if flight.kind == Kind::Visual {
                self.visual_in_flight -= flight.payload.len() + flight.header_bytes;
            }
            self.window.acknowledged(now, flight.first_sent);
            let observed = now.saturating_duration_since(flight.last_sent);
            self.retry_after =
                ((self.retry_after * 3 + observed * 3) / 4).clamp(RETRY, Duration::from_secs(12));
            self.last_progress = now;
        }
        Ok(())
    }

    fn receive(&mut self, h: Header, body: &[u8], now: Instant) -> Result<Vec<NetMsg>, Fault> {
        if self.biome.predates_map(h) {
            self.old_live += 1;
            return Ok(Vec::new());
        }
        let older = self.regressed_ack(h.ack);
        let advances_ack = h.ack >= self.first_pending();
        self.acknowledge(h.ack, now)?;
        let messages = match h.kind {
            Kind::Reliable | Kind::Batch | Kind::Visual => {
                if self.biome.ahead() {
                    // ACK the admitted prefix only. The bounded sender flight
                    // table retains the suffix until our own game has loaded.
                    let ahead = h.sequence.saturating_sub(self.rx);
                    self.biome.held |= (1..=MAX_FLIGHT_MESSAGES as u64).contains(&ahead);
                    if advances_ack || (!older && ahead == 1) {
                        self.heard(h.kind, now);
                    }
                    return Ok(Vec::new());
                }
                if !self.ack_dirty {
                    self.next_ack = self.next_ack.min(now + ACK_DELAY);
                }
                self.ack_dirty = true;
                if h.sequence != self.rx + 1 {
                    // Duplicate, or a gap after a transport replacement. Repeat the
                    // last cumulative ACK. Do not apply a suffix without its prefix.
                    // A valid sender cannot be more than one full flight
                    // ahead. Never install an unreachable fence from junk.
                    let ahead = h.sequence.saturating_sub(self.rx);
                    if ahead > 1 && ahead <= MAX_FLIGHT_MESSAGES as u64 {
                        self.gap = true;
                        self.missing_through = self.missing_through.max(h.sequence);
                    }
                    self.repeat_ack |= h.sequence <= self.rx;
                    self.next_ack = now;
                    if advances_ack {
                        self.heard(h.kind, now);
                    }
                    return Ok(Vec::new());
                }
                let message = if h.kind == Kind::Visual {
                    self.visual_assembly.visual(body)?.into_iter().collect()
                } else if h.kind == Kind::Batch {
                    self.assembly.batch(body)?
                } else {
                    self.assembly.accept(body)?.into_iter().collect()
                };
                if message
                    .iter()
                    .any(|m| matches!(m, NetMsg::PlayerFrame { .. }))
                {
                    return Err(Fault::Malformed);
                }
                self.biome.admit(h.kind, &message)?;
                self.rx = h.sequence;
                self.gap = false;
                if self.traffic.is_some() {
                    traffic::order::received(&h, &message);
                }
                message
            }
            Kind::Realtime => match self.rx_live.admit(h.sequence, body, self.traffic.as_deref_mut())? {
                Some(data) => {
                    if self.traffic.is_some()
                        && matches!(data, NetMsg::PlayerFrame { .. })
                        && let Some(stamp) = traffic::position::Stamp::capture(None)
                    {
                        stamp.record(h, "rx");
                    }
                    vec![data]
                }
                None => {
                    self.old_live += 1;
                    if !advances_ack {
                        return Ok(Vec::new());
                    }
                    Vec::new()
                }
            },
            Kind::Gap => {
                if self
                    .flight
                    .front()
                    .is_some_and(|first| first.sequence == h.ack + 1)
                    && self.last_gap.is_none_or(|(ack, at)| {
                        ack != h.ack || now.saturating_duration_since(at) >= RETRY
                    })
                {
                    self.replay = Some(h.ack + 1);
                    self.last_gap = Some((h.ack, now));
                }
                Vec::new()
            }
            Kind::Ack => Vec::new(),
            Kind::Resync => return Err(Fault::History),
            Kind::Reject => return Err(Fault::Version),
            _ => return Err(Fault::Malformed),
        };
        // A delayed record can still fill an ordered hole. Deliver and ACK
        // it normally, but its older reverse prefix cannot prove recovery.
        if !older {
            self.heard(h.kind, now);
        }
        Ok(messages)
    }

    fn poll(
        &mut self,
        local: u64,
        run: Run,
        now: Instant,
        motion_floor: Duration,
        mut send: impl FnMut(Vec<u8>, Reliability, Duration) -> bool,
    ) {
        use Reliability::{Reliable, Unreliable};
        if let Some(t) = &mut self.traffic {
            t.poll(now);
        }
        if self.suspended {
            return;
        }
        if let Some(problem) = self.fault {
            if let Some(reject) = self.early_reject.as_deref()
                && now >= self.hello_due
            {
                if send(reject.write(&[]), Reliable, Duration::ZERO) {
                    self.early_reject = None;
                }
                self.hello_due = now + HEARTBEAT;
            } else if self.remote != 0 && now >= self.hello_due && run.session != 0 {
                let kind = if matches!(problem, Fault::Features | Fault::Version) {
                    Kind::Reject
                } else {
                    Kind::Resync
                };
                send(
                    self.header(local, run, kind, 0).write(&[]),
                    Reliable,
                    Duration::ZERO,
                );
                self.hello_due = now + HEARTBEAT;
            }
            return;
        }
        if self.respond && self.remote != 0 && run.session != 0 {
            let frame = self
                .header(local, run, Kind::Welcome, self.first_pending())
                .write(&[]);
            self.respond = !send(frame, Reliable, Duration::ZERO);
            if self.respond {
                return;
            }
        }
        if !self.ready {
            if self.opening != Opening::AwaitHost && now >= self.hello_due {
                self.opening = Opening::Immediate;
                let hello = self
                    .header(local, run, Kind::Hello, self.first_pending())
                    .write(&[]);
                send(hello, Reliable, Duration::ZERO);
                self.hello_due = now + HELLO_INTERVAL;
            }
            return;
        }
        self.window
            .feedback(now, self.last_progress, self.flight_bytes);
        self.window.probe_relay(
            now,
            self.last_receive,
            self.flight.front().map(|f| f.first_sent),
        );
        let mut motion_floor = motion_floor.max(self.window.motion_floor());
        if !self.window.sdk.spacing.is_zero()
            && let Some(item) = self
                .active
                .as_ref()
                .map(|(q, _)| q)
                .or_else(|| self.pending.items.front())
            && item.data.len() > self.window.sdk.payload
        {
            motion_floor = motion_floor.max(self.window.sdk.spacing);
        }
        // On a thin uplink the first successful send can consume every
        // opening. One admitted reliable record earns one turn, never a
        // growing debt. A blocked or oversized action still gets to drain.
        let mut yield_once = false;
        if self.motion_credit
            && now >= self.motion_turn
            && !self.gap
            && self.replay.is_none()
            && let Some(i) = self
                .live
                .iter()
                .position(|q| matches!(q.kind, "player_motion" | "player_change"))
            && self.live[i].data.len() <= 256
        {
            // Steam's unreliables may be declined well before the small
            // reliable budget is exhausted. Bound the time for the SDK to
            // empty the short tail, and never wait for success on a dead link.
            if now >= self.motion_due {
                self.send_live(i, local, run, now, motion_floor, &mut send);
            }
            // An expired or dropped input cannot hold new gameplay back.
            if self.motion_credit
                && self
                    .live
                    .get(i)
                    .is_some_and(|item| item.kind == "player_motion")
            {
                let end = *self.motion_relief.get_or_insert(now + MOTION_RELIEF);
                if now < end {
                    yield_once = true;
                } else {
                    self.motion_credit = false;
                    self.motion_relief = None;
                    self.motion_turn = now + MOTION_TURN;
                }
            }
        }
        let limit = self.window.limit(now, self.last_receive);
        let stop = if yield_once {
            Stop::Motion
        } else {
            self.send_reliable(local, run, now, limit, &mut send)
        };
        if let Some(wait) = self.traffic.as_mut().and_then(|t| t.wait.as_mut()) {
            wait.ended(stop);
        }
        self.check_suffix(local, run, now, &mut send);
        if now >= self.next_ack {
            let kind = if self.gap { Kind::Gap } else { Kind::Ack };
            let ack = self.header(local, run, kind, 0).send_record(&[]);
            let ack_len = ack.len();
            if send(ack, Unreliable, Duration::ZERO) {
                if let Some(t) = &mut self.traffic {
                    t.add("control", if self.gap { "gap" } else { "ack" }, ack_len);
                }
                self.ack_dirty = false;
                self.repeat_ack = false;
                self.next_ack = now + HEARTBEAT;
            } else {
                self.next_ack = now + ACK_DELAY;
            }
        }
        // Limited best-effort work per iteration. A stale input must not consume
        // fresh bandwidth after recovery.
        for _ in 0..16 {
            // At most one unsent motion can wait here. A held position
            // never delays other streams, key transitions or slot changes.
            let defer = self.live.front().is_some_and(|q| q.kind == "player_motion")
                && (now < self.motion_due
                    || self.window.await_motion_reply(now, self.last_receive));
            let index = usize::from(defer);
            if self.live.len() <= index {
                break;
            }
            self.send_live(index, local, run, now, motion_floor, &mut send);
        }
        if self.live.is_empty()
            && self.pending.is_empty()
            && self.active.is_none()
            && self.replay.is_none()
            && !self.gap
            && self.flight.len() < MAX_FLIGHT_MESSAGES
        {
            self.send_visual(local, run, now, limit, &mut send);
        }
    }

    fn send_live(
        &mut self,
        index: usize,
        local: u64,
        run: Run,
        now: Instant,
        motion_floor: Duration,
        send: &mut impl FnMut(Vec<u8>, Reliability, Duration) -> bool,
    ) {
        let item = &self.live[index];
        let motion = matches!(item.kind, "player_motion" | "player_change");
        let mut hint = None;
        let delay = self.window.repeat_delay(now, self.last_receive);
        let sample = self
            .hints
            .snapshots
            .classify(item.kind, &item.data, delay, now);
        let mut held = matches!(sample, snapshots::Admission::SuppressRepeat);
        if matches!(item.kind, "coordinates" | "camera" | "interest") {
            let pressure = self.window.hint_pressure().max(self.stats(now).pressure);
            if pressure != 0 {
                hint = hints::Hint::decode(&item.data);
                held |= hint.is_some_and(|h| self.hints.hold(h, pressure, now, delay));
            } else {
                // Typed motion backoff must not survive unobserved changes
                // of death or visibility. Exact snapshots have their own
                // per-admission history and do not require a decode.
                self.hints.forget_positions();
            }
        }
        if held || now.saturating_duration_since(item.at) > Duration::from_millis(250) {
            self.old_live += 1;
        } else {
            let header = self.header(local, run, Kind::Realtime, self.tx_live);
            let frame = header.send_record(&item.data);
            let stamp = if self.traffic.is_some() && motion {
                traffic::position::Stamp::capture(Some(item.at))
            } else {
                None
            };
            self.tx_live += 1;
            let wire_len = frame.len();
            if send(frame, Reliability::Unreliable, Duration::ZERO) {
                if let Some(t) = &mut self.traffic {
                    t.add("live", item.kind, wire_len);
                    if let Some(stamp) = stamp {
                        stamp.record(header, "tx");
                    }
                }
                if let Some(hint) = hint {
                    self.hints.sent(hint, now);
                }
                if let snapshots::Admission::Remember(index) = sample {
                    self.hints.snapshots.sent(index, &item.data, now);
                }
                // A successfully admitted FEW5 datagram carries the same
                // cumulative ACK. Keep an early fallback for a lost datagram
                // and never defer a due ACK, duplicate or missing prefix.
                if self.ack_dirty && !self.gap && !self.repeat_ack && now < self.next_ack {
                    self.ack_dirty = false;
                    self.next_ack = now + Duration::from_millis(250);
                }
                if motion {
                    self.window.note_motion(wire_len);
                    let ms = match self.stats(now).pressure {
                        0 => 0,
                        1 => 33,
                        2 => 66,
                        _ => 125,
                    };
                    self.motion_relief = None;
                    // This deadline gates only replaceable position samples.
                    // Changes of inputs and slots use the immediate path.
                    self.motion_due = now
                        + Duration::from_millis(ms)
                            .max(self.path_interval)
                            .max(motion_floor);
                    self.motion_turn = now + MOTION_TURN;
                    self.motion_credit = false;
                }
            } else if item.kind == "player_motion" {
                // Retry only the latest full state. A newer position or
                // transition replaces it, and its original expiry is fixed.
                self.motion_due = now + Duration::from_millis(20);
                return;
            } else {
                self.old_live += 1;
            }
        }
        self.live_bytes -= self.live.remove(index).unwrap().data.len();
    }

    fn send_visual(
        &mut self,
        local: u64,
        run: Run,
        now: Instant,
        limit: usize,
        send: &mut impl FnMut(Vec<u8>, Reliability, Duration) -> bool,
    ) {
        if self.visual_active.is_none() {
            self.visual_active = self.maps.pop(now).map(|p| (p, 0));
        }
        let Some((item, offset)) = self.visual_active.as_ref() else {
            return;
        };
        let at = item.at;
        // Preserve a small map tile already fitting one visual frame.
        // Splitting that tile would add a second sequence and can place
        // it behind an unrelated action or another recovery boundary.
        let fragment = if item.data.len() > protocol::VISUAL_FRAGMENT {
            protocol::VISUAL_FRAGMENT.min(self.window.sdk.payload)
        } else {
            protocol::VISUAL_FRAGMENT
        };
        let size = (item.data.len() - offset).min(fragment);
        let wire_size = HEADER + 8 + size;
        if self.visual_in_flight + wire_size > VISUAL_FLIGHT
            || self.flight_bytes + wire_size > limit
        {
            return;
        }
        let payload = protocol::fragment_limited(&item.data, *offset, fragment);
        let header = self.header(local, run, Kind::Visual, self.tx);
        if !send(
            header.send_record(&payload),
            Reliability::Reliable,
            now.saturating_duration_since(at),
        ) {
            return;
        }
        self.track(Kind::Visual, payload, at, now);
        let (item, offset) = self.visual_active.as_mut().unwrap();
        *offset += size;
        if *offset == item.data.len() {
            self.visual_active = None;
        }
    }

    fn probe(
        &mut self,
        local: u64,
        run: Run,
        now: Instant,
        send: &mut impl FnMut(Vec<u8>, Reliability, Duration) -> bool,
    ) -> bool {
        use Reliability::Reliable;
        // On a functioning reliable connection the ACK arrives before this path.
        if let Some(front) = self.flight.front()
            && now.saturating_duration_since(front.last_sent) >= self.retry_after
            && now.saturating_duration_since(self.last_progress) >= self.retry_after
        {
            let frame = self
                .header(local, run, front.kind, front.sequence)
                .send_record(&front.payload);
            let wire_len = frame.len();
            if send(frame, Reliable, now.saturating_duration_since(front.at)) {
                if let Some(t) = &mut self.traffic {
                    t.add("retry", "probe", wire_len);
                }
                self.flight.front_mut().unwrap().last_sent = now;
                self.retry_after = (self.retry_after * 2).min(Duration::from_secs(12));
                self.retry_count += 1;
            }
            return true;
        }
        false
    }

    fn send_reliable(
        &mut self,
        local: u64,
        run: Run,
        now: Instant,
        limit: usize,
        send: &mut impl FnMut(Vec<u8>, Reliability, Duration) -> bool,
    ) -> Stop {
        use Reliability::Reliable;
        if limit == 0 {
            self.probe(local, run, now, send);
            return Stop::Closed;
        }
        // A verified reconnect (or an explicit gap) identifies an unconfirmed
        // suffix. Resume in sequence and obey exactly the same transport budget.
        // On an ACK timeout alone, probe one segment to avoid blind bursts.
        let start = self
            .replay
            .unwrap_or(0)
            .saturating_sub(self.first_pending()) as usize;
        let mut replayed = self
            .flight
            .iter()
            .take(start)
            .map(|part| part.header_bytes + part.payload.len())
            .sum::<usize>();
        for _ in 0..16 {
            let Some(sequence) = self.replay else {
                break;
            };
            let first = self.first_pending();
            let sequence = sequence.max(first);
            if sequence >= self.tx {
                self.replay = None;
                break;
            }
            let index = (sequence - first) as usize;
            let part = &self.flight[index];
            replayed += part.header_bytes + part.payload.len();
            // The first record may predate the narrow path. It must
            // make progress as-is, even if larger than the new budget.
            if index != 0 && replayed > limit {
                self.probe(local, run, now, send);
                return Stop::Replay;
            }
            let frame = self
                .header(local, run, part.kind, sequence)
                .send_record(&part.payload);
            let wire_len = frame.len();
            if !send(frame, Reliable, now.saturating_duration_since(part.at)) {
                return Stop::Transport;
            }
            if let Some(t) = &mut self.traffic {
                t.add("retry", "replay", wire_len);
            }
            self.flight[index].last_sent = now;
            self.retry_count += 1;
            self.replay = Some(sequence + 1);
        }
        if self.replay.is_some() {
            return Stop::Replay;
        }
        if self.probe(local, run, now, send) {
            return Stop::Probe;
        }
        let fragment = self.window.fragment(limit);
        for _ in 0..32 {
            if self.flight.len() >= MAX_FLIGHT_MESSAGES {
                return Stop::Count;
            }
            if self.active.is_none() {
                let age = self.pending.oldest_age(now);
                // Keep only a short unsequenced state prefix on degraded
                // Direct paths. Never hold a user action, gameplay event,
                // terrain control packet, or a previously admitted fragment.
                if age < self.window.coalescing_time()
                    && self.pending.items.len() <= 12
                    && self.pending.items.iter().all(|q| {
                        matches!(
                            q.kind,
                            "entity_kinematic"
                                | "entity_pose"
                                | "entity_checkpoint"
                                | "terrain_delta"
                        )
                    })
                {
                    return Stop::Other;
                }
                // A batch never draws records beyond an epoch boundary.
                if self.pending.len() >= 2 {
                    if self.batch.is_none() {
                        self.batch = protocol::batch(
                            self.pending
                                .items
                                .iter()
                                .take_while(|q| q.kind != "biome")
                                .map(|q| q.data.as_slice()),
                        );
                    }
                    if let Some((payload, _)) = &self.batch {
                        if self.flight_bytes + HEADER + payload.len() > limit {
                            return Stop::Budget;
                        }
                        let header = self.header(local, run, Kind::Batch, self.tx);
                        let frame = header.send_record(payload);
                        if !send(frame, Reliable, age) {
                            return Stop::Transport;
                        }
                        let (payload, n) = self.batch.take().unwrap();
                        let at = self.pending.items.front().unwrap().at;
                        if let Some(t) = &mut self.traffic {
                            let wire = protocol::compact::header_size(self.tx, self.rx) + payload.len();
                            for (i, q) in self.pending.items.iter().take(n).enumerate() {
                                traffic::order::admitted(q, &header, i, wire, self.flight_bytes, &mut t.wait);
                            }
                        }
                        for _ in 0..n {
                            self.pending.pop(now);
                        }
                        self.track(Kind::Batch, payload, at, now);
                        continue;
                    }
                }
                let source = &mut self.pending;
                let Some(next) = source.items.front() else {
                    return Stop::Other;
                };
                if self.flight_bytes + HEADER + 8 + next.data.len().min(fragment) > limit {
                    return Stop::Budget;
                }
                self.active = source.pop(now).map(|p| (p, 0));
            }
            let (item, offset) = self.active.as_ref().unwrap();
            let at = item.at;
            let payload = protocol::fragment_limited(&item.data, *offset, fragment);
            if self.flight_bytes + payload.len() + HEADER > limit {
                return Stop::Budget;
            }
            let n = payload.len() - 8;
            let header = self.header(local, run, Kind::Reliable, self.tx);
            if !send(
                header.send_record(&payload),
                Reliable,
                now.saturating_duration_since(at),
            ) {
                if *offset == 0 {
                    let (item, _) = self.active.take().unwrap();
                    let queue = &mut self.pending;
                    queue.bytes += item.data.len();
                    queue.items.push_front(item);
                }
                return Stop::Transport;
            }
            if let Some(t) = &mut self.traffic && *offset + n == item.data.len() {
                let wire = protocol::compact::header_size(self.tx, self.rx) + payload.len();
                traffic::order::admitted(item, &header, 0, wire, self.flight_bytes, &mut t.wait);
            }
            self.track(Kind::Reliable, payload, at, now);
            let (item, offset) = self.active.as_mut().unwrap();
            *offset += n;
            if *offset == item.data.len() {
                self.active = None;
            }
        }
        Stop::Burst
    }

    fn track(&mut self, kind: Kind, payload: Vec<u8>, at: Instant, now: Instant) {
        if self.flight.is_empty() {
            self.last_progress = now;
        }
        let header_bytes = protocol::compact::header_size(self.tx, self.rx);
        if let Some(t) = &mut self.traffic {
            let name = match kind {
                Kind::Batch => "batch",
                Kind::Visual => "visual",
                _ => "fragment",
            };
            t.add("ordered", name, payload.len() + header_bytes);
        }
        self.flight_bytes += payload.len() + header_bytes;
        if kind == Kind::Visual {
            self.visual_in_flight += payload.len() + header_bytes;
        }
        self.motion_credit = true;
        self.flight.push_back(Flight {
            kind,
            sequence: self.tx,
            header_bytes,
            payload,
            at,
            first_sent: now,
            last_sent: now,
        });
        self.tx += 1;
        if !self.gap && !self.repeat_ack {
            self.ack_dirty = false;
            self.next_ack = now + HEARTBEAT;
        }
    }
}

#[derive(Default)]
pub(super) struct Session {
    generation: u16,
    host: OmniPeerId,
    is_host: bool,
    local: u64,
    run: Run,
    peers: BTreeMap<u64, Stream>,
    last_served: Option<u64>,
    next_direct_probe: Option<Instant>,
    members: membership::Membership,
    rebind: Option<rebind::Rebind>,
}

impl Session {
    pub(super) fn new(host: OmniPeerId, is_host: bool, local: u64, session: u64) -> Self {
        Self {
            generation: 0,
            host,
            is_host,
            local: local.max(1),
            run: if is_host {
                Run {
                    session: session.max(1),
                    epoch: 1,
                }
            } else {
                Run::default()
            },
            peers: BTreeMap::new(),
            last_served: None,
            next_direct_probe: None,
            members: Default::default(),
            rebind: None,
        }
    }

    /// Steam resolves the owner asynchronously. Never migrate an active run
    /// merely because the lobby proposes a different owner.
    pub(super) fn bind_host(&mut self, id: OmniPeerId) {
        if !self.is_host && self.run.session == 0 {
            self.host = id;
        }
    }

    /// Old Direct clients send immediately. Give them one turn. Old hosts
    /// send immediately (v2) or after this grace period (v3 and v4).
    /// An older host may stop silently if it receives a newer frame first.
    /// A new guest therefore lets the host initiate. The host retries Hello
    /// until answered. Silence alone is never evidence of a wire mismatch.
    pub(super) fn connected_direct(&mut self, id: OmniPeerId, now: Instant) -> bool {
        if !self.connected(id, now) {
            return false;
        }
        let stream = self.peers.get_mut(&id.0).unwrap();
        if !stream.announced && stream.remote == 0 {
            if self.is_host {
                stream.opening = Opening::HostGrace;
                stream.hello_due = now + HELLO_INTERVAL;
            } else if id == self.host && self.run == Run::default() {
                stream.opening = Opening::AwaitHost;
            }
        }
        true
    }

    pub(super) fn connected(&mut self, id: OmniPeerId, now: Instant) -> bool {
        if self.members.evicted
            || (self.is_host && self.members.blocked(id.0, now))
            || (self.peers.len() >= MAX_PEERS && !self.peers.contains_key(&id.0))
        {
            return false;
        }
        let stream = self.peers.entry(id.0).or_insert_with(|| Stream::new(now));
        stream.ready = false;
        stream.suspended = false;
        stream.contention = Contention::default();
        stream.placeholder = false;
        stream.hello_due = now;
        stream.early_reject = None;
        stream.opening = Opening::Immediate;
        stream.respond = false;
        stream.recovery = None;
        stream.roster_ack = 0;
        stream.roster_due = now;
        true
    }

    pub(super) fn disconnected(&mut self, id: OmniPeerId) -> bool {
        self.members.departed(id.0);
        self.peers.remove(&id.0).is_some_and(|s| s.announced)
    }

    pub(super) fn suspend(&mut self, id: OmniPeerId) {
        if let Some(s) = self.peers.get_mut(&id.0) {
            s.ready = false;
            s.suspended = true;
        }
    }

    pub(super) fn pause(&mut self) {
        for s in self.peers.values_mut() {
            s.ready = false;
            s.suspended = true;
        }
    }

    fn switch_run(&mut self, run: Run, now: Instant) {
        self.run = run;
        self.generation = 0;
        self.rebind = None;
        self.members.reset_run(self.is_host);
        for stream in self.peers.values_mut() {
            let mut fresh = Stream::new(now);
            fresh.remote = stream.remote;
            fresh.suspended = stream.suspended;
            fresh.placeholder = stream.placeholder;
            fresh.announced = stream.announced;
            fresh.last_rebind = stream.last_rebind;
            *stream = fresh;
        }
    }

    pub(super) fn new_run(&mut self, now: Instant) {
        if self.is_host {
            let run = Run {
                session: self.run.session,
                epoch: self
                    .run
                    .epoch
                    .checked_add(1)
                    .expect("run sequence exhausted"),
            };
            self.switch_run(run, now);
        }
    }

    /// Only gates a new local game bridge. A transport outage can leave the
    /// host stream negotiated without a suspension callback. Do not start a
    /// new game on that stale offer, or retire the existing game's history.
    pub(super) fn can_attach_at(&self, now: Instant) -> bool {
        self.is_host
            || (self.rebind.is_none()
                && self.members.confirmed()
                && self
                    .peers
                    .get(&self.host.0)
                    .is_some_and(|s| s.announced && s.fault.is_none() && !s.path_stalled(now)))
    }

    pub(super) fn game_stats(&self, now: Instant, connected: bool) -> Stats {
        let mut stats = self.stats(now);
        // Before the first host handshake accept_local is already false.
        // After it, show the exact gate used by the TCP bridge: the roster
        // can still be missing even when the host path looks healthy. A
        // cold NG+ guest must be able to launch to report biome_loaded.
        if !connected && !self.is_host && self.run.session != 0 {
            stats.recovering = !self.can_attach_at(now);
        }
        stats
    }

    pub(super) fn participants(&self, include_pending: bool) -> Vec<OmniPeerId> {
        self.peers
            .iter()
            .filter(|(_, s)| s.announced || (include_pending && self.is_host))
            .map(|(&id, _)| OmniPeerId(id))
            .collect()
    }

    pub(super) fn map_ready(&self, id: OmniPeerId) -> bool {
        self.peers.get(&id.0).is_some_and(|s| {
            s.ready
                && s.announced
                && !s.suspended
                && s.fault.is_none()
                && s.maps.is_empty()
                && s.visual_active.is_none()
                && s.reliable_bytes() < 64 * 1024
        })
    }

    pub(super) fn queue(
        &mut self,
        destination: Option<OmniPeerId>,
        data: Vec<u8>,
        kind: &'static str,
        reliable: bool,
        now: Instant,
    ) {
        if self.members.evicted || self.rebind.is_some() {
            return;
        }
        // A guest can begin emitting actions after its roster arrives,
        // before finishing every direct Hello. Assign them to the approved
        // stream now. A later revocation retires the whole old instance.
        let admitted = |id: u64, stream: &Stream| {
            stream.announced
                || (!self.is_host
                    && id != self.host.0
                    && self.members.may_connect(OmniPeerId(id), self.host, false))
        };
        match destination {
            Some(id) => {
                if let Some(stream) = self.peers.get_mut(&id.0) {
                    if admitted(id.0, stream) {
                        if !stream.announced {
                            stream.announce_biome(self.generation, now);
                        }
                        stream.queue(data, kind, reliable, now);
                    }
                }
            }
            None => {
                for (&id, stream) in &mut self.peers {
                    if admitted(id, stream) {
                        if !stream.announced {
                            stream.announce_biome(self.generation, now);
                        }
                        stream.queue(data.clone(), kind, reliable, now);
                    }
                }
            }
        }
    }

    pub(super) fn receive(&mut self, id: OmniPeerId, data: &[u8], now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        if self.members.evicted
            || (self.is_host && self.members.denied_frame(id.0, data, now))
            || !self.members.may_connect(id, self.host, self.is_host)
        {
            return events;
        }
        let Some(stream) = self.peers.get_mut(&id.0) else {
            return events;
        };
        if stream.suspended
            || (!stream.announced && matches!(stream.fault, Some(Fault::Version | Fault::Features)))
        {
            return events;
        }
        // A delayed compact record cannot negotiate, fail, or reopen a
        // stream. Only the full handshake can establish these four fields.
        if Header::is_short(data) && !stream.ready {
            return events;
        }
        let (header, body) = match Header::parse_record(data, self.run, stream.remote, self.local) {
            Ok(parsed) => parsed,
            Err(error) => {
                if !stream.ready && stream.fault.is_none() {
                    if error == Fault::Version
                        && !stream.announced
                        && stream.remote == 0
                        && (self.is_host || (id == self.host && self.run == Run::default()))
                        && let Some(reject) =
                            Header::reject_legacy_greeting(data, self.local, self.run)
                    {
                        stream.early_reject = Some(Box::new(reject));
                        stream.hello_due = now;
                    }
                    stream.fault = Some(error);
                }
                return events;
            }
        };
        if !self.confirm_rebind(id, header, now) {
            return events;
        }
        if header.target != self.local
            && !(header.kind == Kind::Hello && header.target == 0)
            && !(header.kind == Kind::Removed && self.rebind.is_some())
        {
            return events;
        }
        if !self
            .members
            .permits(id, self.host, self.is_host, header.sender)
        {
            return events;
        }
        if matches!(header.kind, Kind::Roster | Kind::RosterAck | Kind::Removed) {
            return self.membership_frame(id, header, body, now);
        }
        if header.kind == Kind::Rebind {
            return self.accept_rebind(id, header, now);
        }
        let stream = self.peers.get(&id.0).unwrap();
        let handshake = matches!(header.kind, Kind::Hello | Kind::Welcome);
        if handshake && id == self.host && !self.is_host && header.run.session != 0 {
            if self.run.session == 0 {
                self.run = header.run;
            } else if header.run.session == self.run.session
                && header.run.epoch > self.run.epoch
                && stream.remote == header.sender
            {
                self.switch_run(header.run, now);
                events.push(Event::NewRun);
            }
        }
        let stream = self.peers.get_mut(&id.0).unwrap();
        if stream.fault.is_some() {
            return events;
        }
        if handshake {
            if stream.remote != 0 && header.sender != stream.remote {
                // A delayed greeting must never reset a healthy connection.
                if !stream.ready && stream.announced && stream.last_rebind.is_none() {
                    stream.fault = Some(Fault::History);
                }
                return events;
            }
            if self.run.session == 0 {
                return events;
            }
            if header.run != self.run
                && !(header.kind == Kind::Hello && header.run == Run::default())
            {
                return events;
            }
            if stream.opening != Opening::Immediate && header.kind == Kind::Hello {
                stream.opening = Opening::Immediate;
                stream.hello_due = now;
            }
            stream.remote = header.sender;
            if header.kind == Kind::Hello {
                stream.respond = true;
            }
            if header.run != self.run || header.target != self.local {
                return events;
            }
            // A delayed, correctly addressed greeting from the same run
            // cannot reopen a replacement transport. Still answer Hello
            // above so the peer can negotiate with its current prefix.
            if stream.regressed_ack(header.ack) {
                return events;
            }
            if header.features & REQUIRED != REQUIRED
                || header.sequence > stream.rx + 1
                || stream.acknowledge(header.ack, now).is_err()
            {
                stream.fault = Some(Fault::History);
                return events;
            }
            stream.heard(header.kind, now);
            if !stream.ready {
                stream.ready = true;
                stream.hints = Default::default();
                if stream.announced {
                    stream.window.replaced(now);
                    stream.replay = Some(stream.first_pending());
                    events.push(Event::Resumed(id));
                } else {
                    stream.announced = true;
                    self.members.dirty = true;
                    events.push(Event::Connected(id));
                }
            }
            return events;
        }
        if header.run != self.run || header.sender != stream.remote {
            return events;
        }
        if !stream.ready {
            // A confirmed peer can report irrecoverable history even when
            // the new handshake could not complete its ACK check.
            if stream.announced && header.kind == Kind::Resync {
                stream.fault = Some(Fault::History);
            }
            return events;
        }
        match stream.receive(header, body, now) {
            Ok(messages) => events.extend(
                messages
                    .into_iter()
                    .filter(|message| stream.biome.accepts(self.generation, message))
                    .map(|message| Event::Message(id, message)),
            ),
            Err(reason) => {
                stream.fault = Some(reason);
            }
        }
        events
    }

    pub(super) fn host_id(&self) -> OmniPeerId {
        self.host
    }

    pub(super) fn health(&self, now: Instant) -> Vec<PeerHealth> {
        self.peers
            .iter()
            .filter(|(_, s)| s.announced || self.is_host)
            .map(|(&id, s)| PeerHealth {
                id: OmniPeerId(id),
                ready: s.ready && !s.suspended && s.announced,
                since_frame: s
                    .announced
                    .then(|| now.saturating_duration_since(s.last_receive)),
                stats: s.stats(now),
            })
            .collect()
    }

    pub(super) fn stats(&self, now: Instant) -> Stats {
        let mut all = Stats {
            recovering: self.rebind.is_some(),
            ..Stats::default()
        };
        let mut live_peer = false;
        let mut shared_pressure = 0;
        for (id, stream) in &self.peers {
            let x = stream.stats(now);
            all.bytes += x.bytes;
            all.unsent_bytes += x.unsent_bytes;
            all.unsent_age = all.unsent_age.max(x.unsent_age);
            all.count += x.count;
            all.age = all.age.max(x.age);
            all.pressure = all.pressure.max(x.pressure);
            // Do not let a small, stranded flight disable terrain checks and
            // cosmetic repair between healthy players during a peer's grace
            // period. Never reduce that peer's own congestion signal.
            let silent = x.recovering
                && stream.announced
                && now.saturating_duration_since(stream.last_receive) >= SILENCE;
            if !silent {
                shared_pressure = shared_pressure.max(x.pressure);
                live_peer |= stream.announced
                    && stream.ready
                    && !stream.suspended
                    && !x.recovering
                    && !x.failed;
            }
            all.recovering |= x.recovering && !self.is_host && *id == self.host.0;
            all.failed |= x.failed;
            all.retransmits += x.retransmits;
            all.superseded += x.superseded;
            all.late += x.late;
            all.skin_retries += x.skin_retries;
        }
        // Preserve the usual global backpressure when alone, waiting for
        // the host, or once the whole room holds even one small send window.
        if live_peer
            && !all.recovering
            && !all.failed
            && all.bytes < 64 * 1024
            && all.count < MAX_FLIGHT_MESSAGES
        {
            all.pressure = all.pressure.min(shared_pressure.max(1));
        }
        all
    }

    #[cfg(test)]
    pub(super) fn poll(
        &mut self,
        now: Instant,
        send: impl FnMut(OmniPeerId, Vec<u8>, Reliability, Admission) -> bool,
    ) -> Vec<Event> {
        self.poll_with_spacing(now, Duration::ZERO, send)
    }

    pub(super) fn poll_with_spacing(
        &mut self,
        now: Instant,
        motion_floor: Duration,
        mut send: impl FnMut(OmniPeerId, Vec<u8>, Reliability, Admission) -> bool,
    ) -> Vec<Event> {
        let mut events = Vec::new();
        let mut control = |id, frame, rel, age| {
            send(id, frame, rel, Admission { age, ..Default::default() })
        };
        if self.members.evicted || self.poll_rebind(now, &mut control) {
            return events;
        }
        self.publish_membership(now, &mut control);
        // A guest shares its uplink to the host across all destinations.
        // On the next active poll, start just after the first admission.
        // Two BTreeMap ranges avoid allocating a list or reordering any
        // destination's reliable history. Hosts have independent paths.
        let rotate = !self.is_host && self.peers.len() > 1;
        let mut first = None;
        let mut visit = |(&raw, stream): (&u64, &mut Stream)| {
            let id = OmniPeerId(raw);
            if !self.members.may_connect(id, self.host, self.is_host) {
                return;
            }
            if let Some(reason) = stream.fault
                && !stream.notified
            {
                stream.notified = true;
                warn!("Reliable session with {id} needs recovery ({reason:?})");
                events.push(Event::Failed(id, reason));
            }
            if !stream.pending.is_empty()
                && stream.pending.report_due(now)
                && stream.pending.oldest_age(now) >= Duration::from_secs(2)
            {
                warn!(
                    "Backlog for {id}, {} bytes, oldest {:?}, in flight {}/{}B, without ACK progress {:?}, last receive {:?}, retry {:?}, {}",
                    stream.reliable_bytes(),
                    stream.pending.oldest_age(now),
                    stream.flight.len(),
                    stream.flight_bytes,
                    now.saturating_duration_since(stream.last_progress),
                    now.saturating_duration_since(stream.last_receive),
                    stream.retry_after,
                    stream.pending.traffic_report()
                );
            }
            let before = stream.tx_live;
            let mut admitted = false;
            let mut contention = stream.contention;
            stream.poll(
                self.local,
                self.run,
                now,
                motion_floor,
                |frame, reliability, age| {
                    let sent = send(id, frame, reliability, contention.wait(now, age));
                    contention.note(now, reliability == Reliability::Reliable, sent);
                    admitted |= sent && reliability == Reliability::Unreliable;
                    sent
                },
            );
            stream.contention = contention;
            if rotate && first.is_none() && admitted && before != stream.tx_live {
                first = Some(raw);
            }
        };
        if rotate && let Some(id) = self.last_served {
            use std::ops::Bound::{Excluded, Unbounded};
            self.peers
                .range_mut((Excluded(id), Unbounded))
                .for_each(&mut visit);
            self.peers.range_mut(..=id).for_each(visit);
        } else {
            self.peers.iter_mut().for_each(visit);
        }
        if first.is_some() {
            self.last_served = first;
        }
        events
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
