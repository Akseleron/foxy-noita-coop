//! Deterministic application/transport boundary tests, independent of Steam, sockets and sleep.
//! Time is simulated, all FEW5 and NetMsg bytes are produced by production codecs.
use super::world::map::{MapInbox, MapIndex};
use super::{
    decompress_bounded, flow,
    messages::NetMsg,
    omni::OmniPeerId,
    protocol,
    session::{Event, Session},
    world::world_model::{
        ChunkCoord, ChunkData,
        chunk::{Pixel, PixelFlags},
        encoding::PixelRun,
    },
};
use shared::{
    RemoteMessage,
    des::{EntityUpdate, Lid, RemoteDes},
};
use std::io::Write;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    time::{Duration, Instant},
};
use steamworks::SteamError;
use tangled::Reliability;

mod motion;
mod return_boundary;
mod steam_bulk;

const HOST: OmniPeerId = OmniPeerId(7);
const WARM: u32 = 8_000;
const AFTER: u32 = 12_000;
const TICK: u32 = 20;
const DRAIN_LIMIT: u32 = 360_000;
const SEED: u32 = 417005;

#[derive(Clone, Copy, Debug)]
struct Case {
    players: u32,
    kbps: u32,
    rtt: u32,
    loss: u32,
    outage: u32,
    replace: bool,
    bulk: bool,
}
impl Case {
    fn end(&self) -> u32 {
        WARM + self.outage * 1000
    }
    fn stop(&self) -> u32 {
        self.end() + AFTER
    }
    fn rate(&self) -> u32 {
        self.kbps * 125 / (self.players - 1)
    }
    fn offline(&self, ms: u32) -> bool {
        (WARM..self.end()).contains(&ms)
    }
    fn seed(&self) -> u32 {
        SEED ^ self.players.rotate_left(20)
            ^ self.kbps.rotate_left(16)
            ^ self.rtt.rotate_left(9)
            ^ self.loss.rotate_left(4)
            ^ self.outage
    }
}
struct Rng(u32);
impl Rng {
    fn next(&mut self, bound: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        ((u64::from(self.0) * u64::from(bound)) >> 32) as u32
    }
}

/// Test-only timings for one transport admission, independent of message content.
/// The age of a restored entity includes the pre-cut state held by its observer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Transit {
    // Cumulative attempts uniquely identify an admission on this link,
    // including retries and lost best-effort datagrams.
    attempt_id: u64,
    accepted: u32,
    bytes_ahead: u32,
    charged: u32,
    serialized: u32,
    network_due: u32,
    ordered_due: u32,
}

struct Pending {
    transit: Transit,
    wire: Vec<u8>,
    reliable: bool,
    cost: u32,
    extra_delay: u32,
    lost: bool,
}

struct Link {
    draws: Option<return_boundary::Draws>,
    p: Case,
    rng: Rng,
    queue: VecDeque<Pending>,
    scheduled: BTreeMap<u32, Vec<(bool, Vec<u8>, Transit)>>,
    pending: u32,
    credit: u32,
    last_reliable: u32,
    last_due: u32,
    wire_bytes: u64,
    attempts: u64,
    losses: u64,
    reorders: u64,
    best_effort_declined: u64,
    peak: u32,
}
impl Link {
    fn new(p: Case, seed: u32) -> Self {
        Self {
            p,
            rng: Rng(seed),
            draws: None,
            queue: Default::default(),
            scheduled: Default::default(),
            pending: 0,
            credit: 0,
            last_reliable: 0,
            last_due: 0,
            wire_bytes: 0,
            attempts: 0,
            losses: 0,
            reorders: 0,
            best_effort_declined: 0,
            peak: 0,
        }
    }

    fn send(&mut self, ms: u32, data: &[u8], reliable: bool) -> bool {
        if self.p.offline(ms)
            || self.pending + data.len() as u32 > 512 * 1024
            || (!reliable && self.pending > self.p.rate() / 5)
        {
            if !reliable {
                self.best_effort_declined += 1;
            }
            return false;
        }
        let initial = self.rng.0;
        let mut cost = 0;
        let mut extra_delay = 0;
        let lost = loop {
            self.attempts += 1;
            cost += data.len() as u32;
            if self.rng.next(100) >= self.p.loss {
                break false;
            }
            self.losses += 1;
            if !reliable {
                break true;
            }
            // Approximate SDK retransmission, charged against the same link.
            extra_delay += self.p.rtt;
        };
        if let Some(log) = &mut self.draws {
            log.observe(
                ms,
                data,
                reliable,
                (initial, self.rng.0),
                Some((cost / data.len() as u32, lost)),
            );
        }
        let transit = Transit {
            attempt_id: self.attempts,
            accepted: ms,
            bytes_ahead: self.pending,
            charged: cost,
            ..Transit::default()
        };
        self.pending += cost;
        self.peak = self.peak.max(self.pending);
        self.queue.push_back(Pending {
            transit,
            wire: data.to_vec(),
            reliable,
            cost,
            extra_delay,
            lost,
        });
        true
    }

    fn few(&mut self, ms: u32, wire: Vec<u8>, rel: Reliability, wait: flow::Admission) -> bool {
        let reliable = rel == Reliability::Reliable;
        if reliable
            && !flow::SendBudget::measured(
                self.p.rate() as i32,
                self.pending as i32,
                self.p.rtt as i32,
                wait,
            )
            .can_send(wire.len())
        {
            if ms >= self.p.end()
                && let Some(log) = &mut self.draws
            {
                log.denied(ms, &wire, self.rng.0, self.pending, wait);
            }
            return false;
        }
        self.send(ms, &wire, reliable)
    }

    fn tick(&mut self, ms: u32) -> Vec<Vec<u8>> {
        self.tick_stamped(ms)
            .into_iter()
            .map(|(wire, _)| wire)
            .collect()
    }

    fn tick_stamped(&mut self, ms: u32) -> Vec<(Vec<u8>, Transit)> {
        if self.p.offline(ms) {
            if ms == WARM && self.p.replace {
                // In the replacement profile, even a transport-admitted reliable
                // frame can have an unknown outcome at disconnect.
                self.queue.clear();
                self.scheduled.clear();
                self.pending = 0;
                self.last_reliable = 0;
            }
            return Vec::new();
        }
        self.credit += self.p.rate() * TICK;
        let mut bytes = self.credit / 1000;
        self.credit %= 1000;
        while bytes > 0 {
            let Some(frame) = self.queue.front_mut() else {
                break;
            };
            let n = bytes.min(frame.cost);
            frame.cost -= n;
            bytes -= n;
            self.pending -= n;
            self.wire_bytes += u64::from(n);
            if frame.cost != 0 {
                break;
            }
            let frame = self.queue.pop_front().unwrap();
            if frame.lost {
                continue;
            }
            let initial = self.rng.0;
            let rtt = self.p.rtt;
            let mut due = ms + rtt * 3 / 8 + self.rng.next(rtt / 4 + 1) + frame.extra_delay;
            if self.rng.next(100) < 8 {
                due += rtt / 2;
            }
            if let Some(log) = &mut self.draws {
                log.observe(ms, &frame.wire, frame.reliable, (initial, self.rng.0), None);
            }
            if due < self.last_due {
                self.reorders += 1;
            }
            self.last_due = due;
            let network_due = due;
            if frame.reliable {
                due = self.last_reliable.max(due);
                self.last_reliable = due;
            }
            self.scheduled.entry(due).or_default().push((
                frame.reliable,
                frame.wire,
                Transit {
                    serialized: ms,
                    network_due,
                    ordered_due: due,
                    ..frame.transit
                },
            ));
        }
        let mut ready = Vec::new();
        while self
            .scheduled
            .first_key_value()
            .is_some_and(|(t, _)| *t <= ms)
        {
            for (reliable, wire, transit) in self.scheduled.pop_first().unwrap().1 {
                // Late real-time packets are never carried through a blackout.
                if !reliable && self.p.outage > 0 && ms == self.p.end() {
                    continue;
                }
                ready.push((wire, transit));
            }
        }
        ready
    }

    fn reliable_pending(&self) -> bool {
        self.queue.iter().any(|f| f.reliable)
            || self.scheduled.values().any(|v| v.iter().any(|f| f.0))
    }
}

// Frozen original fields, timer, composition and admission logic. The parallel
// timestamp deque is observational only. v4.17 did not track each item's age.
#[allow(dead_code)]
mod original {
    use super::*;
    include!("../../../../tests/queue_v417.rs.inc");

    #[derive(Default)]
    pub(super) struct Stream {
        backlog: Option<SendBacklog>,
        stamps: VecDeque<u32>,
        // Original v4.17 moves a composed record to the back. Its first
        // constituent can therefore be older than the front of the FIFO.
        times: BTreeMap<u32, usize>,
        pub(super) failed: bool,
        pub(super) merged: u64,
    }
    #[test]
    fn composed_record_at_back_still_counts_towards_max_age() {
        let now = Instant::now();
        let mut s = Stream::default();
        s.backlog = Some(SendBacklog::new_typed(vec![1], "terrain_delta", now));
        s.stamps.extend([700, 300]);
        s.times.extend([(700, 1), (300, 1)]);
        s.backlog
            .as_mut()
            .unwrap()
            .push_typed(vec![2], "entity_kinematic");
        assert_eq!(s.depth(1000), (2, 2, 700));
    }

    impl Stream {
        pub(super) fn enqueue(&mut self, now: Instant, ms: u32, frame: &Input, link: &mut Link) {
            if self.failed {
                return;
            }
            if !frame.old_reliable {
                link.send(ms, &frame.wire, false);
                return;
            }
            if let Some(q) = &mut self.backlog {
                let merged = q.merged_messages;
                let old_len = q.messages.len();
                let index = q.kinds.iter().rposition(|k| *k == frame.kind);
                q.push_typed(frame.wire.clone(), frame.kind);
                if q.merged_messages > merged {
                    self.merged += 1;
                    let stamp = self.stamps.remove(index.unwrap()).unwrap();
                    self.stamps.push_back(stamp);
                } else if q.messages.len() > old_len {
                    self.stamps.push_back(ms);
                    *self.times.entry(ms).or_default() += 1;
                }
            } else if !SendBudget::new(link.p.rate() as i32, link.pending as i32)
                .can_send(frame.wire.len())
                || !link.send(ms, &frame.wire, true)
            {
                self.backlog = Some(SendBacklog::new_typed(frame.wire.clone(), frame.kind, now));
                self.stamps.push_back(ms);
                *self.times.entry(ms).or_default() += 1;
            }
        }
        pub(super) fn poll(&mut self, now: Instant, ms: u32, link: &mut Link) {
            if self.failed {
                return;
            }
            if let Some(q) = &mut self.backlog {
                let mut budget = SendBudget::new(link.p.rate() as i32, link.pending as i32);
                let state = q.drain(now, |wire| {
                    if !budget.can_send(wire.len()) || !link.send(ms, wire, true) {
                        return Err(SteamError::LimitExceeded);
                    }
                    budget.consume(wire.len());
                    let at = self.stamps.pop_front().unwrap();
                    let n = self.times.get_mut(&at).unwrap();
                    *n -= 1;
                    if *n == 0 {
                        self.times.remove(&at);
                    }
                    Ok(())
                });
                assert_eq!(q.messages.len(), self.stamps.len());
                match state {
                    BacklogState::Stuck => self.failed = true,
                    BacklogState::Drained => self.backlog = None,
                    BacklogState::Waiting => {}
                }
            }
        }
        pub(super) fn depth(&self, ms: u32) -> (usize, usize, u32) {
            self.backlog.as_ref().map_or((0, 0, 0), |q| {
                (
                    q.messages.len(),
                    q.bytes,
                    ms - self.times.first_key_value().map_or(ms, |(&t, _)| t),
                )
            })
        }
    }
}

struct Input {
    wire: Vec<u8>,
    kind: &'static str,
    old_reliable: bool,
    new_reliable: bool,
}
impl Input {
    fn new(msg: NetMsg) -> Self {
        Self {
            wire: protocol::encode(&msg),
            kind: msg.traffic_kind(),
            old_reliable: !matches!(msg, NetMsg::PlayerPosition(..)),
            new_reliable: !matches!(msg, NetMsg::PlayerPosition(..) | NetMsg::AudioData(..)),
        }
    }
}

struct Source {
    rng: Rng,
    actions: u32,
    last_position: u32,
    last_map: Vec<u8>,
}
impl Source {
    fn new() -> Self {
        Self {
            rng: Rng(SEED),
            actions: 0,
            last_position: 0,
            last_map: Vec::new(),
        }
    }
    fn inputs(&mut self, p: Case, ms: u32) -> Vec<Input> {
        let mut frames = Vec::new();
        if ms >= p.stop() {
            return frames;
        }
        // A replaceable DES kinematic snapshot, never a health or authority change.
        if ms % 100 == 0 {
            self.last_position = ms;
            let fields = vec![
                EntityUpdate::CurrentEntity(Lid(12)),
                EntityUpdate::SetPosition(ms as f32, 2.0),
                EntityUpdate::SetVelocity((ms % 311) as f32, 4.0),
            ];
            frames.push(Input::new(NetMsg::RemoteMsg(RemoteMessage::RemoteDes(
                RemoteDes::EntityUpdate(fields),
            ))));
        }
        // Non-mergeable action with a unique serial and source clock.
        if ms % 1000 == 0 || (WARM - 40..=WARM + 40).contains(&ms) {
            self.actions += 1;
            let data = [self.actions.to_le_bytes(), ms.to_le_bytes()].concat();
            frames.push(Input::new(NetMsg::ModRaw { data }));
        }
        if p.bulk {
            if ms % 2000 == 0 {
                let runs = (0..256)
                    .map(|_| PixelRun {
                        length: 64,
                        data: Pixel {
                            flags: PixelFlags::Normal,
                            material: self.rng.next(2000) as u16,
                        }
                        .to_compact(),
                    })
                    .collect();
                let msg = Input::new(NetMsg::MapData(
                    [(ChunkCoord(3, 6), ChunkData { runs })]
                        .into_iter()
                        .collect(),
                ));
                self.last_map = msg.wire.clone();
                frames.push(msg);
            }
            // One talker, a one second burst every four seconds, 20 ms frames.
            if ms % 4000 < 1000 {
                let voice: Vec<_> = (0..48).map(|_| self.rng.next(256) as u8).collect();
                frames.push(Input::new(NetMsg::AudioData(vec![voice], true, 3, 7, 1.0)));
            }
        }
        frames
    }
}

#[derive(Default)]
struct Observed {
    motion: motion::State,
    seen: std::collections::BTreeSet<u32>,
    duplicate: u32,
    inversions: u32,
    highest: u32,
    fresh: Option<u32>,
    last_position: u32,
    last_map: Vec<u8>,
    voice: u32,
    latencies: Vec<u32>,
    ages: Vec<u32>,
}
impl Observed {
    fn apply(&mut self, p: Case, ms: u32, message: NetMsg) {
        match message {
            NetMsg::PlayerFrame { data } => {
                self.motion.accept(&data, motion::NEW_CONTROLS, p.end(), ms);
            }
            NetMsg::ModRaw { data } if data.len() == motion::OLD_LEN => {
                self.motion.accept(&data, motion::OLD_CONTROLS, p.end(), ms);
            }
            NetMsg::ModRaw { data } => {
                let serial = u32::from_le_bytes(data[..4].try_into().unwrap());
                let sent = u32::from_le_bytes(data[4..].try_into().unwrap());
                if !self.seen.insert(serial) {
                    self.duplicate += 1;
                    return;
                }
                if serial < self.highest {
                    self.inversions += 1;
                }
                self.highest = self.highest.max(serial);
                self.latencies.push(ms - sent);
            }
            NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(v))) => {
                for field in v {
                    if let EntityUpdate::SetPosition(timestamp, _) = field {
                        let sent = timestamp as u32;
                        assert!(sent >= self.last_position);
                        self.last_position = sent;
                        if sent >= p.end() && self.fresh.is_none() {
                            self.fresh = Some(ms - p.end());
                        }
                    }
                }
            }
            NetMsg::MapData(_) => self.last_map = protocol::encode(&message),
            NetMsg::AudioData(..) => self.voice += 1,
            other => panic!("Unexpected test payload {other:?}"),
        }
    }
    fn complete(&self, source: &Source) -> bool {
        self.seen.len() == source.actions as usize
            && self.last_position == source.last_position
            && self.last_map == source.last_map
    }
}

struct Receiver {
    id: OmniPeerId,
    new: Session,
    old: original::Stream,
    forward: Link,
    back: Link,
    observed: Observed,
    inbox: MapInbox,
}
impl Receiver {
    fn new(p: Case, i: u32, now: Instant) -> Self {
        Self::seeded(p, i, now, p.seed())
    }

    fn seeded(p: Case, i: u32, now: Instant, seed: u32) -> Self {
        let id = OmniPeerId(100 + i as u64);
        let mut new = Session::new(HOST, false, id.0 + 500, 0);
        new.connected(HOST, now);
        let mut inbox = MapInbox::default();
        // Map materials are known when measurement starts, as is the lobby.
        inbox.colors([(1, 0xffffffff)].into_iter().collect());
        Self {
            id,
            new,
            old: Default::default(),
            forward: Link::new(p, seed ^ (i * 101)),
            back: Link::new(p, seed.rotate_left(8) ^ (i * 103)),
            observed: Default::default(),
            inbox,
        }
    }
    fn handle(&mut self, p: Case, now: Instant, ms: u32, frame: Vec<u8>) {
        for event in self.new.receive(HOST, &frame, now) {
            match event {
                Event::Message(HOST, NetMsg::MapWindow { view, tiles }) => {
                    self.inbox.receive(view, tiles)
                }
                Event::Message(HOST, msg) => self.observed.apply(p, ms, msg),
                Event::Connected(HOST) | Event::Resumed(HOST) => {}
                _ => panic!("Unexpected peer event {event:?}"),
            }
        }
    }
}

#[derive(Default, Debug, PartialEq)]
struct Report {
    draws: Vec<(u64, return_boundary::Draws, return_boundary::Draws)>,
    motion_first: Option<u32>,
    motion_applied: u32,
    motion_age: u32,
    motion_backwards: u32,
    motion_warm_peak: u32,
    motion_resumed_peak: Option<u32>,
    max_unsent_bytes: usize,
    max_unsent_age: u32,
    max_bytes: usize,
    max_count: usize,
    max_age: u32,
    max_transport_bytes: u32,
    action_p50: u32,
    action_p95: u32,
    action_p99: u32,
    age_p95: u32,
    first_fresh: Option<u32>,
    first_des: Vec<return_boundary::Arrival>,
    convergence: Option<u32>,
    drained: Option<u32>,
    expected: u32,
    missing: u32,
    duplicates: u32,
    inversions: u32,
    wire: u64,
    attempts: u64,
    losses: u64,
    reorder: u64,
    merged: u64,
    repeats: u64,
    declined: u64,
    voice: u32,
    failed: bool,
}

fn percentile(v: &[u32], pct: usize) -> u32 {
    if v.is_empty() {
        return u32::MAX;
    }
    v[(v.len() * pct).div_ceil(100) - 1]
}

fn simulate(p: Case, few: bool) -> Report {
    run(p, few, None)
}

fn run(p: Case, few: bool, controls: Option<&motion::Motion>) -> Report {
    run_seeded(p, few, controls, p.seed(), |_, _, _| {})
}

fn run_seeded(
    p: Case,
    few: bool,
    controls: Option<&motion::Motion>,
    link_seed: u32,
    position: impl FnMut(u32, u32, bool),
) -> Report {
    run_seeded_observed(p, few, controls, link_seed, false, position)
}

fn run_seeded_observed(
    p: Case,
    few: bool,
    controls: Option<&motion::Motion>,
    link_seed: u32,
    record_draws: bool,
    mut position: impl FnMut(u32, u32, bool),
) -> Report {
    let now = Instant::now();
    let mut source = Source::new();
    let mut map = MapIndex::default();
    let mut tiles = rustc_hash::FxHashMap::default();
    let mut host = Session::new(HOST, true, 42, 1234);
    let mut peers: Vec<_> = (0..p.players - 1)
        .map(|i| Receiver::seeded(p, i, now, link_seed))
        .collect();
    if few {
        for peer in &peers {
            host.connected(peer.id, now);
        }
        // Identical steady-state starting point. Establish FEW5 before measurement.
        for _ in 0..6 {
            assert!(
                host.poll(now, |id, wire, _, _| {
                    peers[id.0 as usize - 100].handle(p, now, 0, wire);
                    true
                })
                .is_empty()
            );
            for peer in &mut peers {
                assert!(
                    peer.new
                        .poll(now, |_, wire, _, _| {
                            for event in host.receive(peer.id, &wire, now) {
                                assert!(matches!(event, Event::Connected(_)));
                            }
                            true
                        })
                        .is_empty()
                );
            }
        }
    }
    if record_draws {
        assert!(few);
        for peer in &mut peers {
            let guest = peer.id.0 + 500;
            peer.forward.draws = Some(return_boundary::Draws::new(42, guest));
            peer.back.draws = Some(return_boundary::Draws::new(guest, 42));
        }
    }
    let mut r = Report::default();
    let mut last_time = now;
    let base = now + Duration::from_secs(1);
    for ms in (0..=p.stop() + DRAIN_LIMIT).step_by(TICK as usize) {
        let now = base + Duration::from_millis(ms as u64);
        last_time = now;
        if few && p.replace {
            if ms == WARM {
                host.pause();
                for peer in &mut peers {
                    peer.new.pause();
                }
            }
            if ms == p.end() {
                for peer in &mut peers {
                    host.connected(peer.id, now);
                    peer.new.connected(HOST, now);
                }
            }
        }
        // Use the simulator's own send rate and current queue, just as
        // Steam reports them every half second. Do not feed it future loss.
        if few && ms % 500 == 0 {
            let sample = |link: &Link| {
                Some(super::session::SteamPath {
                    rate: link.p.rate() as i32,
                    pending: link.pending as i32,
                    ping: link.p.rtt as i32,
                })
            };
            host.pace_steam(|id| sample(&peers[id.0 as usize - 100].forward));
            for peer in &mut peers {
                peer.new.pace_steam(|_| sample(&peer.back));
            }
        }
        for peer in &mut peers {
            for (frame, transit) in peer.forward.tick_stamped(ms) {
                if few {
                    let awaiting = ms >= p.end() && peer.observed.fresh.is_none();
                    peer.handle(p, now, ms, frame);
                    if awaiting && peer.observed.fresh.is_some() {
                        // The final fragment can release multiple records. Use the
                        // newest position applied by this call, as the sampler does.
                        r.first_des.push(return_boundary::Arrival {
                            seat: peer.id.0 - 100,
                            produced: peer.observed.last_position,
                            delivered: ms,
                            transit,
                        });
                    }
                } else {
                    peer.observed
                        .apply(p, ms, protocol::decode(&frame).unwrap());
                }
            }
            if few {
                for frame in peer.back.tick(ms) {
                    for event in host.receive(peer.id, &frame, now) {
                        match event {
                            Event::Message(id, NetMsg::MapCredit { view, count }) => {
                                map.grant(id, view, count)
                            }
                            Event::Resumed(_) => {}
                            _ => panic!("Unexpected reverse event {event:?}"),
                        }
                    }
                }
                if p.bulk {
                    // One visible UI draw per 20 ms. Run the same viewer credit
                    // and map revision logic used by the desktop proxy.
                    let (_, _, batch, _) = peer.inbox.take();
                    if !batch.is_empty() {
                        peer.observed.apply(p, ms, NetMsg::MapData(batch));
                    }
                    if peer.new.map_ready(HOST)
                        && let Some(request) = peer.inbox.credit()
                    {
                        peer.new.queue(
                            Some(HOST),
                            protocol::encode(&request),
                            request.traffic_kind(),
                            true,
                            now,
                        );
                    }
                }
                let events = peer
                    .new
                    .poll(now, |_, wire, rel, age| peer.back.few(ms, wire, rel, age));
                assert!(events.is_empty(), "{events:?}");
            } else {
                peer.old.poll(now, ms, &mut peer.forward);
            }
            if ms % 100 == 0 && !p.offline(ms) && ms < p.stop() {
                let age = ms - peer.observed.last_position;
                peer.observed.ages.push(age);
                position(ms, age, peer.observed.fresh.is_some());
                if controls.is_some() {
                    peer.observed.motion.record(ms);
                }
            }
        }
        let mut frames = source.inputs(p, ms);
        if ms < p.stop()
            && let Some(s) = controls.and_then(|m| m.sample(ms, few))
        {
            frames.push(s);
        }
        for frame in frames {
            if few {
                if frame.kind == "map" {
                    let NetMsg::MapData(data) = protocol::decode(&frame.wire).unwrap() else {
                        unreachable!()
                    };
                    for (coord, tile) in data {
                        map.changed(coord);
                        tiles.insert(coord, tile);
                    }
                } else {
                    host.queue(None, frame.wire, frame.kind, frame.new_reliable, now);
                }
            } else {
                for peer in &mut peers {
                    peer.old.enqueue(now, ms, &frame, &mut peer.forward);
                }
            }
        }
        let (count, bytes, age) = if few {
            if let Some((id, msg)) = map.remote(&tiles, |id| host.map_ready(id)) {
                host.queue(
                    Some(id),
                    protocol::encode(&msg),
                    msg.traffic_kind(),
                    true,
                    now,
                );
            }
            let failures = host.poll(now, |id, wire, rel, age| {
                peers[id.0 as usize - 100].forward.few(ms, wire, rel, age)
            });
            let x = host.stats(now);
            r.failed |= !failures.is_empty() || x.failed;
            r.max_unsent_bytes = r.max_unsent_bytes.max(x.unsent_bytes);
            r.max_unsent_age = r.max_unsent_age.max(x.unsent_age.as_millis() as u32);
            (x.count, x.bytes, x.age.as_millis() as u32)
        } else {
            let mut depth = (0, 0, 0u32);
            for peer in &peers {
                let (n, b, a) = peer.old.depth(ms);
                depth.0 += n;
                depth.1 += b;
                depth.2 = depth.2.max(a);
                r.failed |= peer.old.failed;
            }
            depth
        };
        if !few {
            r.max_unsent_bytes = r.max_unsent_bytes.max(bytes);
            r.max_unsent_age = r.max_unsent_age.max(age);
        }
        r.max_bytes = r.max_bytes.max(bytes);
        r.max_count = r.max_count.max(count);
        r.max_age = r.max_age.max(age);
        r.max_transport_bytes = r
            .max_transport_bytes
            .max(peers.iter().map(|x| x.forward.pending).sum());
        if r.failed {
            break;
        }
        if ms >= p.stop() {
            if r.convergence.is_none() && peers.iter().all(|peer| peer.observed.complete(&source)) {
                r.convergence = Some(ms - p.end());
            }
            if count == 0
                && (!few || r.convergence.is_some())
                && peers.iter().all(|peer| {
                    !peer.forward.reliable_pending()
                        && (!few
                            || (peer.new.stats(now).count == 0 && !peer.back.reliable_pending()))
                })
            {
                r.drained = Some(ms - p.stop());
                break;
            }
        }
    }
    let mut motion_ages = Vec::new();
    if controls.is_some() {
        r.motion_first = Some(0);
        r.motion_resumed_peak = Some(0);
    }
    let mut ages = Vec::new();
    let mut latencies = Vec::new();
    r.first_fresh = Some(0);
    if few {
        let s = host.stats(last_time);
        r.repeats = s.retransmits;
        r.merged = s.superseded;
    }
    for mut peer in peers {
        if record_draws {
            r.draws.push((
                peer.id.0 - 100,
                peer.forward.draws.take().unwrap(),
                peer.back.draws.take().unwrap(),
            ));
        }
        let mut obs = peer.observed;
        r.first_fresh = r.first_fresh.zip(obs.fresh).map(|(a, b)| a.max(b));
        r.expected += source.actions;
        r.missing += source.actions - obs.seen.len() as u32;
        r.duplicates += obs.duplicate;
        r.inversions += obs.inversions;
        r.voice += obs.voice;
        r.motion_first = r.motion_first.zip(obs.motion.first).map(|(a, b)| a.max(b));
        r.motion_warm_peak = r.motion_warm_peak.max(obs.motion.warm_peak);
        r.motion_resumed_peak = r
            .motion_resumed_peak
            .zip(obs.motion.resumed_peak)
            .map(|(a, b)| a.max(b));
        r.motion_applied += obs.motion.applied;
        r.motion_backwards += obs.motion.regressions;
        motion_ages.append(&mut obs.motion.ages);
        latencies.append(&mut obs.latencies);
        ages.append(&mut obs.ages);
        if !few {
            r.merged += peer.old.merged;
        }
        for link in [peer.forward, peer.back] {
            r.wire += link.wire_bytes;
            r.attempts += link.attempts;
            r.losses += link.losses;
            r.reorder += link.reorders;
            r.declined += link.best_effort_declined;
        }
    }
    if !motion_ages.is_empty() {
        motion_ages.sort_unstable();
        r.motion_age = percentile(&motion_ages, 95);
    }
    ages.sort_unstable();
    latencies.sort_unstable();
    r.age_p95 = percentile(&ages, 95);
    r.action_p50 = percentile(&latencies, 50);
    r.action_p95 = percentile(&latencies, 95);
    r.action_p99 = percentile(&latencies, 99);
    r
}

const SAMPLE: Case = Case {
    players: 4,
    kbps: 64,
    rtt: 200,
    loss: 5,
    outage: 5,
    replace: false,
    bulk: true,
};

#[test]
fn application_boundary_reliable_delivery_and_reproducibility() {
    for case in [
        SAMPLE,
        Case {
            replace: true,
            ..SAMPLE
        },
    ] {
        let baseline = simulate(case, false);
        let rebuilt = simulate(case, true);
        assert!(baseline.losses > 0 && baseline.reorder > 0);
        if !case.replace {
            assert_eq!(baseline.missing, 0);
        }
        assert_eq!(rebuilt, simulate(case, true));
        assert_eq!(rebuilt.missing + rebuilt.inversions + rebuilt.duplicates, 0);
        assert!(
            !rebuilt.failed && rebuilt.convergence.is_some(),
            "{rebuilt:?}"
        );
        assert!(rebuilt.first_fresh.is_some());
    }
}

fn optional(v: Option<u32>) -> String {
    v.map_or_else(|| "NA".into(), |x| x.to_string())
}
#[test]
#[ignore = "explicit deterministic network benchmark, use tools/network-bench.py"]
fn matrix() {
    let path = std::env::var("FOXY_BENCH_CSV").unwrap();
    let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    writeln!(out,"build,profile,players,kbps,rtt_ms,loss_pct,outage_s,seed,age_p95_ms,critical_p50_ms,critical_p95_ms,critical_p99_ms,max_count,max_bytes,max_age_ms,max_transport_bytes,fresh_ms,converged_ms,drain_ms,expected,missing,duplicates,inversions,wire_bytes,attempts,losses,reorder,merged,repeated,declined,voice,failed,max_unsent_bytes,max_unsent_age_ms").unwrap();
    let few = match std::env::var("FOXY_BENCH_BUILD").as_deref() {
        Ok("few5") => true,
        Ok("v417") => false,
        _ => panic!(),
    };
    let build = if few { "few5" } else { "v417" };
    let mut cases = Vec::new();
    if std::env::var_os("FOXY_FULL_MATRIX").is_some() {
        for players in [2, 4, 8] {
            for kbps in [32, 64, 128, 256] {
                for rtt in [50, 200, 500] {
                    for loss in [1, 5, 15] {
                        for outage in [1, 5, 30, 120] {
                            cases.push(Case {
                                players,
                                kbps,
                                rtt,
                                loss,
                                outage,
                                ..SAMPLE
                            });
                        }
                    }
                }
            }
        }
    } else {
        cases.extend([
            Case {
                players: 2,
                kbps: 256,
                rtt: 50,
                loss: 1,
                outage: 1,
                ..SAMPLE
            },
            SAMPLE,
            Case {
                players: 8,
                kbps: 32,
                rtt: 500,
                loss: 15,
                outage: 120,
                ..SAMPLE
            },
        ]);
    }
    for p in [
        SAMPLE,
        Case {
            players: 8,
            kbps: 32,
            rtt: 500,
            loss: 15,
            outage: 120,
            ..SAMPLE
        },
    ] {
        cases.push(Case { replace: true, ..p });
        cases.push(Case { bulk: false, ..p });
        cases.push(Case { outage: 0, ..p });
    }
    for p in cases {
        let r = simulate(p, few);
        let profile = if p.replace {
            "replace"
        } else if !p.bulk {
            "state"
        } else if p.outage == 0 {
            "continuous"
        } else {
            "mixed"
        };
        writeln!(out,"{build},{profile},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            p.players,p.kbps,p.rtt,p.loss,p.outage,p.seed(),
            r.age_p95,r.action_p50,r.action_p95,r.action_p99,r.max_count,r.max_bytes,r.max_age,r.max_transport_bytes,
            optional(r.first_fresh),optional(r.convergence),optional(r.drained),r.expected,r.missing,r.duplicates,r.inversions,
            r.wire,r.attempts,r.losses,r.reorder,r.merged,r.repeats,r.declined,r.voice,u8::from(r.failed),r.max_unsent_bytes,r.max_unsent_age).unwrap();
        out.flush().unwrap();
    }
}
