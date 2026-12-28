//! An SDK lobby is a transport discovery mechanism. Only the current host can
//! admit direct guest-to-guest streams. Roster revisions are independent of
//! gameplay sequence numbers so a full gameplay queue cannot postpone a kick.
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Membership {
    pub(super) evicted: bool,
    pub(super) dirty: bool,
    revision: u64,
    allowed: BTreeMap<u64, u64>,
    encoded: Vec<u8>,
    closed: Option<BTreeSet<u64>>,
    bans: BTreeSet<u64>,
    kicks: BTreeSet<u64>,
    denied: BTreeMap<u64, Denial>,
    reply: bool,
}

struct Denial {
    target: u64,
    due: Instant,
}

impl Membership {
    fn excluded(&self, id: u64) -> bool {
        self.kicks.contains(&id)
            || self.bans.contains(&id)
            || self
                .closed
                .as_ref()
                .is_some_and(|peers| !peers.contains(&id))
    }

    pub(super) fn departed(&mut self, id: u64) {
        self.kicks.remove(&id);
        self.denied.remove(&id);
        // A real departure ends a seat. Involuntary disconnects take the
        // suspension path and retain their seat and transcript.
        if let Some(allowed) = &mut self.closed {
            allowed.remove(&id);
        }
        self.dirty = true;
    }

    pub(super) fn reset_run(&mut self, host: bool) {
        self.reply = false;
        if host {
            self.dirty = true;
        } else {
            // Keep the previous roster only for comparison, never as new-run authority.
            self.revision = 0;
        }
    }

    fn remove(&mut self, id: u64, target: u64, now: Instant) {
        self.dirty = true;
        self.denied.entry(id).or_insert(Denial { target, due: now });
    }

    pub(super) fn blocked(&mut self, id: u64, now: Instant) -> bool {
        if self.excluded(id) {
            self.remove(id, 0, now);
            true
        } else {
            false
        }
    }

    pub(super) fn denied_frame(&mut self, id: u64, bytes: &[u8], now: Instant) -> bool {
        let Some(denied) = self.denied.get_mut(&id) else {
            return false;
        };
        if let Ok((h, _)) = Header::parse(bytes)
            && h.kind == Kind::Hello
            && h.sender != denied.target
        {
            denied.target = h.sender;
            denied.due = now;
        }
        true
    }

    fn update(&mut self, peers: &mut BTreeMap<u64, Stream>, now: Instant) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let allowed: BTreeMap<_, _> = peers
            .iter()
            .filter(|(_, s)| s.announced && s.remote != 0)
            .map(|(&id, s)| (id, s.remote))
            .collect();
        if allowed == self.allowed {
            return;
        }
        self.allowed = allowed;
        // Even a single guest must know when the initial host roster
        // has arrived before admitting its local game socket.
        self.revision = self
            .revision
            .checked_add(1)
            .expect("exhausted roster revisions");
        self.encoded.clear();
        for (&id, &nonce) in &self.allowed {
            self.encoded.extend_from_slice(&id.to_le_bytes());
            self.encoded.extend_from_slice(&nonce.to_le_bytes());
        }
        for stream in peers.values_mut() {
            stream.roster_due = now;
        }
    }

    fn install(
        &mut self,
        host: OmniPeerId,
        local: u64,
        revision: u64,
        bytes: &[u8],
        peers: &mut BTreeMap<u64, Stream>,
        now: Instant,
    ) -> Vec<Event> {
        if revision <= self.revision {
            self.reply = true;
            return Vec::new();
        }
        let mut allowed = BTreeMap::new();
        for pair in bytes.chunks_exact(16) {
            let id = u64::from_le_bytes(pair[..8].try_into().unwrap());
            let nonce = u64::from_le_bytes(pair[8..].try_into().unwrap());
            if id == host.0 || nonce == 0 || allowed.insert(id, nonce).is_some() {
                return Vec::new();
            }
        }
        if !allowed.values().any(|&nonce| nonce == local) {
            return Vec::new();
        }
        let mut events = Vec::new();
        for (&id, s) in peers.iter_mut() {
            if id == host.0 || allowed.get(&id) == self.allowed.get(&id) {
                continue;
            }
            if s.announced {
                events.push(Event::Withdrawn(OmniPeerId(id)));
            }
            let (suspended, placeholder) = (s.suspended, s.placeholder);
            *s = Stream::new(now);
            s.suspended = suspended;
            s.placeholder = placeholder;
        }
        // Approval can arrive before transport discovery. Keep reliable
        // actions for that exact instance until the direct link is ready.
        // Never start discovery or transmit based only on a roster entry.
        peers.retain(|&id, s| !s.placeholder || allowed.contains_key(&id));
        for (&id, &nonce) in &allowed {
            if nonce != local && peers.len() < MAX_PEERS {
                peers.entry(id).or_insert_with(|| {
                    let mut waiting = Stream::new(now);
                    waiting.suspended = true;
                    waiting.placeholder = true;
                    waiting
                });
            }
        }
        self.revision = revision;
        self.allowed = allowed;
        self.reply = true;
        events
    }

    pub(super) fn confirmed(&self) -> bool {
        !self.evicted && self.revision > 0
    }

    pub(super) fn permits(
        &self,
        id: OmniPeerId,
        host: OmniPeerId,
        local_host: bool,
        sender: u64,
    ) -> bool {
        local_host || id == host || (self.revision > 0 && self.allowed.get(&id.0) == Some(&sender))
    }

    pub(super) fn may_connect(&self, id: OmniPeerId, host: OmniPeerId, local_host: bool) -> bool {
        local_host || id == host || (self.revision > 0 && self.allowed.contains_key(&id.0))
    }
}

impl Session {
    /// Returns newly excluded transport IDs, once. A kick ends on definitive
    /// leave. Bans last until the host explicitly removes their identity.
    pub(in crate::net) fn moderate(
        &mut self,
        kicks: &[OmniPeerId],
        bans: &[OmniPeerId],
        closed: bool,
        now: Instant,
    ) -> Vec<(OmniPeerId, bool)> {
        if !self.is_host {
            return Vec::new();
        }
        let m = &mut self.members;
        if !closed {
            m.closed = None;
        } else if m.closed.is_none() {
            m.closed = Some(
                self.peers
                    .iter()
                    .filter(|(_, s)| s.announced || s.last_rebind.is_some())
                    .map(|(&id, _)| id)
                    .collect(),
            );
        }
        m.bans = bans
            .iter()
            .filter(|&&id| id != self.host)
            .map(|p| p.0)
            .collect();
        m.kicks
            .extend(kicks.iter().filter(|&&id| id != self.host).map(|p| p.0));
        if !m.denied.is_empty() {
            let restored: Vec<_> = m
                .denied
                .keys()
                .copied()
                .filter(|&id| !m.excluded(id))
                .collect();
            for id in restored {
                m.denied.remove(&id);
                if self.peers.len() < MAX_PEERS {
                    self.peers.insert(id, Stream::new(now));
                }
            }
        }
        if m.closed.is_none() && m.kicks.is_empty() && m.bans.is_empty() {
            return Vec::new();
        }
        let revoked: Vec<_> = self
            .peers
            .keys()
            .copied()
            .filter(|&id| m.excluded(id))
            .collect();
        revoked
            .into_iter()
            .map(|id| {
                let stream = self.peers.remove(&id).unwrap();
                m.remove(id, stream.remote, now);
                (OmniPeerId(id), stream.announced)
            })
            .collect()
    }

    pub(super) fn membership_frame(
        &mut self,
        id: OmniPeerId,
        h: Header,
        body: &[u8],
        now: Instant,
    ) -> Vec<Event> {
        let mut events = Vec::new();
        let Some(s) = self.peers.get_mut(&id.0) else {
            return events;
        };
        if h.kind == Kind::Removed {
            // A banned member may be refused during its very first Hello.
            if !self.is_host
                && id == self.host
                && (self.run.session == 0
                    || (h.run.session == self.run.session && h.run.epoch >= self.run.epoch))
                && (s.remote == 0 || h.sender == s.remote)
            {
                self.members.evicted = true;
                events.push(Event::Removed);
            }
            return events;
        }
        if !s.ready || s.remote != h.sender || h.run != self.run || s.fault.is_some() {
            return events;
        }
        match h.kind {
            Kind::Roster if !self.is_host && id == self.host => {
                events = self.members.install(
                    self.host,
                    self.local,
                    h.sequence,
                    body,
                    &mut self.peers,
                    now,
                );
            }
            Kind::RosterAck if self.is_host && h.sequence == self.members.revision => {
                s.roster_ack = h.sequence;
            }
            _ => {}
        }
        events
    }

    pub(super) fn publish_membership(
        &mut self,
        now: Instant,
        send: &mut impl FnMut(OmniPeerId, Vec<u8>, Reliability, Duration) -> bool,
    ) {
        let m = &mut self.members;
        if self.is_host {
            m.update(&mut self.peers, now);
            for (&id, denied) in &mut m.denied {
                if denied.target != 0 && now >= denied.due {
                    let h = Header {
                        kind: Kind::Removed,
                        run: self.run,
                        features: SUPPORT,
                        sender: self.local,
                        target: denied.target,
                        sequence: 0,
                        ack: 0,
                    };
                    // Do not wait behind the removed participant's reliable
                    // history. Refusal at the host is independent of receipt.
                    send(
                        OmniPeerId(id),
                        h.write(&[]),
                        Reliability::Unreliable,
                        Duration::ZERO,
                    );
                    denied.due = now + HEARTBEAT;
                }
            }
            if m.revision == 0 {
                return;
            }
            for (&id, s) in &mut self.peers {
                if !s.ready
                    || s.suspended
                    || s.fault.is_some()
                    || s.roster_ack == m.revision
                    || now < s.roster_due
                {
                    continue;
                }
                let h = s.header(self.local, self.run, Kind::Roster, m.revision);
                let ok = send(
                    OmniPeerId(id),
                    h.write(&m.encoded),
                    Reliability::Reliable,
                    Duration::ZERO,
                );
                s.roster_due = now
                    + if ok {
                        HEARTBEAT
                    } else {
                        Duration::from_millis(100)
                    };
            }
        } else if m.reply
            && let Some(s) = self.peers.get(&self.host.0)
            && s.ready
            && !s.suspended
            && m.revision > 0
        {
            let h = s.header(self.local, self.run, Kind::RosterAck, m.revision);
            m.reply = !send(
                self.host,
                h.write(&[]),
                Reliability::Unreliable,
                Duration::ZERO,
            );
        }
    }
}
