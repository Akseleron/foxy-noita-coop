//! NG+ retains players, wallet state and the ordered run transcript. Only
//! the local engine can commit a map change. A marker from one peer never
//! resets the map or proves that a different stream has crossed the boundary.
use super::{Fault, Header, Instant, Kind, NetMsg, OmniPeerId, Session, Stream, protocol};

#[derive(Default)]
pub(super) struct Cursor {
    sent: u16,
    received: u16,
    first_live: u64,
    pub(super) held: bool,
}

impl Cursor {
    pub(super) fn ahead(&self) -> bool {
        self.received > self.sent
    }

    pub(super) fn admit(&mut self, kind: Kind, messages: &[NetMsg]) -> Result<(), Fault> {
        if let [
            NetMsg::Biome {
                generation,
                next_live,
            },
        ] = messages
        {
            if kind != Kind::Reliable
                || *generation <= self.received
                || (self.received != 0 && *generation != self.received.saturating_add(1))
                || *next_live == 0
                || *next_live < self.first_live
            {
                return Err(Fault::History);
            }
            self.received = *generation;
            self.first_live = *next_live;
        } else if messages.len() > 1 && messages.iter().any(|m| matches!(m, NetMsg::Biome { .. })) {
            return Err(Fault::Malformed);
        }
        Ok(())
    }

    // The ordered marker carries the first live sequence of this map.
    // Filter older datagrams before they can touch liveness or replay state.
    pub(super) fn predates_map(&self, header: Header) -> bool {
        header.kind == Kind::Realtime && header.sequence < self.first_live
    }

    pub(super) fn accepts(&self, local: u16, msg: &NetMsg) -> bool {
        if matches!(msg, NetMsg::Biome { .. }) {
            return false;
        }
        local == self.received || !msg.refers_to_biome()
    }
}

impl Stream {
    pub(super) fn announce_biome(&mut self, generation: u16, now: Instant) {
        if self.biome.sent >= generation {
            return;
        }
        // Unsent live datagrams must not acquire a post-transition sequence.
        self.old_live += self.live.len() as u64;
        self.live.clear();
        self.live_bytes = 0;
        self.hints = Default::default();
        let msg = NetMsg::Biome {
            generation,
            next_live: self.tx_live,
        };
        self.queue(protocol::encode(&msg), msg.traffic_kind(), true, now);
        self.biome.sent = generation;
        if !self.biome.ahead() && std::mem::take(&mut self.biome.held) {
            self.gap = true;
            self.ack_dirty = true;
            self.next_ack = now;
        }
    }
}

impl Session {
    /// A guest can miss an ending while its local game is closed and the
    /// lobby remains up. Only the host's ordered marker advances this check.
    pub(in crate::net) fn expected_biome(&self, offered: u16) -> u16 {
        let marker = self.peers.get(&self.host.0).map_or(0, |s| s.biome.received);
        self.generation.max(offered).max(marker)
    }

    pub(in crate::net) fn announce_biome(&mut self, id: OmniPeerId, now: Instant) {
        if let Some(stream) = self.peers.get_mut(&id.0) {
            stream.announce_biome(self.generation, now);
        }
    }

    pub(in crate::net) fn generation(&self) -> u16 {
        self.generation
    }

    pub(in crate::net) fn enter_biome(&mut self, generation: u16, now: Instant) {
        if generation <= self.generation {
            return;
        }
        self.generation = generation;
        for stream in self
            .peers
            .values_mut()
            .filter(|s| s.announced || !s.pending.is_empty())
        {
            stream.announce_biome(generation, now);
        }
    }
}
