//! A proxy can outlive the local game. The run is chosen by the host.
use super::*;

impl WorldManager {
    // Chunks in storage need not be up to date while someone owns them. Only
    // take a complete frame from the current owner. In particular, never
    // promote the local copy of a remote chunk or a partial frame before End.
    fn completed_chunk(&self, cell: ChunkCoord, owner: OmniPeerId) -> Option<ChunkData> {
        if !cell.valid()
            || self.is_storage_recent.contains(&cell)
            || self.pending_authority_transfers.contains_key(&cell)
            || self.pending_listen_snapshots.contains_key(&cell)
            || self.handoffs.returning(cell).is_some()
            || (self.is_host && !self.owns(cell, owner))
        {
            return None;
        }
        let model = match self.chunk_state.get(&cell)? {
            ChunkState::Authority {
                new_authority: None,
                invited: false,
                ..
            } if owner == self.my_peer_id
                && !self.outbound_model.updated_chunks().contains(&cell) =>
            {
                &self.outbound_model
            }
            ChunkState::Listening { authority, .. }
                if *authority == owner && owner != self.my_peer_id && self.is_host =>
            {
                &self.inbound_model
            }
            _ => return None,
        };
        let data = model.get_chunk_data(cell)?;
        (data.valid() && data.runs.iter().all(|run| run.data.known())).then_some(data)
    }

    /// Refresh the host's fallback copies before dropping any live model.
    /// Grab one RLE at a time. Never clone the entire saved world.
    pub(in crate::net) fn capture_active(&mut self, only: Option<OmniPeerId>) -> usize {
        if !self.is_host {
            return 0;
        }
        let mut captured = 0;
        for (&cell, &(owner, _)) in &self.authority_map {
            if only.is_none_or(|id| id == owner)
                && let Some(data) = self.completed_chunk(cell, owner)
            {
                self.chunk_storage.insert(cell, data);
                self.map.changed(cell);
                captured += 1;
            }
        }
        captured
    }

    /// Leaving the game is different from leaving the lobby. Return local
    /// ownership over the ordered stream before announcing NoitaDisconnected.
    /// Keep the host store, deferred explosions and other owners' grants alive.
    pub(in crate::net) fn game_closed(&mut self) {
        let saved = self.capture_active(None);
        let mut returned = 0;
        let cells = self.chunk_state.keys().copied().collect::<Vec<_>>();
        for chunk in cells {
            match self.chunk_state.get(&chunk) {
                Some(ChunkState::Authority { .. }) => {
                    // The host captured its authoritative pixels above. On
                    // the peer this is a normal final chunk unload. The host
                    // checks owner, world and pending handoff again.
                    let chunk_data = if self.is_host {
                        None
                    } else {
                        self.completed_chunk(chunk, self.my_peer_id)
                    };
                    returned += usize::from(chunk_data.is_some());
                    self.emit_msg(
                        Destination::Host,
                        WorldNetMessage::RelinquishAuthority {
                            chunk,
                            chunk_data,
                            world_num: self.world_num,
                        },
                    );
                }
                Some(
                    ChunkState::Listening { authority, .. }
                    | ChunkState::WantToGetAuth { authority, .. },
                ) => {
                    self.emit_msg(
                        Destination::Peer(*authority),
                        WorldNetMessage::ListenStopRequest { chunk },
                    );
                }
                Some(ChunkState::WaitingForAuthority | ChunkState::Transfer) => {
                    self.emit_msg(
                        Destination::Host,
                        WorldNetMessage::RelinquishAuthority {
                            chunk,
                            chunk_data: None,
                            world_num: self.world_num,
                        },
                    );
                }
                _ => {}
            }
        }
        self.pending_listen_snapshots.clear();
        self.pending_authority_transfers.clear();
        self.clear_sampling();
        self.material_order(&[]);
        self.chunk_state.clear();
        self.chunk_last_update.clear();
        self.last_request_priority.clear();
        self.inbound_model.reset();
        self.outbound_model.reset();
        info!(
            saved,
            returned,
            stored = self.chunk_storage.len(),
            "Game terrain detached"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LOCAL: OmniPeerId = OmniPeerId(0);
    const CELL: ChunkCoord = ChunkCoord(2, -3);

    const REMOTE: OmniPeerId = OmniPeerId(7);
    fn fixture(host: bool) -> (tempfile::TempDir, WorldManager) {
        let dir = tempfile::tempdir().unwrap();
        let id = if host { LOCAL } else { REMOTE };
        let mut world = WorldManager::new(host, id, SaveState::new(dir.path()));
        if host {
            world.authority_map.insert(CELL, (LOCAL, 0));
            world.chunk_storage.insert(CELL, ChunkData::new(1));
        }
        world.chunk_state.insert(CELL, ChunkState::authority(1));
        world
            .outbound_model
            .apply_chunk_data(CELL, &ChunkData::new(2));
        world.outbound_model.reset_change_tracking();
        (dir, world)
    }

    fn stored(world: &WorldManager, material: u16) {
        assert_eq!(
            bitcode::encode(&world.chunk_storage[&CELL]),
            bitcode::encode(&ChunkData::new(material))
        );
    }

    #[test]
    fn host_saves_its_last_complete_pixels_and_gives_up_the_lease_once() {
        let (_dir, mut world) = fixture(true);
        world.game_closed();
        stored(&world, 2);
        assert!(world.outbound_model.get_chunk_data(CELL).is_none());
        assert!(world.chunk_state.is_empty());
        assert!(world.authority_map.is_empty());
        assert_eq!(world.get_emitted_msgs().len(), 1);
        world.game_closed();
        stored(&world, 2);
        assert!(world.get_emitted_msgs().is_empty());
    }

    #[test]
    fn unfinished_unknown_or_superseded_pixels_cannot_replace_the_host_store() {
        for case in 0..7 {
            let (_dir, mut world) = fixture(true);
            match case {
                0 => world
                    .outbound_model
                    .apply_chunk_data(CELL, &ChunkData::new(3)),
                1 => {
                    let mut data = ChunkData::new(2);
                    data.runs[0].data = Default::default();
                    // Unknown runs skip old pixels, so start with an empty model.
                    world.outbound_model.forget_chunk(CELL);
                    world.outbound_model.apply_chunk_data(CELL, &data);
                    world.outbound_model.reset_change_tracking();
                }
                2 => {
                    world.is_storage_recent.insert(CELL);
                }
                3 => {
                    world.authority_map.insert(CELL, (REMOTE, 1));
                }
                4 => {
                    world.chunk_state.insert(CELL, ChunkState::Transfer);
                }
                5 => {
                    world.pending_authority_transfers.insert(CELL, REMOTE);
                }
                _ => {
                    if let Some(ChunkState::Authority { invited, .. }) =
                        world.chunk_state.get_mut(&CELL)
                    {
                        *invited = true;
                    }
                }
            }
            assert_eq!(world.capture_active(None), 0, "case {case}");
            world.game_closed();
            stored(&world, 1);
            if case == 3 {
                assert!(world.owns(CELL, REMOTE));
            }
        }
    }

    #[test]
    fn guest_returns_complete_terrain_and_old_owner_cannot_repeat_it() {
        let (_h, mut host) = fixture(true);
        let (_g, mut guest) = fixture(false);
        host.authority_map.insert(CELL, (REMOTE, 1));
        host.chunk_state.clear();
        guest.game_closed();
        let mut packets = guest.get_emitted_msgs();
        assert_eq!(packets.len(), 1);
        let msg = packets.pop().unwrap();
        assert_eq!(msg.dst, Destination::Host);
        assert!(matches!(
            msg.msg,
            WorldNetMessage::RelinquishAuthority {
                chunk: CELL,
                chunk_data: Some(_),
                world_num: 0
            }
        ));
        let wire = bitcode::encode(&msg.msg);
        host.handle_msg(REMOTE, bitcode::decode(&wire).unwrap());
        stored(&host, 2);
        assert!(host.authority_map.is_empty());
        host.authority_map.insert(CELL, (LOCAL, 1));
        host.chunk_storage.insert(CELL, ChunkData::new(5));
        host.handle_msg(REMOTE, bitcode::decode(&wire).unwrap());
        stored(&host, 5);
        assert!(host.owns(CELL, LOCAL));
        assert!(guest.chunk_storage.is_empty());
    }

    #[test]
    fn if_guest_vanishes_preserve_only_the_received_confirmed_view() {
        for confirmed in [false, true] {
            let (_dir, mut world) = fixture(true);
            world.authority_map.insert(CELL, (REMOTE, 1));
            world.chunk_state.insert(
                CELL,
                ChunkState::Listening {
                    authority: REMOTE,
                    priority: 1,
                },
            );
            world
                .inbound_model
                .apply_chunk_data(CELL, &ChunkData::new(6));
            if !confirmed {
                world
                    .pending_listen_snapshots
                    .insert(CELL, (REMOTE, SnapshotRetry::new(0, 1, Instant::now())));
            }
            assert_eq!(world.capture_active(Some(OmniPeerId(9))), 0);
            world.handle_peer_left(REMOTE);
            stored(&world, if confirmed { 6 } else { 1 });
            assert!(world.authority_map.is_empty());
        }
    }

    #[test]
    fn closing_host_game_preserves_remote_ownership_and_their_pixels() {
        let (_dir, mut host) = fixture(true);
        host.authority_map.insert(CELL, (REMOTE, 1));
        host.chunk_state.insert(
            CELL,
            ChunkState::Listening {
                authority: REMOTE,
                priority: 1,
            },
        );
        host.inbound_model
            .apply_chunk_data(CELL, &ChunkData::new(4));
        host.game_closed();
        assert!(host.owns(CELL, REMOTE));
        assert!(host.chunk_state.is_empty());
        assert!(host.inbound_model.get_chunk_data(CELL).is_none());
        stored(&host, 4);
        let mut packets = host.get_emitted_msgs();
        assert_eq!(packets.len(), 1);
        let packet = packets.pop().unwrap();
        assert_eq!(packet.dst, Destination::Peer(REMOTE));
        assert!(matches!(
            packet.msg,
            WorldNetMessage::ListenStopRequest { chunk: CELL }
        ));
    }

    #[test]
    fn first_frame_after_nonzero_restore_does_not_clear_saved_world() {
        let dir = tempfile::tempdir().unwrap();
        let save = SaveState::new(dir.path());
        save.mark_game_started();
        save.begin(417005, 9).unwrap();
        let mut chunks = FxHashMap::default();
        chunks.insert(CELL, ChunkData::new(73));
        let flags = FxHashSet::<String>::default();
        let entities = crate::net::des::EntityStorage::default();
        save.store(&flags, &entities, &chunks).unwrap();
        save.finish();
        let (_, (_, _, chunks)) = crate::net::restore_world(&save, true, 417005, 9).unwrap();
        let mut world = WorldManager::with_terrain(true, LOCAL, save, 9, chunks);
        assert!(world.chunk_storage.contains_key(&CELL));
        let local = ChunkCoord(-1, 0);
        world
            .outbound_model
            .apply_chunk_data(local, &ChunkData::new(12));
        world.add_end(1, &[9]);
        assert!(
            world.chunk_storage.contains_key(&CELL),
            "lost saved terrain on first frame"
        );
        assert!(world.outbound_model.get_chunk_data(local).is_some());
        assert_eq!(world.world_num, 9);
        world.reset_for_run(10);
        assert!(world.chunk_storage.is_empty());
        world
            .outbound_model
            .apply_chunk_data(CELL, &ChunkData::new(1));
        world.add_end(2, &[2, -3, 2, -3, 0, 10]);
        assert!(world.outbound_model.get_chunk_data(CELL).is_some());
        assert_eq!(world.world_num, 10);
    }
}
