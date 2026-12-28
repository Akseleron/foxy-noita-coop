//! Host-serialized terrain ownership. One pending return per chunk. FEW5
//! binds each operation to its sender within the lobby and fences the run.
//! No ordering between an owner's stream and the host's stream is assumed.
use super::{
    ChunkCoord, ChunkData, ChunkState, Destination, OmniPeerId, WorldManager, WorldNetMessage as W,
};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Clone, Copy, Debug)]
struct Return {
    ticket: u64,
    from: OmniPeerId,
    target: Option<(OmniPeerId, u8)>,
}

#[derive(Default)]
pub(super) struct Handoffs {
    next: u64,
    returning: FxHashMap<ChunkCoord, Return>,
}

impl Handoffs {
    pub(super) fn remove_peer(&mut self, peer: OmniPeerId) {
        self.returning.retain(|_, r| {
            if r.target.is_some_and(|(next, _)| next == peer) {
                r.target = None;
            }
            r.from != peer
        });
    }

    pub(super) fn reset(&mut self) {
        // Keep monotonically increasing tickets across local model resets.
        self.returning.clear();
    }

    pub(super) fn cancel(&mut self, chunk: ChunkCoord, source: OmniPeerId) {
        if let Some(r) = self.returning.get_mut(&chunk)
            && r.target.is_some_and(|(p, _)| p == source)
        {
            r.target = None;
        }
    }

    pub(super) fn returning(&self, chunk: ChunkCoord) -> Option<u64> {
        self.returning.get(&chunk).map(|p| p.ticket)
    }
}

impl WorldManager {
    pub(super) fn begin_handoff(
        &mut self,
        chunk: ChunkCoord,
        from: OmniPeerId,
        to: OmniPeerId,
        priority: u8,
    ) {
        debug_assert!(self.is_host && from != to);
        self.checks.forget(chunk);
        self.handoffs.next = self
            .handoffs
            .next
            .checked_add(1)
            .expect("exhausted handoff IDs");
        let ticket = self.handoffs.next;
        self.handoffs.returning.insert(
            chunk,
            Return {
                ticket,
                from,
                target: Some((to, priority)),
            },
        );
        // Keep the old authority in the map until the matching return. Host
        // loopback is synchronous, so all state must already be installed.
        self.emit_msg(Destination::Peer(from), W::RequestReturn { chunk, ticket });
    }

    pub(super) fn requesting_during_handoff(
        &mut self,
        chunk: ChunkCoord,
        peer: OmniPeerId,
        priority: u8,
    ) -> bool {
        let Some(pending) = self.handoffs.returning.get_mut(&chunk) else {
            return false;
        };
        match pending.target {
            None => pending.target = Some((peer, priority)),
            Some((target, _)) if peer == target => pending.target = Some((peer, priority)),
            Some((target, _)) => {
                // A third claimant must listen and wait for an initial snapshot.
                // If this races GotAuthority, UnloadChunk initiates a host requery.
                self.emit_msg(
                    Destination::Peer(peer),
                    W::AuthorityAlreadyTaken {
                        chunk,
                        authority: target,
                    },
                );
            }
        }
        true
    }

    pub(super) fn return_chunk(&mut self, chunk: ChunkCoord, ticket: u64) {
        let (chunk_data, listeners) =
            if let Some(ChunkState::Authority { listeners, .. }) = self.chunk_state.get(&chunk) {
                let result = (self.outbound_model.get_chunk_data(chunk), listeners.clone());
                self.chunk_state.insert(chunk, ChunkState::UnloadPending);
                result
            } else {
                (None, FxHashSet::default())
            };
        self.emit_msg(
            Destination::Host,
            W::ReturnChunk {
                chunk,
                ticket,
                chunk_data,
                listeners,
            },
        );
    }

    pub(super) fn finish_handoff(
        &mut self,
        source: OmniPeerId,
        chunk: ChunkCoord,
        ticket: u64,
        data: Option<ChunkData>,
        listeners: Option<FxHashSet<OmniPeerId>>,
    ) {
        let Some(pending) = self.handoffs.returning.get(&chunk).copied() else {
            return;
        };
        if !self.is_host
            || source != pending.from
            || ticket != pending.ticket
            || !self.owns(chunk, source)
        {
            return;
        }
        self.handoffs.returning.remove(&chunk);
        self.authority_map.remove(&chunk);
        if let Some(snapshot) = data {
            self.map.changed(chunk);
            self.chunk_storage.insert(chunk, snapshot);
        }
        let Some((new, priority)) = pending
            .target
            .filter(|_| self.chunk_storage.contains_key(&chunk))
        else {
            // No verified baseline, or target already left the area. Start a
            // fresh authority query on demand, never synthesize default pixels.
            self.emit_msg(
                Destination::Broadcast,
                W::ListenAuthorityRelinquished { chunk },
            );
            return;
        };
        self.emit_got_authority(chunk, new, priority);
        let notice = W::OwnerChanged {
            chunk,
            previous: source,
            owner: new,
        };
        if let Some(listeners) = listeners {
            // Listeners pull a fresh, complete snapshot. A delta sent before
            // this notice is never sufficient to establish the new baseline.
            for listener in listeners {
                if listener != source && listener != new {
                    self.emit_msg(Destination::Peer(listener), notice.clone());
                }
            }
        } else {
            // The previous owner relinquished voluntarily before seeing the
            // request. That packet does not contain its list of listeners.
            self.emit_msg(Destination::Broadcast, notice);
        }
    }

    pub(super) fn owns(&self, chunk: ChunkCoord, source: OmniPeerId) -> bool {
        self.authority_map
            .get(&chunk)
            .is_some_and(|(owner, _)| *owner == source)
    }

    pub(super) fn owner_changed(
        &mut self,
        chunk: ChunkCoord,
        previous: OmniPeerId,
        owner: OmniPeerId,
    ) {
        if owner == self.my_peer_id || owner == previous {
            return;
        }
        let priority = match self.chunk_state.get(&chunk) {
            Some(ChunkState::Listening {
                authority,
                priority,
            }) if *authority == previous => *priority,
            Some(ChunkState::WantToGetAuth {
                authority,
                my_priority,
                ..
            }) if *authority == previous => *my_priority,
            Some(ChunkState::WaitingForAuthority) => {
                let Some((expected, retry)) = self.pending_listen_snapshots.get(&chunk) else {
                    return;
                };
                if *expected != previous {
                    return;
                }
                retry.priority
            }
            _ => return,
        };
        self.pending_listen_snapshots.remove(&chunk);
        self.checks.forget(chunk);
        self.last_request_priority.insert(chunk, priority);
        self.chunk_state
            .insert(chunk, ChunkState::WaitingForAuthority);
        self.handle_msg(
            self.my_peer_id,
            W::AuthorityAlreadyTaken {
                chunk,
                authority: owner,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bookkeeping::save_state::SaveState,
        net::{messages::NetMsg, protocol, world::world_model::ChunkDelta},
    };

    const HOST: OmniPeerId = OmniPeerId(11);
    const A: OmniPeerId = OmniPeerId(22);
    const B: OmniPeerId = OmniPeerId(33);
    const C: OmniPeerId = OmniPeerId(44);
    const CELL: ChunkCoord = ChunkCoord(-1, 2);

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!(
                "ew-owner-{}-{}",
                std::process::id(),
                rand::random::<u64>()
            )))
        }
        fn world(&self, id: OmniPeerId) -> WorldManager {
            WorldManager::new(id == HOST, id, SaveState::new(self.0.join(id.to_string())))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn via(src: OmniPeerId, world: &mut WorldManager, msg: W) {
        let wire = protocol::encode(&NetMsg::WorldMessage(msg));
        let parsed = protocol::decode(&wire).unwrap();
        assert!(parsed.allowed_route(src, HOST, world.my_peer_id));
        let NetMsg::WorldMessage(decoded) = parsed else {
            unreachable!()
        };
        world.handle_msg(src, decoded);
    }

    fn request() -> W {
        W::RequestAuthority {
            chunk: CELL,
            priority: 1,
            can_wait: false,
        }
    }
    fn update(mat: u16) -> W {
        W::UpdateStorage {
            chunk: CELL,
            chunk_data: Some(ChunkData::new(mat)),
            priority: None,
            world_num: 0,
        }
    }
    fn release(data: Option<ChunkData>) -> W {
        W::RelinquishAuthority {
            chunk: CELL,
            chunk_data: data,
            world_num: 0,
        }
    }
    fn reply(ticket: u64, material: u16) -> W {
        W::ReturnChunk {
            chunk: CELL,
            ticket,
            chunk_data: Some(ChunkData::new(material)),
            listeners: Default::default(),
        }
    }
    fn material(data: &ChunkData, mat: u16) {
        assert_eq!(bitcode::encode(data), bitcode::encode(&ChunkData::new(mat)));
    }
    fn start(host: &mut WorldManager) -> u64 {
        host.authority_map.insert(CELL, (A, 7));
        via(A, host, update(4));
        via(B, host, request());
        assert!(host.owns(CELL, A));
        host.handoffs.returning(CELL).unwrap()
    }

    #[test]
    fn four_peers_transfer_only_after_a_matching_fresh_response() {
        let f = Fixture::new();
        let (mut host, mut a, mut b, mut listener) =
            (f.world(HOST), f.world(A), f.world(B), f.world(C));
        let mut state = ChunkState::authority(7);
        let ChunkState::Authority { listeners, .. } = &mut state else {
            unreachable!()
        };
        listeners.extend([B, C]);
        a.chunk_state.insert(CELL, state);
        a.outbound_model.apply_chunk_data(CELL, &ChunkData::new(8));
        b.chunk_state.insert(CELL, ChunkState::WaitingForAuthority);
        listener.chunk_state.insert(
            CELL,
            ChunkState::Listening {
                authority: A,
                priority: 7,
            },
        );
        listener
            .inbound_model
            .apply_chunk_data(CELL, &ChunkData::new(4));
        let ticket = start(&mut host);
        via(C, &mut host, reply(ticket, 66));
        via(A, &mut host, reply(ticket + 1, 67));
        via(B, &mut host, update(68));
        via(B, &mut host, request());
        assert!(host.owns(CELL, A));
        material(&host.chunk_storage[&CELL], 4);
        let mut requests = host.get_emitted_msgs();
        assert_eq!(requests.len(), 1);
        let m = requests.pop().unwrap();
        assert_eq!(m.dst, Destination::Peer(A));
        via(HOST, &mut a, m.msg);
        assert!(matches!(a.chunk_state[&CELL], ChunkState::UnloadPending));
        let m = a.get_emitted_msgs().pop().unwrap();
        assert_eq!(m.dst, Destination::Host);
        via(A, &mut host, m.msg);
        assert!(host.owns(CELL, B));
        assert!(host.handoffs.returning(CELL).is_none());
        material(&host.chunk_storage[&CELL], 8);
        let mut emitted = host.get_emitted_msgs();
        assert_eq!(emitted.len(), 2);
        let notice = emitted.pop().unwrap();
        assert_eq!(notice.dst, Destination::Peer(C));
        let grant = emitted.pop().unwrap();
        assert_eq!(grant.dst, Destination::Peer(B));
        via(HOST, &mut listener, notice.msg);
        assert!(matches!(
            listener.chunk_state[&CELL],
            ChunkState::WaitingForAuthority
        ));
        // A late delta from A and an early one from B cannot stand in for the snapshot.
        for src in [A, B] {
            via(
                src,
                &mut listener,
                W::ListenUpdate {
                    delta: ChunkDelta::sparse_fixture(CELL, 1, 77),
                    priority: 1,
                    take_auth: true,
                },
            );
        }
        material(&listener.inbound_model.get_chunk_data(CELL).unwrap(), 4);
        via(HOST, &mut b, grant.msg);
        material(&b.outbound_model.get_chunk_data(CELL).unwrap(), 8);
        let ask = listener.get_emitted_msgs().pop().unwrap();
        assert_eq!(ask.dst, Destination::Peer(B));
        via(C, &mut b, ask.msg);
        via(B, &mut listener, b.get_emitted_msgs().pop().unwrap().msg);
        material(&listener.inbound_model.get_chunk_data(CELL).unwrap(), 8);
        via(B, &mut host, update(9));
        via(A, &mut host, update(10));
        via(A, &mut host, reply(ticket, 11));
        via(A, &mut host, release(Some(ChunkData::new(12))));
        assert!(host.owns(CELL, B));
        material(&host.chunk_storage[&CELL], 9);
        assert!(host.get_emitted_msgs().is_empty());
    }

    #[test]
    fn failed_and_racing_handoffs_release_only_the_matching_owner() {
        let f = Fixture::new();
        let mut host = f.world(HOST);
        let ticket = start(&mut host);
        via(B, &mut host, release(None));
        via(A, &mut host, reply(ticket, 5));
        assert!(!host.authority_map.contains_key(&CELL));
        via(A, &mut host, update(55));
        via(A, &mut host, release(Some(ChunkData::new(55))));
        material(&host.chunk_storage[&CELL], 5);

        let next = start(&mut host);
        assert_ne!(ticket, next);
        via(A, &mut host, reply(ticket, 6));
        assert!(host.owns(CELL, A));
        via(A, &mut host, release(Some(ChunkData::new(7))));
        assert!(host.owns(CELL, B));
        via(A, &mut host, reply(next, 66));
        material(&host.chunk_storage[&CELL], 7);

        let gone = start(&mut host);
        host.handle_peer_left(B);
        via(A, &mut host, reply(gone, 8));
        material(&host.chunk_storage[&CELL], 8);
        assert!(host.authority_map.is_empty());

        let lost = start(&mut host);
        host.handle_peer_left(A);
        via(A, &mut host, reply(lost, 9));
        assert!(host.authority_map.is_empty());
        assert!(host.handoffs.returning(CELL).is_none());
        let stale = start(&mut host);
        host.reset();
        via(A, &mut host, reply(stale, 10));
        assert!(host.chunk_storage.is_empty());
        assert!(host.authority_map.is_empty());
    }

    #[test]
    fn local_host_may_be_the_old_or_new_owner() {
        let f = Fixture::new();
        let mut host = f.world(HOST);
        host.authority_map.insert(CELL, (HOST, 7));
        host.chunk_state.insert(CELL, ChunkState::authority(7));
        host.outbound_model
            .apply_chunk_data(CELL, &ChunkData::new(8));
        via(A, &mut host, request());
        assert!(host.owns(CELL, A));
        material(&host.chunk_storage[&CELL], 8);
        host.chunk_state
            .insert(CELL, ChunkState::WaitingForAuthority);
        host.authority_map.insert(CELL, (A, 7));
        via(HOST, &mut host, request());
        let ticket = host.handoffs.returning(CELL).unwrap();
        via(A, &mut host, reply(ticket, 9));
        assert!(host.owns(CELL, HOST));
        assert!(matches!(
            host.chunk_state[&CELL],
            ChunkState::Authority { priority: 1, .. }
        ));
        material(&host.outbound_model.get_chunk_data(CELL).unwrap(), 9);
    }

    #[test]
    fn invalid_terrain_and_unverified_ownership_commands_are_rejected() {
        let f = Fixture::new();
        let mut host = f.world(HOST);
        let ticket = start(&mut host);
        for invalid in [0, 1, 16383, 16385, u32::MAX] {
            let mut data = ChunkData::new(33);
            data.runs[0].length = invalid;
            let response = W::ReturnChunk {
                chunk: CELL,
                ticket,
                chunk_data: Some(data),
                listeners: Default::default(),
            };
            let wire = protocol::encode(&NetMsg::WorldMessage(response.clone()));
            assert!(matches!(
                protocol::decode(&wire),
                Err(protocol::Fault::Malformed)
            ));
            host.handle_msg(A, response);
        }
        assert!(host.owns(CELL, A));
        material(&host.chunk_storage[&CELL], 4);
        for msg in [
            W::RequestAuthorityTransfer { chunk: CELL },
            W::NotifyNewAuthority { chunk: CELL },
            W::RequestReturn {
                chunk: CELL,
                ticket,
            },
            W::OwnerChanged {
                chunk: CELL,
                previous: A,
                owner: C,
            },
        ] {
            assert!(!NetMsg::WorldMessage(msg).allowed_route(C, HOST, A));
        }
        assert!(!NetMsg::WorldMessage(reply(ticket, 4)).allowed_route(A, HOST, C));
        assert!(
            !W::ListenRequest {
                chunk: ChunkCoord(i32::MIN, 0)
            }
            .valid()
        );
        let mut guest = f.world(A);
        via(
            HOST,
            &mut guest,
            W::GotAuthority {
                chunk: CELL,
                priority: 7,
                chunk_data: Some(ChunkData::new(1)),
            },
        );
        assert!(guest.chunk_state.is_empty());
        assert!(guest.inbound_model.get_chunk_data(CELL).is_none());
        assert!(matches!(
            guest.get_emitted_msgs().pop().unwrap().msg,
            W::RelinquishAuthority {
                chunk_data: None,
                ..
            }
        ));
    }
}
