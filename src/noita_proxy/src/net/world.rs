use bitcode::{Decode, Encode};
use image::RgbaImage;
use rand::{Rng, rng};
use rayon::iter::IntoParallelIterator;
use rayon::iter::ParallelIterator;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use std::time::{Duration, Instant};
use std::{cmp, env, mem};
use tracing::{debug, info, warn};
use wide::f32x8;
use world_model::{
    CHUNK_SIZE, ChunkCoord, ChunkData, ChunkDelta, WorldModel,
    chunk::{Chunk, Pixel},
};

pub use world_model::encoding::NoitaWorldUpdate;

use crate::bookkeeping::save_state::{SaveState, SaveStateEntry};

use super::{
    CellType, ExplosionData,
    messages::{Destination, MessageRequest},
    omni::OmniPeerId,
};

mod authority;
mod blast;
mod blast_grid;
mod blast_ray;
#[cfg(test)]
mod blast_tests;
mod partial_blast;
mod drill;
#[cfg(test)]
mod drill_tests;
pub(crate) mod map;
mod repair;
mod resume;
mod sampling;
pub mod world_model;

#[derive(Debug, Serialize, Deserialize)]
pub enum WorldUpdateKind {
    Update(NoitaWorldUpdate),
    End,
}

#[derive(Debug, Decode, Encode, Clone)]
pub(crate) enum WorldNetMessage {
    // Authority request
    RequestAuthority {
        chunk: ChunkCoord,
        priority: u8,
        can_wait: bool,
    },
    // have peer make Authority request
    AskForAuthority {
        chunk: ChunkCoord,
        priority: u8,
    },
    // asks peer for chunk for storage for explosion logic
    GetChunk {
        chunk: ChunkCoord,
        priority: u8,
    },
    // switch peer to temp authority
    LoseAuthority {
        chunk: ChunkCoord,
        new_priority: u8,
        new_authority: OmniPeerId,
    },
    // Change priority
    ChangePriority {
        chunk: ChunkCoord,
        priority: u8,
    },
    // When got authority
    GotAuthority {
        chunk: ChunkCoord,
        chunk_data: Option<ChunkData>,
        priority: u8,
    },
    // Tell host that someone is losing authority
    RelinquishAuthority {
        chunk: ChunkCoord,
        chunk_data: Option<ChunkData>,
        world_num: i32,
    },
    // Tell how to update a chunk storage
    UpdateStorage {
        chunk: ChunkCoord,
        chunk_data: Option<ChunkData>,
        world_num: i32,
        priority: Option<u8>,
    },
    // When listening
    AuthorityAlreadyTaken {
        chunk: ChunkCoord,
        authority: OmniPeerId,
    },
    ListenRequest {
        chunk: ChunkCoord,
    },
    ListenStopRequest {
        chunk: ChunkCoord,
    },
    UnloadChunk {
        chunk: ChunkCoord,
    },
    // Listen responses/messages
    ListenInitialResponse {
        chunk: ChunkCoord,
        chunk_data: Option<ChunkData>,
        priority: u8,
    },
    ListenUpdate {
        delta: ChunkDelta,
        priority: u8,
        take_auth: bool,
    },
    ChunkPacket {
        chunkpacket: Vec<(ChunkDelta, u8)>,
    },
    ListenAuthorityRelinquished {
        chunk: ChunkCoord,
    },
    // Authority transfer stuff (due to priority)
    GetAuthorityFrom {
        chunk: ChunkCoord,
        current_authority: OmniPeerId,
    },
    RequestAuthorityTransfer {
        chunk: ChunkCoord,
    },
    TransferOk {
        chunk: ChunkCoord,
        chunk_data: Option<ChunkData>,
        listeners: FxHashSet<OmniPeerId>,
    },
    TransferFailed {
        chunk: ChunkCoord,
    },
    NotifyNewAuthority {
        chunk: ChunkCoord,
    },
    // FEW5 only, append to retain the v4.17 discriminants.
    RequestReturn {
        chunk: ChunkCoord,
        ticket: u64,
    },
    ReturnChunk {
        chunk: ChunkCoord,
        ticket: u64,
        chunk_data: Option<ChunkData>,
        listeners: FxHashSet<OmniPeerId>,
    },
    OwnerChanged {
        chunk: ChunkCoord,
        previous: OmniPeerId,
        owner: OmniPeerId,
    },
    ProbeTerrain {
        chunk: ChunkCoord,
        ticket: u64,
    },
    ConfirmTerrain {
        chunk: ChunkCoord,
        ticket: u64,
        digest: [u8; 16],
    },
}

impl WorldNetMessage {
    /// Validate the complete message before changing models or ownership.
    pub(super) fn valid(&self) -> bool {
        use WorldNetMessage::*;
        match self {
            ReturnChunk {
                chunk,
                ticket,
                chunk_data,
                listeners,
            } => {
                *ticket != 0
                    && listeners.len() <= 250
                    && chunk.valid()
                    && chunk_data.as_ref().is_none_or(ChunkData::valid)
            }
            RequestReturn { chunk, ticket }
            | ProbeTerrain { chunk, ticket }
            | ConfirmTerrain { chunk, ticket, .. } => *ticket != 0 && chunk.valid(),
            GotAuthority {
                chunk, chunk_data, ..
            }
            | RelinquishAuthority {
                chunk, chunk_data, ..
            }
            | UpdateStorage {
                chunk, chunk_data, ..
            }
            | ListenInitialResponse {
                chunk, chunk_data, ..
            }
            | TransferOk {
                chunk, chunk_data, ..
            } => chunk.valid() && chunk_data.as_ref().is_none_or(ChunkData::valid),
            ListenUpdate { delta, .. } => delta.valid(),
            ChunkPacket { chunkpacket } => chunkpacket.iter().all(|(delta, _)| delta.valid()),
            RequestAuthority { chunk, .. }
            | AskForAuthority { chunk, .. }
            | GetChunk { chunk, .. }
            | LoseAuthority { chunk, .. }
            | ChangePriority { chunk, .. }
            | AuthorityAlreadyTaken { chunk, .. }
            | ListenRequest { chunk }
            | ListenStopRequest { chunk }
            | UnloadChunk { chunk }
            | ListenAuthorityRelinquished { chunk }
            | GetAuthorityFrom { chunk, .. }
            | RequestAuthorityTransfer { chunk }
            | TransferFailed { chunk }
            | NotifyNewAuthority { chunk }
            | OwnerChanged { chunk, .. } => chunk.valid(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ChunkState {
    /// Chunk isn't synced yet, but will request authority for it.
    RequestAuthority { priority: u8, can_wait: bool },
    /// Transitioning into Listening or Authority state.
    WaitingForAuthority,
    /// Listening for chunk updates from this peer.
    Listening { authority: OmniPeerId, priority: u8 },
    /// Sending chunk updates to these listeners.
    Authority {
        listeners: FxHashSet<OmniPeerId>,
        priority: u8,
        new_authority: Option<(OmniPeerId, u8)>,
        /// Suppress repeated offers only. We own all edits until the return.
        invited: bool,
    },
    /// Chunk is to be cleaned up.
    UnloadPending,
    /// We've requested to take authority from someone else, and waiting for transfer to complete.
    Transfer,
    /// Has higher priority and is waiting for next chunk update
    WantToGetAuth {
        authority: OmniPeerId,
        auth_priority: u8,
        my_priority: u8,
    },
}
// Reuse existing reliable messages: no new wire variant or discriminant.
const SNAPSHOT_RETRY_INTERVAL: Duration = Duration::from_secs(2);
const SNAPSHOT_RETRY_COUNT: u8 = 3;
const SNAPSHOT_RETRY_SCAN_INTERVAL: Duration = Duration::from_millis(250);
const SNAPSHOT_RETRY_BUDGET: usize = 24;

#[derive(Clone, Copy)]
struct SnapshotRetry {
    world_num: i32,
    priority: u8,
    next_retry: Instant,
    remaining: u8,
    requery_host: bool,
}

impl SnapshotRetry {
    fn new(world_num: i32, priority: u8, now: Instant) -> Self {
        Self {
            world_num,
            priority,
            next_retry: now + SNAPSHOT_RETRY_INTERVAL,
            remaining: SNAPSHOT_RETRY_COUNT,
            requery_host: false,
        }
    }

    fn should_retry(&mut self, now: Instant) -> bool {
        if self.remaining == 0 || now < self.next_retry {
            return false;
        }
        self.remaining -= 1;
        self.next_retry = now + SNAPSHOT_RETRY_INTERVAL;
        true
    }
}

impl ChunkState {
    fn authority(priority: u8) -> ChunkState {
        ChunkState::Authority {
            listeners: Default::default(),
            priority,
            new_authority: None,
            invited: false,
        }
    }
}
pub(crate) struct WorldManager {
    pub nice_terraforming: bool,
    pub is_host: bool,
    my_pos: (i32, i32),
    cam_pos: (i32, i32),
    is_notplayer: bool,
    my_peer_id: OmniPeerId,
    pub save_state: SaveState,
    /// We receive changes from other clients here, intending to send them to Noita.
    inbound_model: WorldModel,
    /// We use that to create changes to be sent to other clients.
    outbound_model: WorldModel,
    samples: sampling::LocalSamples,
    early_samples: sampling::Resample,
    checks: repair::Checks,
    /// Stores chunks that aren't under any authority.
    pub(super) chunk_storage: FxHashMap<ChunkCoord, ChunkData>,
    /// Who is the current chunk authority.
    authority_map: FxHashMap<ChunkCoord, (OmniPeerId, u8)>,
    /// Chunk states, according to docs/distributed_world_sync.drawio
    chunk_state: FxHashMap<ChunkCoord, ChunkState>,
    emitted_messages: Vec<MessageRequest<WorldNetMessage>>,
    /// Which update it is?
    /// Incremented every time `add_end()` gets called.
    current_update: u64,
    /// Update number in which chunk has been updated locally.
    /// Used to track which chunks can be unloaded.
    chunk_last_update: FxHashMap<ChunkCoord, u64>,
    /// Stores last priority we used for that chunk, in case transfer fails and we'll need to request authority normally.
    last_request_priority: FxHashMap<ChunkCoord, u8>,
    world_num: i32,
    pub materials: FxHashMap<u16, (u32, u32, CellType, u32)>,
    is_storage_recent: FxHashSet<ChunkCoord>,
    partial: partial_blast::Pending,
    // Host-only: a deferred explosion requires a genuine snapshot before grant.
    pending_chunk_snapshots: FxHashMap<(ChunkCoord, OmniPeerId), SnapshotRetry>,
    // Expected owner of initial listen snapshot. A missing initial snapshot is
    // not a reason to clear local terrain or stop accepting legitimate deltas.
    pending_listen_snapshots: FxHashMap<ChunkCoord, (OmniPeerId, SnapshotRetry)>,
    next_snapshot_retry_scan: Instant,
    pending_authority_transfers: FxHashMap<ChunkCoord, OmniPeerId>,
    handoffs: authority::Handoffs,
    map: map::MapIndex,
}

impl WorldManager {
    #[cfg(test)]
    pub(crate) fn new(is_host: bool, my_peer_id: OmniPeerId, save_state: SaveState) -> Self {
        Self::with_terrain(is_host, my_peer_id, save_state, 0, Default::default())
    }

    pub(super) fn with_terrain(
        is_host: bool,
        my_peer_id: OmniPeerId,
        save_state: SaveState,
        run: u16,
        chunk_storage: FxHashMap<ChunkCoord, ChunkData>,
    ) -> Self {
        let mut map = map::MapIndex::default();
        for coord in chunk_storage.keys() {
            map.changed(*coord);
        }
        Self {
            nice_terraforming: true,
            is_host,
            my_pos: sampling::NO_POSITION,
            cam_pos: sampling::NO_POSITION,
            is_notplayer: false,
            my_peer_id,
            save_state,
            inbound_model: Default::default(),
            outbound_model: Default::default(),
            samples: Default::default(),
            early_samples: Default::default(),
            checks: Default::default(),
            authority_map: Default::default(),
            chunk_storage,
            chunk_state: Default::default(),
            emitted_messages: Default::default(),
            current_update: 0,
            chunk_last_update: Default::default(),
            last_request_priority: Default::default(),
            world_num: i32::from(run),
            materials: Default::default(),
            is_storage_recent: Default::default(),
            partial: Default::default(),
            pending_chunk_snapshots: Default::default(),
            pending_listen_snapshots: Default::default(),
            next_snapshot_retry_scan: Instant::now(),
            pending_authority_transfers: Default::default(),
            handoffs: Default::default(),
            map,
        }
    }

    pub(crate) fn update(&mut self) {
        fn should_kill(
            my_pos: (i32, i32),
            cam_pos: (i32, i32),
            chx: i32,
            chy: i32,
            is_notplayer: bool,
        ) -> bool {
            // A legacy one-field End can precede the first position.
            // Never unload spawn terrain against a sentinel location.
            if my_pos == sampling::NO_POSITION {
                return false;
            }
            let (x, y) = my_pos;
            let (cx, cy) = cam_pos;
            let away = |px: i32, py: i32, radius: u32| {
                chx.abs_diff(px) > radius || chy.abs_diff(py) > radius
            };
            if x.abs_diff(cx) > 2 || y.abs_diff(cy) > 2 {
                away(x, y, 2) && away(cx, cy, 2)
            } else {
                away(x, y, if is_notplayer { 2 } else { 3 })
            }
        }
        let mut emit_queue = Vec::new();
        for (&chunk, state) in self.chunk_state.iter_mut() {
            let chunk_last_update = self
                .chunk_last_update
                .get(&chunk)
                .copied()
                .unwrap_or_default();
            match state {
                ChunkState::RequestAuthority { priority, can_wait } => {
                    let priority = *priority;
                    emit_queue.push((
                        Destination::Host,
                        WorldNetMessage::RequestAuthority {
                            chunk,
                            priority,
                            can_wait: *can_wait,
                        },
                    ));
                    *state = ChunkState::WaitingForAuthority;
                    self.last_request_priority.insert(chunk, priority);
                    debug!("Requested authority for {chunk:?}")
                }
                // This state doesn't have much to do.
                ChunkState::WaitingForAuthority => {
                    if should_kill(
                        self.my_pos,
                        self.cam_pos,
                        chunk.0,
                        chunk.1,
                        self.is_notplayer,
                    ) {
                        emit_queue.push((
                            Destination::Host,
                            WorldNetMessage::RelinquishAuthority {
                                chunk,
                                chunk_data: None,
                                world_num: self.world_num,
                            },
                        ));
                        *state = ChunkState::UnloadPending;
                    }
                }
                ChunkState::Listening { authority, .. } => {
                    if should_kill(
                        self.my_pos,
                        self.cam_pos,
                        chunk.0,
                        chunk.1,
                        self.is_notplayer,
                    ) {
                        debug!("Unloading [listening] chunk {chunk:?}");
                        emit_queue.push((
                            Destination::Peer(*authority),
                            WorldNetMessage::ListenStopRequest { chunk },
                        ));
                        *state = ChunkState::UnloadPending;
                    }
                }
                ChunkState::Authority { new_authority, .. } => {
                    if should_kill(
                        self.my_pos,
                        self.cam_pos,
                        chunk.0,
                        chunk.1,
                        self.is_notplayer,
                    ) {
                        if let Some(new) = new_authority {
                            emit_queue.push((
                                Destination::Peer(new.0),
                                WorldNetMessage::AskForAuthority {
                                    chunk,
                                    priority: new.1,
                                },
                            ));
                        }
                        debug!(
                            "Unloading [authority] chunk {chunk:?} (updates: {chunk_last_update} {})",
                            self.current_update
                        );
                        emit_queue.push((
                            Destination::Host,
                            WorldNetMessage::RelinquishAuthority {
                                chunk,
                                chunk_data: self.outbound_model.get_chunk_data(chunk),
                                world_num: self.world_num,
                            },
                        ));
                        *state = ChunkState::UnloadPending;
                    }
                }
                ChunkState::WantToGetAuth { .. } => {
                    if should_kill(
                        self.my_pos,
                        self.cam_pos,
                        chunk.0,
                        chunk.1,
                        self.is_notplayer,
                    ) {
                        debug!("Unloading [want to get auth] chunk {chunk:?}");
                        *state = ChunkState::UnloadPending;
                    }
                }
                ChunkState::UnloadPending => {}
                ChunkState::Transfer => {}
            }
        }

        for (dst, msg) in emit_queue {
            self.emit_msg(dst, msg)
        }
        self.chunk_state.retain(|chunk, state| {
            let retain = *state != ChunkState::UnloadPending;
            if !retain {
                // Models are basically caches, no need to keep the chunk around in them.
                self.inbound_model.forget_chunk(*chunk);
                self.outbound_model.forget_chunk(*chunk);
                self.checks.forget(*chunk);
                self.chunk_last_update.remove(chunk);
                self.last_request_priority.remove(chunk);
            }
            retain
        });
        self.pending_authority_transfers
            .retain(|chunk, _| self.chunk_state.get(chunk) == Some(&ChunkState::Transfer));
        let now = Instant::now();
        self.retry_missing_snapshots(now);
        self.checks.poll(&mut self.early_samples, now);
    }

    fn retry_missing_snapshots(&mut self, now: Instant) {
        if now < self.next_snapshot_retry_scan {
            return;
        }
        self.next_snapshot_retry_scan = now + SNAPSHOT_RETRY_SCAN_INTERVAL;
        let mut messages = Vec::new();
        let world_num = self.world_num;
        self.pending_chunk_snapshots
            .retain(|&(chunk, peer), retry| {
                if retry.world_num != world_num
                    || self.authority_map.get(&chunk).is_some_and(|a| a.0 != peer)
                {
                    return false;
                }
                if messages.len() < SNAPSHOT_RETRY_BUDGET && retry.should_retry(now) {
                    messages.push((
                        Destination::Peer(peer),
                        WorldNetMessage::GetChunk {
                            chunk,
                            priority: retry.priority,
                        },
                    ));
                }
                // Keep the authenticated request record after exhaustion so a
                // delayed reliable response may still recover the chunk. A reset,
                // grant, or peer departure removes it.
                true
            });
        self.pending_listen_snapshots
            .retain(|&chunk, (owner, retry)| {
                if retry.world_num != world_num
                    || !matches!(
                        self.chunk_state.get(&chunk),
                        Some(ChunkState::WaitingForAuthority)
                            | Some(ChunkState::Listening { .. })
                            | Some(ChunkState::WantToGetAuth { .. })
                    )
                {
                    return false;
                }
                if matches!(self.chunk_state.get(&chunk),
                Some(ChunkState::Listening { authority, .. })
                | Some(ChunkState::WantToGetAuth { authority, .. }) if *authority != *owner)
                {
                    return false;
                }
                if messages.len() < SNAPSHOT_RETRY_BUDGET && retry.should_retry(now) {
                    if retry.requery_host {
                        messages.push((
                            Destination::Host,
                            WorldNetMessage::RequestAuthority {
                                chunk,
                                priority: retry.priority,
                                can_wait: true,
                            },
                        ));
                    } else {
                        messages.push((
                            Destination::Peer(*owner),
                            WorldNetMessage::ListenRequest { chunk },
                        ));
                    }
                }
                true
            });
        for (destination, message) in messages {
            self.emit_msg(destination, message);
        }
    }

    pub(crate) fn get_noita_updates(&mut self) -> Vec<Vec<u8>> {
        // Sends random data to noita to check if it crashes.
        if env::var_os("NP_WORLD_SYNC_TEST").is_some() && self.current_update.is_multiple_of(10) {
            let chunk_data = ChunkData::make_random();
            self.inbound_model
                .apply_chunk_data(ChunkCoord(0, 0), &chunk_data)
        }
        let updates = self.inbound_model.get_all_noita_updates();
        self.inbound_model.reset_change_tracking();
        updates
    }

    pub(super) fn reset_for_run(&mut self, run: u16) {
        self.reset();
        self.world_num = i32::from(run);
    }

    pub(crate) fn reset(&mut self) {
        self.emitted_messages.clear();
        self.clear_sampling();
        self.inbound_model.reset();
        self.outbound_model.reset();
        self.chunk_storage.clear();
        self.authority_map.clear();
        self.chunk_last_update.clear();
        self.chunk_state.clear();
        self.last_request_priority.clear();
        self.is_storage_recent.clear();
        // Pending terrain modifications refer to the discarded world's chunks.
        // Keeping them across a seed/run reset can request nonexistent chunks
        // or apply an explosion from the previous world to the new terrain.
        self.partial = Default::default();
        self.pending_chunk_snapshots.clear();
        self.pending_listen_snapshots.clear();
        self.next_snapshot_retry_scan = Instant::now();
        self.pending_authority_transfers.clear();
        self.handoffs.reset();
        self.map.reset();
    }

    pub(crate) fn get_emitted_msgs(&mut self) -> Vec<MessageRequest<WorldNetMessage>> {
        mem::take(&mut self.emitted_messages)
    }

    fn emit_msg(&mut self, dst: Destination, msg: WorldNetMessage) {
        // Short-circuit for messages intended for myself
        if (self.is_host && dst == Destination::Host) || dst == Destination::Peer(self.my_peer_id) {
            self.handle_msg(self.my_peer_id, msg);
            return;
        }
        // Also handle broadcast messages this way.
        if dst == Destination::Broadcast {
            self.handle_msg(self.my_peer_id, msg.clone());
        }

        self.emitted_messages.push(MessageRequest {
            reliability: tangled::Reliability::Reliable,
            dst,
            msg,
        })
    }

    fn emit_got_authority(&mut self, chunk: ChunkCoord, source: OmniPeerId, priority: u8) {
        let pending = self.has_pending_blast(chunk);
        if pending && !self.chunk_storage.contains_key(&chunk) {
            // A transfer from another owner does not imply that the host
            // has the actual pixels. Do not spend a delayed cut on nothing.
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.pending_chunk_snapshots.entry((chunk, source))
            {
                entry.insert(SnapshotRetry::new(self.world_num, priority, Instant::now()));
                self.emit_msg(
                    Destination::Peer(source),
                    WorldNetMessage::GetChunk { chunk, priority },
                );
            }
            return;
        }
        if pending {
            self.cut_through_world_explosion_chunk(chunk);
        }
        let chunk_data = if pending || self.authority_map.get(&chunk).is_none_or(|a| a.0 != source) {
            self.chunk_storage.get(&chunk).cloned()
        } else {
            None
        };
        self.authority_map.insert(chunk, (source, priority));
        let other_waiters: Vec<_> = self
            .pending_chunk_snapshots
            .keys()
            .filter_map(|&(coord, peer)| (coord == chunk && peer != source).then_some(peer))
            .collect();
        self.pending_chunk_snapshots
            .retain(|&(coord, _), _| coord != chunk);
        self.emit_msg(
            Destination::Peer(source),
            WorldNetMessage::GotAuthority {
                chunk,
                chunk_data,
                priority,
            },
        );
        for peer in other_waiters {
            self.emit_msg(
                Destination::Peer(peer),
                WorldNetMessage::AuthorityAlreadyTaken {
                    chunk,
                    authority: source,
                },
            );
        }
    }

    pub(crate) fn handle_msg(&mut self, source: OmniPeerId, msg: WorldNetMessage) {
        if !msg.valid() {
            warn!("Discarding invalid terrain payload from {source}");
            return;
        }
        match msg {
            WorldNetMessage::ProbeTerrain { chunk, ticket } => {
                self.request_terrain_check(chunk, source, ticket, Instant::now());
            }
            WorldNetMessage::ConfirmTerrain { chunk, ticket, digest } => {
                self.confirm_terrain(chunk, source, ticket, digest, Instant::now());
            }
            WorldNetMessage::RequestReturn { chunk, ticket } => self.return_chunk(chunk, ticket),
            WorldNetMessage::ReturnChunk {
                chunk,
                ticket,
                chunk_data,
                listeners,
            } => self.finish_handoff(source, chunk, ticket, chunk_data, Some(listeners)),
            WorldNetMessage::OwnerChanged {
                chunk,
                previous,
                owner,
            } => self.owner_changed(chunk, previous, owner),
            WorldNetMessage::RequestAuthority {
                chunk,
                priority,
                can_wait,
            } => {
                if !self.is_host {
                    warn!("{} sent RequestAuthority to not-host.", source);
                    return;
                }
                if self.requesting_during_handoff(chunk, source, priority) {
                    return;
                }
                let current_authority = self.authority_map.get(&chunk).copied();
                match current_authority {
                    Some((authority, priority_state)) => {
                        if source == authority {
                            debug!("{source} already has authority of {chunk:?}");
                            self.emit_got_authority(chunk, source, priority);
                        } else if priority_state > priority && !can_wait {
                            debug!("{source} is gaining priority over {chunk:?} from {authority}");
                            self.begin_handoff(chunk, authority, source, priority);
                        } else {
                            debug!(
                                "{source} requested authority for {chunk:?}, but it's already taken by {authority}"
                            );
                            self.emit_msg(
                                Destination::Peer(source),
                                WorldNetMessage::AuthorityAlreadyTaken { chunk, authority },
                            );
                        }
                    }
                    None => {
                        debug!("Granting {source} authority of {chunk:?}");
                        self.emit_got_authority(chunk, source, priority);
                    }
                }
            }
            WorldNetMessage::GetChunk { chunk, priority } => self.emit_msg(
                Destination::Host,
                WorldNetMessage::UpdateStorage {
                    chunk,
                    chunk_data: self.outbound_model.get_chunk_data(chunk),
                    world_num: self.world_num,
                    priority: Some(priority),
                },
            ),
            WorldNetMessage::AskForAuthority { chunk, priority } => {
                if !matches!(self.chunk_state.get(&chunk), Some(
                    ChunkState::Listening{authority,..} | ChunkState::WantToGetAuth{authority,..}
                ) if *authority==source)
                {
                    return;
                }
                self.pending_listen_snapshots.remove(&chunk);
                self.chunk_state
                    .insert(chunk, ChunkState::WaitingForAuthority);
                self.last_request_priority.insert(chunk, priority);
                self.emit_msg(
                    Destination::Host,
                    WorldNetMessage::RequestAuthority {
                        chunk,
                        priority,
                        can_wait: false,
                    },
                );
            }
            WorldNetMessage::LoseAuthority {
                chunk,
                new_authority,
                new_priority,
            } => {
                if let Some(ChunkState::Authority {
                    new_authority: new_auth,
                    listeners,
                    invited,
                    ..
                }) = self.chunk_state.get_mut(&chunk)
                {
                    if !listeners.contains(&source)
                        || (source != new_authority && new_authority != self.my_peer_id)
                    {
                        return;
                    }
                    if new_authority == self.my_peer_id {
                        if new_auth.is_some_and(|(selected, _)| selected == source) {
                            *new_auth = None;
                            *invited = false;
                        }
                    } else if let Some(new) = new_auth {
                        if new.1 > new_priority {
                            *invited = false;
                            *new_auth = Some((new_authority, new_priority));
                            self.early_samples.request(chunk);
                        }
                    } else {
                        *new_auth = Some((new_authority, new_priority));
                        self.early_samples.request(chunk);
                    }
                }
            }
            WorldNetMessage::ChangePriority { chunk, priority } => {
                if !self.is_host {
                    warn!("{} sent RequestAuthority to not-host.", source);
                    return;
                }
                let current_authority = self.authority_map.get(&chunk).copied();
                match current_authority {
                    Some((authority, _)) => {
                        if source == authority {
                            self.authority_map.insert(chunk, (source, priority));
                        } else {
                            debug!(
                                "{source} requested authority for {chunk:?}, but it's already taken by {authority}"
                            );
                        }
                    }
                    None => {
                        debug!("Granting {source} authority of {chunk:?}");
                    }
                }
            }
            WorldNetMessage::GotAuthority {
                chunk,
                chunk_data,
                priority,
            } => {
                if matches!(
                    self.chunk_state.get(&chunk),
                    None | Some(ChunkState::UnloadPending)
                ) {
                    // We left the area while the host was waiting for a return.
                    // Do not repopulate an evicted chunk with a late grant.
                    self.emit_msg(
                        Destination::Host,
                        WorldNetMessage::RelinquishAuthority {
                            chunk,
                            chunk_data: None,
                            world_num: self.world_num,
                        },
                    );
                    return;
                }
                self.pending_listen_snapshots.remove(&chunk);
                self.pending_authority_transfers.remove(&chunk);
                self.checks.forget(chunk);
                self.chunk_state
                    .insert(chunk, ChunkState::authority(priority));
                self.last_request_priority.remove(&chunk);
                if let Some(chunk_data) = chunk_data {
                    self.inbound_model.apply_chunk_data(chunk, &chunk_data);
                    self.outbound_model.apply_chunk_data(chunk, &chunk_data);
                } else {
                    self.emit_msg(
                        Destination::Host,
                        WorldNetMessage::UpdateStorage {
                            chunk,
                            chunk_data: self.outbound_model.get_chunk_data(chunk),
                            world_num: self.world_num,
                            priority: None,
                        },
                    )
                }
            }
            WorldNetMessage::UpdateStorage {
                chunk,
                chunk_data,
                world_num,
                priority,
            } => {
                if !self.is_host {
                    warn!("{} sent RelinquishAuthority to not-host.", source);
                    return;
                }
                if world_num != self.world_num {
                    return;
                }
                if priority.is_none() && !self.owns(chunk, source) {
                    return;
                }
                if let Some(p) = priority {
                    // A request made before transfer/reset may complete late.
                    // Never let an old snapshot steal ownership or overwrite the
                    // current owner's stored terrain.
                    let valid = self
                        .pending_chunk_snapshots
                        .get(&(chunk, source))
                        .is_some_and(|r| r.world_num == world_num && r.priority == p)
                        && self.authority_map.get(&chunk).is_none_or(|a| a.0 == source);
                    if !valid {
                        debug!(
                            "Ignoring obsolete requested chunk snapshot {chunk:?} from {source}"
                        );
                        return;
                    }
                }
                if priority.is_some() && self.chunk_storage.contains_key(&chunk) {
                    // A valid host snapshot became available while the request
                    // was in flight; do not overwrite it with an older reply.
                    self.emit_got_authority(chunk, source, priority.unwrap());
                    return;
                }
                if let Some(chunk_data) = chunk_data {
                    self.map.changed(chunk);
                    self.chunk_storage.insert(chunk, chunk_data);
                    if let Some(p) = priority {
                        // Granting also spends any stored blast. Consuming it
                        // here would hide the changed grid from a returning owner.
                        self.emit_got_authority(chunk, source, p)
                    }
                } else if priority.is_some() {
                    warn!("{source} sent give auth without chunk {chunk:?} in world {world_num}")
                }
            }
            WorldNetMessage::RelinquishAuthority {
                chunk,
                chunk_data,
                world_num,
            } => {
                if !self.is_host {
                    warn!("{} sent RelinquishAuthority to not-host.", source);
                    return;
                }
                if world_num != self.world_num {
                    return;
                }
                self.pending_chunk_snapshots.remove(&(chunk, source));
                self.handoffs.cancel(chunk, source);
                if !self.owns(chunk, source) {
                    return;
                }
                if let Some(ticket) = self.handoffs.returning(chunk) {
                    self.finish_handoff(source, chunk, ticket, chunk_data, None);
                    return;
                }
                self.authority_map.remove(&chunk);
                if let Some(chunk_data) = chunk_data {
                    self.map.changed(chunk);
                    self.chunk_storage.insert(chunk, chunk_data);
                }
                self.emit_msg(
                    Destination::Broadcast,
                    WorldNetMessage::ListenAuthorityRelinquished { chunk },
                );
            }
            WorldNetMessage::UnloadChunk { chunk } => {
                // A failed (possibly retried) listen means that peer no longer
                // owns this chunk. Ask the host again instead of throwing away
                // terrain. Delayed responses from a superseded peer are ignored.
                let pending = self.pending_listen_snapshots.get(&chunk).copied();
                let priority = match self.chunk_state.get(&chunk) {
                    Some(ChunkState::WaitingForAuthority) => pending
                        .filter(|(peer, _)| *peer == source)
                        .map(|(_, retry)| retry.priority),
                    Some(ChunkState::Listening {
                        authority,
                        priority,
                    }) if *authority == source => {
                        Some(pending.map_or(*priority, |(_, retry)| retry.priority))
                    }
                    Some(ChunkState::WantToGetAuth {
                        authority,
                        my_priority,
                        ..
                    }) if *authority == source => Some(*my_priority),
                    _ => None,
                };
                if let Some(priority) = priority {
                    let now = Instant::now();
                    let world_num = self.world_num;
                    let (_, retry) = self
                        .pending_listen_snapshots
                        .entry(chunk)
                        .or_insert_with(|| (source, SnapshotRetry::new(world_num, priority, now)));
                    if !retry.requery_host {
                        retry.priority = priority;
                        retry.requery_host = true;
                        retry.next_retry = now + SNAPSHOT_RETRY_INTERVAL;
                    }
                    self.chunk_state
                        .insert(chunk, ChunkState::WaitingForAuthority);
                }
            }

            WorldNetMessage::AuthorityAlreadyTaken { chunk, authority } => {
                // A stale answer may arrive after local authority was granted
                // or after this chunk left the active area.
                if !matches!(
                    self.chunk_state.get(&chunk),
                    Some(ChunkState::WaitingForAuthority)
                ) {
                    return;
                }
                let priority = self
                    .last_request_priority
                    .get(&chunk)
                    .copied()
                    .unwrap_or(255);
                if let Some((peer, retry)) = self.pending_listen_snapshots.get_mut(&chunk)
                    && *peer == authority
                    && retry.world_num == self.world_num
                {
                    if !retry.requery_host {
                        return;
                    }
                    // A host re-query chose the same peer. Keep the existing
                    // budget (otherwise stale ownership loops forever).
                    retry.requery_host = false;
                } else {
                    self.pending_listen_snapshots.insert(
                        chunk,
                        (
                            authority,
                            SnapshotRetry::new(self.world_num, priority, Instant::now()),
                        ),
                    );
                }
                self.emit_msg(
                    Destination::Peer(authority),
                    WorldNetMessage::ListenRequest { chunk },
                );
            }
            WorldNetMessage::ListenRequest { chunk } => {
                let Some(ChunkState::Authority {
                    listeners,
                    priority,
                    ..
                }) = self.chunk_state.get_mut(&chunk)
                else {
                    self.emit_msg(
                        Destination::Peer(source),
                        WorldNetMessage::UnloadChunk { chunk },
                    );
                    //warn!("Can't listen for {chunk:?} - not an authority");
                    return;
                };
                listeners.insert(source);
                let chunk_data = self.outbound_model.get_chunk_data(chunk);
                let priority = *priority;
                self.emit_msg(
                    Destination::Peer(source),
                    WorldNetMessage::ListenInitialResponse {
                        chunk,
                        chunk_data,
                        priority,
                    },
                );
            }
            WorldNetMessage::ListenStopRequest { chunk } => {
                let Some(ChunkState::Authority { listeners, .. }) =
                    self.chunk_state.get_mut(&chunk)
                else {
                    //warn!("Can't stop listen for {chunk:?} - not an authority");
                    return;
                };
                listeners.remove(&source);
                self.checks.unsubscribe(chunk, source);
            }
            WorldNetMessage::ListenInitialResponse {
                chunk,
                chunk_data,
                priority,
            } => {
                let expected =
                    self.pending_listen_snapshots
                        .get(&chunk)
                        .is_some_and(|(owner, r)| {
                            *owner == source && r.world_num == self.world_num && !r.requery_host
                        });
                if !expected
                    || !matches!(
                        self.chunk_state.get(&chunk),
                        Some(ChunkState::WaitingForAuthority)
                            | Some(ChunkState::Listening { .. })
                            | Some(ChunkState::WantToGetAuth { .. })
                    )
                {
                    debug!("Ignoring obsolete listen snapshot {chunk:?} from {source}");
                    return;
                }
                match self.chunk_state.get_mut(&chunk) {
                    // Keep a pending priority handover rather than cancelling
                    // it on a retried snapshot from its current source.
                    Some(ChunkState::WantToGetAuth {
                        authority,
                        auth_priority,
                        ..
                    }) if *authority == source => *auth_priority = priority,
                    Some(ChunkState::Listening {
                        authority,
                        priority: old_priority,
                    }) if *authority == source => *old_priority = priority,
                    Some(ChunkState::WaitingForAuthority) => {
                        self.chunk_state.insert(
                            chunk,
                            ChunkState::Listening {
                                authority: source,
                                priority,
                            },
                        );
                    }
                    _ => return,
                }
                if let Some(chunk_data) = chunk_data {
                    self.pending_listen_snapshots.remove(&chunk);
                    self.checks.forget(chunk);
                    self.last_request_priority.remove(&chunk);
                    self.inbound_model.apply_chunk_data(chunk, &chunk_data);
                } else {
                    warn!(
                        "Initial listen response has None chunk_data for {chunk:?} from {source} (world {}). It may precede the authority's first local update.",
                        self.world_num
                    );
                }
            }
            WorldNetMessage::ListenUpdate {
                delta,
                priority,
                take_auth,
            } => {
                if !matches!(self.chunk_state.get(&delta.chunk_coord),
                    Some(ChunkState::Listening { authority, .. }) |
                    Some(ChunkState::WantToGetAuth { authority, .. }) if *authority == source)
                {
                    return;
                }
                match self.chunk_state.get_mut(&delta.chunk_coord) {
                    Some(ChunkState::Listening { priority: pri, .. }) => {
                        *pri = priority;
                        if take_auth {
                            self.emit_msg(
                                Destination::Peer(source),
                                WorldNetMessage::LoseAuthority {
                                    chunk: delta.chunk_coord,
                                    new_priority: priority,
                                    new_authority: source,
                                },
                            );
                        }
                    }
                    Some(ChunkState::WantToGetAuth {
                        authority,
                        my_priority,
                        ..
                    }) => {
                        if priority > *my_priority {
                            if take_auth {
                                let my_priority = *my_priority;
                                let rq = WorldNetMessage::RequestAuthority {
                                    chunk: delta.chunk_coord,
                                    priority: my_priority,
                                    can_wait: false,
                                };
                                // Host loopback is synchronous; set state first.
                                self.pending_listen_snapshots.remove(&delta.chunk_coord);
                                self.last_request_priority
                                    .insert(delta.chunk_coord, my_priority);
                                self.chunk_state
                                    .insert(delta.chunk_coord, ChunkState::WaitingForAuthority);
                                self.emit_msg(Destination::Host, rq);
                            }
                        } else {
                            let cs = ChunkState::Listening {
                                authority: *authority,
                                priority,
                            };
                            self.chunk_state.insert(delta.chunk_coord, cs);
                        }
                    }
                    _ if take_auth => {
                        self.emit_msg(
                            Destination::Peer(source),
                            WorldNetMessage::LoseAuthority {
                                chunk: delta.chunk_coord,
                                new_priority: priority,
                                new_authority: source,
                            },
                        );
                    }
                    _ => return,
                }
                self.owner_delta(source, &delta, priority);
            }
            WorldNetMessage::ChunkPacket { chunkpacket } => {
                for (delta, priority) in chunkpacket {
                    if !matches!(self.chunk_state.get(&delta.chunk_coord),
                        Some(ChunkState::Listening { authority, .. }) |
                        Some(ChunkState::WantToGetAuth { authority, .. }) if *authority == source) {
                        continue;
                    }
                    match self.chunk_state.get_mut(&delta.chunk_coord) {
                        Some(ChunkState::Listening { priority: pri, .. }) => {
                            *pri = priority;
                        }
                        Some(ChunkState::WantToGetAuth {
                            authority,
                            my_priority,
                            ..
                        }) => {
                            if priority <= *my_priority {
                                let cs = ChunkState::Listening {
                                    authority: *authority,
                                    priority,
                                };
                                self.chunk_state.insert(delta.chunk_coord, cs);
                            }
                        }
                        _ => continue,
                    }
                    self.owner_delta(source, &delta, priority);
                }
            }
            WorldNetMessage::ListenAuthorityRelinquished { chunk } => {
                self.pending_listen_snapshots.remove(&chunk);
                self.chunk_state.insert(chunk, ChunkState::UnloadPending);
            }
            WorldNetMessage::GetAuthorityFrom {
                chunk,
                current_authority,
            } => {
                if self.chunk_state.get(&chunk) != Some(&ChunkState::UnloadPending) {
                    debug!("Will request authority transfer");
                    self.pending_listen_snapshots.remove(&chunk);
                    self.pending_authority_transfers
                        .insert(chunk, current_authority);
                    self.chunk_state.insert(chunk, ChunkState::Transfer);
                    self.emit_msg(
                        Destination::Peer(current_authority),
                        WorldNetMessage::RequestAuthorityTransfer { chunk },
                    );
                } else {
                    self.emit_msg(
                        Destination::Host,
                        WorldNetMessage::RelinquishAuthority {
                            chunk,
                            chunk_data: None,
                            world_num: self.world_num,
                        },
                    );
                }
            }
            WorldNetMessage::RequestAuthorityTransfer { chunk } => {
                debug!("Got a request for authority transfer");
                let state = self.chunk_state.get(&chunk);
                if let Some(ChunkState::Authority { listeners, .. }) = state {
                    let chunk_data = self.outbound_model.get_chunk_data(chunk);
                    self.emit_msg(
                        Destination::Peer(source),
                        WorldNetMessage::TransferOk {
                            chunk,
                            chunk_data,
                            listeners: listeners.clone(),
                        },
                    );
                    self.chunk_state.insert(chunk, ChunkState::UnloadPending);
                    let chunk_data = self.outbound_model.get_chunk_data(chunk);
                    self.emit_msg(
                        Destination::Host,
                        WorldNetMessage::UpdateStorage {
                            chunk,
                            chunk_data,
                            world_num: self.world_num,
                            priority: None,
                        },
                    );
                } else {
                    self.emit_msg(
                        Destination::Peer(source),
                        WorldNetMessage::TransferFailed { chunk },
                    );
                }
            }
            WorldNetMessage::TransferOk {
                chunk,
                chunk_data,
                listeners,
            } => {
                if self.pending_authority_transfers.get(&chunk) != Some(&source)
                    || self.chunk_state.get(&chunk) != Some(&ChunkState::Transfer)
                {
                    debug!("Ignoring obsolete authority transfer for {chunk:?} from {source}");
                    return;
                }
                self.pending_authority_transfers.remove(&chunk);
                debug!("Transfer ok");
                if let Some(chunk_data) = chunk_data {
                    self.inbound_model.apply_chunk_data(chunk, &chunk_data);
                    self.outbound_model.apply_chunk_data(chunk, &chunk_data);
                }
                for listener in listeners.iter() {
                    self.emit_msg(
                        Destination::Peer(*listener),
                        WorldNetMessage::NotifyNewAuthority { chunk },
                    );
                }
                self.chunk_state.insert(
                    chunk,
                    ChunkState::Authority {
                        listeners,
                        priority: self.last_request_priority.remove(&chunk).unwrap_or(0),
                        new_authority: None,
                        invited: false,
                    },
                );
            }
            WorldNetMessage::TransferFailed { chunk } => {
                if self.pending_authority_transfers.get(&chunk) != Some(&source)
                    || self.chunk_state.get(&chunk) != Some(&ChunkState::Transfer)
                {
                    return;
                }
                self.pending_authority_transfers.remove(&chunk);
                debug!("Transfer failed, requesting authority normally");
                let priority = self
                    .last_request_priority
                    .get(&chunk)
                    .copied()
                    .unwrap_or(255);
                self.chunk_state.insert(
                    chunk,
                    ChunkState::RequestAuthority {
                        priority,
                        can_wait: true,
                    },
                );
                self.emit_msg(
                    Destination::Host,
                    WorldNetMessage::RelinquishAuthority {
                        chunk,
                        chunk_data: None,
                        world_num: self.world_num,
                    },
                );
            }
            WorldNetMessage::NotifyNewAuthority { chunk } => {
                debug!("Notified of new authority");
                let state = self.chunk_state.get_mut(&chunk);
                if let Some(ChunkState::Listening { authority, .. } | ChunkState::WantToGetAuth { authority, .. }) = state {
                    let previous = *authority;
                    *authority = source;
                    if let Some((owner, retry)) = self.pending_listen_snapshots.get_mut(&chunk)
                        && *owner == previous
                    {
                        *owner = source;
                        *retry = SnapshotRetry::new(self.world_num, retry.priority, Instant::now());
                    }
                } else {
                    debug!("Got notified of new authority, but not a listener");
                }
            }
        }
    }

    /// Should be called when player disconnects.
    /// This frees up any authority that player had.
    pub(crate) fn handle_peer_left(&mut self, source: OmniPeerId) {
        self.checks.disconnected(source);
        self.capture_active(Some(source));
        self.handoffs.remove_peer(source);
        self.map.forget(source);
        self.pending_chunk_snapshots
            .retain(|&(_, peer), _| peer != source);
        let lost_transfers: Vec<_> = self
            .pending_authority_transfers
            .iter()
            .filter_map(|(&chunk, peer)| (*peer == source).then_some(chunk))
            .collect();
        for chunk in lost_transfers {
            self.handle_msg(source, WorldNetMessage::TransferFailed { chunk });
        }
        let lost_listens: Vec<_> = self
            .pending_listen_snapshots
            .iter()
            .filter_map(|(&chunk, (peer, retry))| {
                (*peer == source).then_some((chunk, retry.priority))
            })
            .collect();
        for (chunk, priority) in lost_listens {
            self.pending_listen_snapshots.remove(&chunk);
            if matches!(
                self.chunk_state.get(&chunk),
                Some(ChunkState::WaitingForAuthority)
            ) {
                self.chunk_state.insert(
                    chunk,
                    ChunkState::RequestAuthority {
                        priority,
                        can_wait: true,
                    },
                );
            }
        }
        let mut to_remove = Vec::new();
        for (c, chunk) in self.chunk_state.iter_mut() {
            match chunk {
                ChunkState::RequestAuthority { .. } => {}
                ChunkState::WaitingForAuthority => {}
                ChunkState::Listening { authority, .. } => {
                    if authority == &source {
                        to_remove.push(*c)
                    }
                }
                ChunkState::Authority {
                    listeners,
                    new_authority,
                    ..
                } => {
                    if new_authority.map(|(p, _)| p == source).unwrap_or(false) {
                        *new_authority = None;
                    }
                    listeners.retain(|p| p != &source);
                }
                ChunkState::UnloadPending => {}
                ChunkState::Transfer => {}
                ChunkState::WantToGetAuth { authority, .. } => {
                    if authority == &source {
                        to_remove.push(*c)
                    }
                }
            }
        }
        for c in to_remove {
            self.chunk_state.remove(&c);
        }
        if !self.is_host {
            return;
        }
        let mut pending_messages = Vec::new();

        for (&chunk, peer) in self.authority_map.iter() {
            if peer.0 == source {
                info!("Removing authority from disconnected peer: {chunk:?}");
                pending_messages.push(WorldNetMessage::ListenAuthorityRelinquished { chunk });
            }
        }
        self.authority_map.retain(|_, peer| peer.0 != source);

        for message in pending_messages {
            self.emit_msg(Destination::Broadcast, message)
        }
    }

    pub(crate) fn cut_through_world(&mut self, x: i32, y_min: i32, y_max: i32, radius: i32) {
        let max_wiggle = 5;
        let interval = 300.0;

        let min_cx = (x - radius - max_wiggle).div_euclid(CHUNK_SIZE as i32);
        let max_cx = (x + radius + max_wiggle).div_euclid(CHUNK_SIZE as i32);
        let max_cy = y_max.div_euclid(CHUNK_SIZE as i32);
        let min_cy = y_min.div_euclid(CHUNK_SIZE as i32);
        let start = x - radius;
        let end = x + radius;

        let air_pixel = Pixel {
            flags: PixelFlags::Normal,
            material: 0,
        };
        let chunk_storage: Vec<(ChunkCoord, ChunkData)> = self
            .chunk_storage
            .clone()
            .into_par_iter()
            .filter(|(coord, _)| {
                min_cx <= coord.0 && max_cx >= coord.0 && coord.1 <= max_cy && coord.1 >= min_cy
            })
            .map(|(chunk_coord, chunk_encoded)| {
                let chunk_start_x = chunk_coord.0 * CHUNK_SIZE as i32;
                let chunk_end_x = chunk_start_x + CHUNK_SIZE as i32;
                let chunk_start_y = chunk_coord.1 * CHUNK_SIZE as i32;
                let mut chunk = Chunk::default();
                chunk_encoded.apply_to_chunk(&mut chunk);
                for in_chunk_y in 0..(CHUNK_SIZE as i32) {
                    let global_y = in_chunk_y + chunk_start_y;
                    let wiggle = -(global_y as f32 / interval * TAU).cos() * max_wiggle as f32;
                    let wiggle = wiggle.round() as i32;
                    let in_chunk_x_range = ((start + wiggle).clamp(chunk_start_x, chunk_end_x)
                        - chunk_start_x)
                        ..((end + wiggle).clamp(chunk_start_x, chunk_end_x) - chunk_start_x);
                    for in_chunk_x in in_chunk_x_range {
                        chunk.set_pixel(
                            (in_chunk_y as usize) * CHUNK_SIZE + (in_chunk_x as usize),
                            air_pixel,
                        );
                    }
                }
                (chunk_coord, chunk.to_chunk_data())
            })
            .collect();
        for entry in chunk_storage.into_iter() {
            self.map.changed(entry.0);
            self.chunk_storage.insert(entry.0, entry.1);
        }
    }

    // Local Lua wire order is x, previous x, y, previous y. CellEaterComponent
    // sends a float on movement but floors the initial circle. Use the same
    // footprint, reserving the legacy radius 12 for an omitted field only.
    pub(super) fn read_drill_line(
        &mut self,
        mut msg: std::str::SplitAsciiWhitespace<'_>,
    ) -> Option<()> {
        let x = msg.next()?.parse::<i32>().ok()?;
        let lx = msg.next()?.parse::<i32>().ok()?;
        let y = msg.next()?.parse::<i32>().ok()?;
        let ly = msg.next()?.parse::<i32>().ok()?;
        let radius = msg.next().unwrap_or("12").parse::<f64>().ok()?;
        if !(0.0..=f64::from(i32::MAX)).contains(&radius) {
            return None;
        }
        let r = radius.floor() as i32;
        // The world model computes both endpoints +/- radius and the delta in i32.
        for (a, b) in [(x, lx), (y, ly)] {
            a.min(b).checked_sub(r)?;
            a.max(b).checked_add(r)?;
            b.checked_sub(a)?.checked_abs()?.checked_add(r)?;
        }
        let chance = msg.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(100);
        self.cut_through_world_line(x, y, lx, ly, r, chance.min(100) as u8);
        Some(())
    }

    pub(crate) fn cut_through_world_line(
        &mut self,
        x: i32,
        y: i32,
        lx: i32,
        ly: i32,
        r: i32,
        chance: u8,
    ) {
        if chance == 0 {
            return;
        }
        let (min_cx, max_cx) = if x < lx {
            (
                (x - r).div_euclid(CHUNK_SIZE as i32),
                (lx + r).div_euclid(CHUNK_SIZE as i32),
            )
        } else {
            (
                (lx - r).div_euclid(CHUNK_SIZE as i32),
                (x + r).div_euclid(CHUNK_SIZE as i32),
            )
        };
        let (min_cy, max_cy) = if y < ly {
            (
                (y - r).div_euclid(CHUNK_SIZE as i32),
                (ly + r).div_euclid(CHUNK_SIZE as i32),
            )
        } else {
            (
                (ly - r).div_euclid(CHUNK_SIZE as i32),
                (y + r).div_euclid(CHUNK_SIZE as i32),
            )
        };

        let dmx = lx - x;
        let dmy = ly - y;
        if dmx == 0 && dmy == 0 {
            self.cut_through_world_circle(x, y, r, None, chance);
            return;
        }
        if dmx.abs() > 8 * 512 || dmy.abs() > 8 * 512 {
            warn!("unusually large cut, {} {} {} {} {}", x, y, lx, ly, r)
        }
        let dm2 = ((dmx.unsigned_abs() as u64 * dmx.unsigned_abs() as u64
            + dmy.unsigned_abs() as u64 * dmy.unsigned_abs() as u64) as f64)
            .recip();
        let air_pixel = Pixel {
            flags: PixelFlags::Normal,
            material: 0,
        };
        let close_check = max_cx == min_cx || max_cy == min_cy;
        // A narrow cut can cross a chunk without touching any of its corners.
        // Project its centre onto the line normal. Both sides are doubled
        // for even-sized chunks. Allow one extra pixel on each axis because
        // the final distance test truncates the projected point towards zero.
        let (nx, ny) = (-i128::from(dmy), i128::from(dmx));
        let span = CHUNK_SIZE as i128 - 1;
        let extent = (span + 2 * (i128::from(r) + 1)) * (nx.abs() + ny.abs());
        let rs = r as u64 * r as u64;
        let chunk_storage: Vec<(ChunkCoord, ChunkData, bool)> = (min_cx..=max_cx)
            .into_par_iter()
            .flat_map(|chunk_x| {
                (min_cy..=max_cy)
                    .into_par_iter()
                    .map(move |chunk_y| (chunk_x, chunk_y))
            })
            .filter(|&(chunk_x, chunk_y)| {
                if close_check {
                    return true;
                }
                let centre = |index: i32, origin: i32| {
                    2 * (i128::from(index) * CHUNK_SIZE as i128 - i128::from(origin)) + span
                };
                (centre(chunk_x, x) * nx + centre(chunk_y, y) * ny).abs() <= extent
            })
            .filter_map(|(chunk_x, chunk_y)| {
                let chunk_start_x = chunk_x * CHUNK_SIZE as i32;
                let chunk_start_y = chunk_y * CHUNK_SIZE as i32;
                self.drill_chunk(
                    ChunkCoord(chunk_x, chunk_y),
                    cut_span(chunk_start_x, x, lx, r),
                    cut_span(chunk_start_y, y, ly, r),
                    air_pixel,
                    drill::rolls(chance, rng()),
                    |icx, icy| {
                        let dcx = chunk_start_x + icx - x;
                        let dcy = chunk_start_y + icy - y;
                        let dx2 = dcx.unsigned_abs() as u64 * dmx.unsigned_abs() as u64;
                        let m = ((dx2 + dcy.unsigned_abs() as u64 * dmy.unsigned_abs() as u64)
                            as f64
                            * dm2)
                            .clamp(0.0, 1.0);
                        let dx = dcx.abs_diff((m * dmx as f64) as i32) as u64;
                        let dy = dcy.abs_diff((m * dmy as f64) as i32) as u64;
                        dx * dx + dy * dy <= rs
                    },
                )
            })
            .collect();
        for entry in chunk_storage.into_iter() {
            self.map.changed(entry.0);
            self.chunk_storage.insert(entry.0, entry.1);
            if entry.2 {
                self.is_storage_recent.insert(entry.0);
            }
        }
    }
    pub(crate) fn cut_through_world_circle(
        &mut self,
        x: i32,
        y: i32,
        r: i32,
        mat: Option<u16>,
        chance: u8,
    ) {
        if chance == 0 {
            return;
        }
        let (min_cx, max_cx) = (
            (x - r).div_euclid(CHUNK_SIZE as i32),
            (x + r).div_euclid(CHUNK_SIZE as i32),
        );
        let (min_cy, max_cy) = (
            (y - r).div_euclid(CHUNK_SIZE as i32),
            (y + r).div_euclid(CHUNK_SIZE as i32),
        );
        let air_pixel = Pixel {
            flags: PixelFlags::Normal,
            material: mat.unwrap_or(0),
        };
        let (chunkx, chunky) = (
            x.div_euclid(CHUNK_SIZE as i32),
            y.div_euclid(CHUNK_SIZE as i32),
        );
        let rs = r as u64 * r as u64;
        let chunk_storage: Vec<(ChunkCoord, ChunkData, bool)> = (min_cx..=max_cx)
            .into_par_iter()
            .flat_map(|chunk_x| {
                (min_cy..=max_cy)
                    .into_par_iter()
                    .map(move |chunk_y| (chunk_x, chunk_y))
            })
            .filter(|&(chunk_x, chunk_y)| {
                r <= CHUNK_SIZE as i32 || min_dist(x, y, chunkx, chunky, chunk_x, chunk_y) <= rs
            })
            .filter_map(|(chunk_x, chunk_y)| {
                let chunk_start_x = chunk_x * CHUNK_SIZE as i32;
                let chunk_start_y = chunk_y * CHUNK_SIZE as i32;
                self.drill_chunk(
                    ChunkCoord(chunk_x, chunk_y),
                    cut_span(chunk_start_x, x, x, r),
                    cut_span(chunk_start_y, y, y, r),
                    air_pixel,
                    drill::rolls(chance, rng()),
                    |icx, icy| {
                        let dx = (chunk_start_x + icx).abs_diff(x) as u64;
                        let dy = (chunk_start_y + icy).abs_diff(y) as u64;
                        dx * dx + dy * dy <= rs
                    },
                )
            })
            .collect();
        for entry in chunk_storage.into_iter() {
            self.map.changed(entry.0);
            self.chunk_storage.insert(entry.0, entry.1);
            if entry.2 {
                self.is_storage_recent.insert(entry.0);
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn _create_image(&self, image: &mut image::GrayImage, w: u32) {
        let mut working_chunk = Chunk::default();
        let mut last_co = ChunkCoord(i32::MIN, i32::MIN);
        for (i, px) in image.pixels_mut().enumerate() {
            let x = i % w as usize;
            let x = x as i32 - (w as i32 / 2);
            let y = i / w as usize;
            let y = y as i32 - (w as i32 / 2);
            let coord = ChunkCoord(
                x.div_euclid(CHUNK_SIZE as i32),
                y.div_euclid(CHUNK_SIZE as i32),
            );
            let icx = x.rem_euclid(CHUNK_SIZE as i32);
            let icy = y.rem_euclid(CHUNK_SIZE as i32);
            if last_co != coord {
                if let Some(c) = self.outbound_model.get_chunk_data(coord) {
                    c.apply_to_chunk(&mut working_chunk)
                } else if let Some(c) = self.chunk_storage.get(&coord) {
                    c.apply_to_chunk(&mut working_chunk)
                }
                last_co = coord
            }
            let p = icy as usize * CHUNK_SIZE + icx as usize;
            *px = image::Luma([
                ((working_chunk.pixel(p).material * 255) as usize / self.materials.len()) as u8
            ])
        }
    }
}
fn create_image(chunk: ChunkData, materials: &FxHashMap<u16, u32>) -> RgbaImage {
    let mut working_chunk = Chunk::default();
    chunk.apply_to_chunk(&mut working_chunk);
    let w = 128;
    let mut image = RgbaImage::new(w as u32, w as u32);
    for (i, px) in image.pixels_mut().enumerate() {
        let x = i % w as usize;
        let y = i / w as usize;
        let p = y * CHUNK_SIZE + x;
        let m = working_chunk.pixel(p);
        if m.flags != PixelFlags::Unknown
            && let Some(c) = materials.get(&m.material)
        {
            let a = (c >> 24) & 0xFFu32;
            let r = (c >> 16) & 0xFFu32;
            let g = (c >> 8) & 0xFFu32;
            let b = c & 0xFF;
            *px = image::Rgba([r as u8, g as u8, b as u8, a as u8])
        }
    }
    image
}
impl SaveStateEntry for FxHashMap<ChunkCoord, ChunkData> {
    const FILENAME: &'static str = "world_chunks";
    fn consistent(&self) -> bool {
        self.iter()
            .all(|(coord, data)| coord.valid() && data.valid())
    }
}
// A point on the clamped segment lies between the endpoints on each axis.
// Pixels farther than radius outside that interval cannot pass the distance
// test. Keep x-major traversal so probabilistic removal uses the same order.
fn cut_span(chunk_start: i32, a: i32, b: i32, radius: i32) -> std::ops::Range<i32> {
    let relative = |coordinate| i64::from(coordinate) - i64::from(chunk_start);
    let clip = |v: i64| v.clamp(0, CHUNK_SIZE as i64) as i32;
    let lo = relative(a.min(b)) - i64::from(radius);
    let hi = relative(a.max(b)) + i64::from(radius) + 1;
    clip(lo)..clip(hi)
}

fn min_dist(x: i32, y: i32, chunkx: i32, chunky: i32, chunk_x: i32, chunk_y: i32) -> u64 {
    let close_x = match chunkx.cmp(&chunk_x) {
        cmp::Ordering::Equal => x,
        cmp::Ordering::Greater => (chunk_x + 1) * CHUNK_SIZE as i32 - 1,
        cmp::Ordering::Less => chunk_x * CHUNK_SIZE as i32,
    };
    let close_y = match chunky.cmp(&chunk_y) {
        cmp::Ordering::Equal => y,
        cmp::Ordering::Greater => (chunk_y + 1) * CHUNK_SIZE as i32 - 1,
        cmp::Ordering::Less => chunk_y * CHUNK_SIZE as i32,
    };
    let dx = close_x.abs_diff(x) as u64;
    let dy = close_y.abs_diff(y) as u64;
    dx * dx + dy * dy
}
fn compute_atans(
    chunk_start_x: i32,
    chunk_start_y: i32,
    rays: f32,
    x_offset: i32,
    y_offset: i32,
) -> Vec<f32> {
    let mut result = Vec::with_capacity(CHUNK_SIZE * CHUNK_SIZE);
    for icy in 0..CHUNK_SIZE as i32 {
        let dy = chunk_start_y + icy - y_offset;
        let y = f32x8::splat(dy as f32);
        for icx in (0..CHUNK_SIZE as i32).step_by(8) {
            let dx = chunk_start_x + icx - x_offset;
            let x = f32x8::from([
                dx as f32,
                (dx + 1) as f32,
                (dx + 2) as f32,
                (dx + 3) as f32,
                (dx + 4) as f32,
                (dx + 5) as f32,
                (dx + 6) as f32,
                (dx + 7) as f32,
            ]);
            let atan_values = rays * (1.0 + y.atan2(x) / TAU);
            result.extend_from_slice(&atan_values.to_array());
        }
    }
    result
}
fn get_ray(r: u64) -> u64 {
    let c = r.saturating_mul(15708) / 10000; // tau/4
    (c - c % 8).clamp(1 << 4, 1 << 11)
}
/*#[cfg(test)]
#[test]
#[serial]
fn test_explosion_img() {
    let mut world = WorldManager::new(
        true,
        OmniPeerId(0),
        SaveState::new("/tmp/ew_tmp_save".parse().unwrap()),
    );
    world
        .materials
        .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid)));
    world
        .materials
        .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static)));
    world
        .materials
        .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static)));
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);
    let w = 48;
    for i in -w..w {
        for j in -w..w {
            if (-4..=-3).contains(&i) && (-4..=4).contains(&j) {
                //world.outbound_model.apply_chunk_data(ChunkCoord(i, j), &_brickwork.clone());
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            } else {
                world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
            }
        }
    }
    let pixels = (w * 2 * CHUNK_SIZE as i32) as u32;
    //let mut img = image::GrayImage::new(pixels, pixels);
    //world._create_image(&mut img, pixels);
    //img.save("/tmp/ew_tmp_save/img1.png").unwrap();

    let timer = std::time::Instant::now();
    world.cut_through_world_explosion(vec![
        ExplosionData::new(
            2 * CHUNK_SIZE as i32,
            -2 * CHUNK_SIZE as i32,
            1048,
            12,
            10_000_000,
            true,
            true,
            1,
            4,
        ),
        ExplosionData::new(
            -2 * CHUNK_SIZE as i32,
            2 * CHUNK_SIZE as i32,
            1048,
            12,
            10_000_000,
            true,
            true,
            1,
            4,
        ),
        ExplosionData::new(
            -4 * CHUNK_SIZE as i32,
            2 * CHUNK_SIZE as i32,
            1048,
            12,
            10_000_000,
            true,
            true,
            1,
            4,
        ),
        ExplosionData::new(
            -5 * CHUNK_SIZE as i32,
            -2 * CHUNK_SIZE as i32,
            1048,
            12,
            10_000_000,
            true,
            true,
            1,
            4,
        ),
        ExplosionData::new(
            -42 * CHUNK_SIZE as i32,
            -42 * CHUNK_SIZE as i32,
            1048,
            12,
            10_000_000,
            true,
            true,
            1,
            4,
        ),
    ]);
    println!("total img micros {}", timer.elapsed().as_micros());

    let mut img = image::GrayImage::new(pixels, pixels);
    world._create_image(&mut img, pixels);
    img.save("/tmp/ew_tmp_save/img_ex.png").unwrap();
}
#[cfg(test)]
#[test]
#[serial]
fn test_explosion_img_big() {
    let mut world = WorldManager::new(
        true,
        OmniPeerId(0),
        SaveState::new("/tmp/ew_tmp_save".parse().unwrap()),
    );
    world
        .materials
        .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid)));
    world
        .materials
        .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static)));
    world
        .materials
        .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static)));
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);
    let w = 20;
    for i in -w..w {
        for j in -w..w {
            if (-4..=-3).contains(&i) && (-4..=4).contains(&j) {
                //world.outbound_model.apply_chunk_data(ChunkCoord(i, j), &_brickwork.clone());
                world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
            } else {
                world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
            }
        }
    }
    //let mut img = image::GrayImage::new(pixels, pixels);
    //world._create_image(&mut img, pixels);
    //img.save("/tmp/ew_tmp_save/img1.png").unwrap();

    let timer = std::time::Instant::now();
    world.cut_through_world_explosion(vec![ExplosionData::new(
        0,
        0,
        4096,
        15,
        1_024_000_000,
        true,
        true,
        1,
        4,
    )]);
    let w = 48;
    let mut rng = rng();
    let mut iter = (-w..w)
        .flat_map(|i| (-w..w).map(|j| (i, j)).collect::<Vec<(i32, i32)>>())
        .collect::<Vec<(i32, i32)>>();
    iter.shuffle(&mut rng);
    for (i, j) in iter {
        let c = ChunkCoord(i, j);
        if let std::collections::hash_map::Entry::Vacant(e) = world.chunk_storage.entry(c) {
            e.insert(_brickwork.clone());
        }
        if world.has_pending_blast(c) {
            world.cut_through_world_explosion_chunk(c)
        }
    }
    println!("total img micros {}", timer.elapsed().as_micros());

    let pixels = (w * 2 * CHUNK_SIZE as i32) as u32;
    let mut img = image::GrayImage::new(pixels, pixels);
    world._create_image(&mut img, pixels);
    img.save("/tmp/ew_tmp_save/img_ex_bigger.png").unwrap();
}
#[cfg(test)]
#[test]
#[serial]
fn test_explosion_img_big_br() {
    let mut world = WorldManager::new(
        true,
        OmniPeerId(0),
        SaveState::new("/tmp/ew_tmp_save".parse().unwrap()),
    );
    world
        .materials
        .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid)));
    world
        .materials
        .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static)));
    world
        .materials
        .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static)));
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);
    let w = 20;
    for i in -w..w {
        for j in -w..w {
            if (4..=6).contains(&i) && (4..=6).contains(&j) {
                continue;
            }
            if (-4..=-3).contains(&i) && (-4..=4).contains(&j) {
                //world.outbound_model.apply_chunk_data(ChunkCoord(i, j), &_brickwork.clone());
                world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
            } else {
                world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
            }
        }
    }
    //let mut img = image::GrayImage::new(pixels, pixels);
    //world._create_image(&mut img, pixels);
    //img.save("/tmp/ew_tmp_save/img1.png").unwrap();

    let timer = std::time::Instant::now();
    world.cut_through_world_explosion(vec![ExplosionData::new(
        0,
        0,
        4096,
        15,
        256_000_000,
        true,
        true,
        1,
        4,
    )]);
    let w = 48;
    let mut rng = rng();
    let mut iter = (-w..w)
        .flat_map(|i| (-w..w).map(|j| (i, j)).collect::<Vec<(i32, i32)>>())
        .collect::<Vec<(i32, i32)>>();
    iter.shuffle(&mut rng);
    for (i, j) in iter {
        let c = ChunkCoord(i, j);
        if let std::collections::hash_map::Entry::Vacant(e) = world.chunk_storage.entry(c) {
            e.insert(if rng.random_bool(0.2) {
                _brickwork.clone()
            } else {
                _dirt.clone()
            });
        }
        if world.has_pending_blast(c) {
            world.cut_through_world_explosion_chunk(c)
        }
    }
    println!("total img micros {}", timer.elapsed().as_micros());

    let pixels = (w * 2 * CHUNK_SIZE as i32) as u32;
    let mut img = image::GrayImage::new(pixels, pixels);
    world._create_image(&mut img, pixels);
    img.save("/tmp/ew_tmp_save/img_ex_bigger_br.png").unwrap();
}
#[cfg(test)]
#[test]
#[serial]
fn test_explosion_img_big_empty() {
    let mut world = WorldManager::new(
        true,
        OmniPeerId(0),
        SaveState::new("/tmp/ew_tmp_save".parse().unwrap()),
    );
    world
        .materials
        .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid)));
    world
        .materials
        .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static)));
    world
        .materials
        .insert(2, (14, 2_000, CellType::Liquid(LiquidType::Static)));
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);

    let timer = std::time::Instant::now();
    world.cut_through_world_explosion(vec![ExplosionData::new(
        0,
        0,
        4096,
        15,
        2_000_000_000,
        true,
        true,
        1,
        4,
    )]);
    let w = 48;
    let mut rng = rng();
    let mut iter = (-w..w)
        .flat_map(|i| (-w..w).map(|j| (i, j)).collect::<Vec<(i32, i32)>>())
        .collect::<Vec<(i32, i32)>>();
    iter.shuffle(&mut rng);
    for (i, j) in iter {
        let c = ChunkCoord(i, j);
        if let std::collections::hash_map::Entry::Vacant(e) = world.chunk_storage.entry(c) {
            e.insert(if rng.random_bool(0.2) {
                _brickwork.clone()
            } else {
                _dirt.clone()
            });
        }
        if world.has_pending_blast(c) {
            world.cut_through_world_explosion_chunk(c)
        }
    }
    println!("total img micros {}", timer.elapsed().as_micros());

    let pixels = (w * 2 * CHUNK_SIZE as i32) as u32;
    let mut img = image::GrayImage::new(pixels, pixels);
    world._create_image(&mut img, pixels);
    img.save("/tmp/ew_tmp_save/img_ex_big.png").unwrap();
}
#[cfg(test)]
#[test]
#[serial]
fn test_explosion_large() {
    let mut world = WorldManager::new(
        true,
        OmniPeerId(0),
        SaveState::new("/tmp/ew_tmp_save".parse().unwrap()),
    );
    world.nice_terraforming = false;
    world
        .materials
        .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid)));
    world
        .materials
        .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static)));
    world
        .materials
        .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static)));
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);
    let w = 1024;
    for i in -w..w {
        for j in -w..w {
            world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
        }
    }
    //let mut img = image::GrayImage::new(pixels, pixels);
    //world._create_image(&mut img, pixels);
    //img.save("/tmp/ew_tmp_save/img1.png").unwrap();

    let timer = std::time::Instant::now();
    world.cut_through_world_explosion(vec![ExplosionData::new(
        0,
        0,
        65536,
        15,
        2_000_000_000,
        true,
        true,
        1,
        4,
    )]);
    println!("total large ex milli {}", timer.elapsed().as_millis());
}
#[cfg(test)]
#[test]
#[serial]
fn test_cut_img() {
    let mut world = WorldManager::new(
        true,
        OmniPeerId(0),
        SaveState::new("/tmp/ew_tmp_save".parse().unwrap()),
    );
    world
        .materials
        .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid)));
    world
        .materials
        .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static)));
    world
        .materials
        .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static)));
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);
    let w = 48;
    for i in -w..w {
        for j in -w..w {
            if (-4..=-3).contains(&i) && (-4..=4).contains(&j) {
                //world.outbound_model.apply_chunk_data(ChunkCoord(i, j), &_brickwork.clone());
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            } else {
                world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
            }
        }
    }
    let pixels = (w * 2 * CHUNK_SIZE as i32) as u32;

    let timer = std::time::Instant::now();
    world.cut_through_world(0, i32::MIN, 0, 128);
    println!("total img micros {}", timer.elapsed().as_micros());

    let mut img = image::GrayImage::new(pixels, pixels);
    world._create_image(&mut img, pixels);
    img.save("/tmp/ew_tmp_save/img_cut.png").unwrap();
}
#[cfg(test)]
#[test]
#[serial]
fn test_line_img() {
    let mut world = WorldManager::new(
        true,
        OmniPeerId(0),
        SaveState::new("/tmp/ew_tmp_save".parse().unwrap()),
    );
    world
        .materials
        .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid)));
    world
        .materials
        .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static)));
    world
        .materials
        .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static)));
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);
    let w = 24;
    for i in -w..w {
        for j in -w..w {
            if (-4..=-3).contains(&i) && (-4..=4).contains(&j) {
                //world.outbound_model.apply_chunk_data(ChunkCoord(i, j), &_brickwork.clone());
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            } else {
                world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
            }
        }
    }

    let timer = std::time::Instant::now();
    world.cut_through_world_line(
        128 * -50,
        128 * -50 + 512,
        128 * 50,
        128 * 50 + 512,
        128,
        98,
    );
    for i in 0..64 {
        let sx = 128 * -50;
        let sy = 128 * 50 + 512;
        world.cut_through_world_line(
            sx + (i - 1) * 100,
            sy - (i - 1) * 100,
            sx + i * 100,
            sy - i * 100,
            128,
            98,
        );
    }
    world.cut_through_world_line(0, 0, 126, 64, 20, 50);
    world.cut_through_world_line(100, 0, 226, -164, 20, 0);
    world.cut_through_world_line(-100, 0, 26, 164, 20, 100);
    println!("total img micros {}", timer.elapsed().as_micros());

    let w = 48;
    for i in -w..w {
        for j in -w..w {
            if (-24..24).contains(&j) && (-24..24).contains(&i) {
                continue;
            }
            let c = ChunkCoord(i, j);
            if let Some(ch) = world.chunk_storage.get(&c) {
                world
                    .outbound_model
                    .apply_chunk_data(c, &_brickwork.clone());
                world.outbound_model.apply_chunk_data(c, ch);
                world
                    .chunk_storage
                    .insert(c, world.outbound_model.get_chunk_data(c).unwrap().clone());
                world.outbound_model.forget_chunk(c);
            } else {
                world.chunk_storage.insert(c, _brickwork.clone());
            }
        }
    }
    let pixels = (w * 2 * CHUNK_SIZE as i32) as u32;

    let mut img = image::GrayImage::new(pixels, pixels);
    world._create_image(&mut img, pixels);
    img.save("/tmp/ew_tmp_save/img_line.png").unwrap();
}
#[cfg(test)]
#[test]
#[serial]
fn test_circ_img() {
    let mut world = WorldManager::new(
        true,
        OmniPeerId(0),
        SaveState::new("/tmp/ew_tmp_save".parse().unwrap()),
    );
    world
        .materials
        .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid)));
    world
        .materials
        .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static)));
    world
        .materials
        .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static)));
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);
    let w = 48;
    for i in -w..w {
        for j in -w..w {
            if (-4..=-3).contains(&i) && (-4..=4).contains(&j) {
                //world.outbound_model.apply_chunk_data(ChunkCoord(i, j), &_brickwork.clone());
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            } else {
                world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
            }
        }
    }
    let pixels = (w * 2 * CHUNK_SIZE as i32) as u32;

    let timer = std::time::Instant::now();
    world.cut_through_world_circle(0, 0, 540, None, 80);
    println!("total img micros {}", timer.elapsed().as_micros());

    let mut img = image::GrayImage::new(pixels, pixels);
    world._create_image(&mut img, pixels);
    img.save("/tmp/ew_tmp_save/img_circ.png").unwrap();
}
#[cfg(test)]
#[test]
#[serial]
fn test_explosion_img_big_many() {
    let mut world = WorldManager::new(
        true,
        OmniPeerId(0),
        SaveState::new("/tmp/ew_tmp_save".parse().unwrap()),
    );
    world
        .materials
        .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid)));
    world
        .materials
        .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static)));
    world
        .materials
        .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static)));
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);
    let w = 20;
    for i in -w..w {
        for j in -w..w {
            if i != -10 {
                if (-4..=-3).contains(&i) && (-4..=4).contains(&j) {
                    //world.outbound_model.apply_chunk_data(ChunkCoord(i, j), &_brickwork.clone());
                    world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
                } else {
                    world.chunk_storage.insert(ChunkCoord(i, j), _dirt.clone());
                }
            }
        }
    }

    //let mut img = image::GrayImage::new(pixels, pixels);
    //world._create_image(&mut img, pixels);
    //img.save("/tmp/ew_tmp_save/img1.png").unwrap();

    let timer = std::time::Instant::now();
    world.cut_through_world_explosion(vec![
        ExplosionData::new(
            0,
            0,
            128,
            15,
            100_000_000,
            true,
            true,
            1,
            4,
        );
        16
    ]);
    world.cut_through_world_explosion(vec![
        ExplosionData::new(1000, 5000, 128, 15, 100_000_000, true, true, 1, 4),
        ExplosionData::new(-1000, -5000, 128, 15, 100_000_000, true, true, 1, 4),
    ]);
    world.cut_through_world_explosion(vec![
        ExplosionData::new(0, 0, 4096, 15, 256_000_000, true, true, 1, 4),
        ExplosionData::new(128 * 48, 128 * 48, 4096, 15, 256_000_000, true, true, 1, 4),
    ]);
    world.cut_through_world_explosion(
        (-48..48)
            .flat_map(|a| (-48..48).map(|b| (a, b)).collect::<Vec<(i32, i32)>>())
            .map(|(a, b)| {
                ExplosionData::new(a * 128, b * 128, 64, 15, 256_000_000, true, true, 1, 4)
            })
            .collect(),
    );
    let w = 48;
    let mut rng = rng();
    let mut iter = (-w..w)
        .flat_map(|i| (-w..w).map(|j| (i, j)).collect::<Vec<(i32, i32)>>())
        .collect::<Vec<(i32, i32)>>();
    iter.shuffle(&mut rng);
    for (i, j) in iter {
        let c = ChunkCoord(i, j);
        if let std::collections::hash_map::Entry::Vacant(e) = world.chunk_storage.entry(c) {
            e.insert(if rng.random_bool(0.2) {
                _brickwork.clone()
            } else {
                _dirt.clone()
            });
        }
        if world.has_pending_blast(c) {
            world.cut_through_world_explosion_chunk(c)
        }
    }
    println!("total img micros {}", timer.elapsed().as_micros());

    let pixels = (w * 2 * CHUNK_SIZE as i32) as u32;
    let mut img = image::GrayImage::new(pixels, pixels);
    world._create_image(&mut img, pixels);
    img.save("/tmp/ew_tmp_save/img_ex_bigger_test.png").unwrap();
}*/
#[cfg(test)]
use crate::net::LiquidType;
use crate::net::world::world_model::chunk::PixelFlags;
#[cfg(test)]
use rand::seq::SliceRandom;
#[cfg(test)]
use serial_test::serial;
#[cfg(test)]
#[test]
#[serial]
fn test_explosion_perf() {
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);

    let mut total = 0;
    let iters = 64;
    for _ in 0..iters {
        let mut world = WorldManager::new(
            true,
            OmniPeerId(0),
            SaveState::new(
                std::env::temp_dir().join(format!("ew-world-perf-{}", std::process::id())),
            ),
        );
        world
            .materials
            .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid), 0));
        world
            .materials
            .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static), 0));
        world
            .materials
            .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static), 0));
        let w = 48;
        for i in -w..w {
            for j in -w..w {
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            }
        }
        let timer = std::time::Instant::now();
        world.cut_through_world_explosion(vec![
            ExplosionData::new(
                0,
                0,
                8,
                14,
                2_000_000_000,
                true,
                true,
                1,
                50
            );
            16
        ]);
        total += timer.elapsed().as_micros();
    }
    println!("total micros: {}", total / iters);
}
#[cfg(test)]
#[test]
#[serial]
fn test_explosion_perf_unloaded() {
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);

    let mut total = 0;
    let iters = 4;
    let mut n = 0;
    for _ in 0..iters {
        let mut world = WorldManager::new(
            true,
            OmniPeerId(0),
            SaveState::new(
                std::env::temp_dir().join(format!("ew-world-perf-{}", std::process::id())),
            ),
        );
        world
            .materials
            .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid), 0));
        world
            .materials
            .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static), 0));
        world
            .materials
            .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static), 0));
        let w = 4;
        for i in -w..w {
            for j in -w..w {
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            }
        }
        world.cut_through_world_explosion(vec![ExplosionData::new(
            0,
            0,
            1024,
            14,
            2_000_000_000,
            true,
            true,
            1,
            50,
        )]);
        let w = 8;
        let mut rng = rng();
        let mut iter = (-w..w)
            .flat_map(|i| (-w..w).map(|j| (i, j)).collect::<Vec<(i32, i32)>>())
            .collect::<Vec<(i32, i32)>>();
        iter.shuffle(&mut rng);
        for (i, j) in iter {
            let c = ChunkCoord(i, j);
            if let std::collections::hash_map::Entry::Vacant(e) = world.chunk_storage.entry(c) {
                e.insert(if rng.random_bool(0.2) {
                    _brickwork.clone()
                } else {
                    _dirt.clone()
                });
            }
            if world.has_pending_blast(c) {
                let timer = std::time::Instant::now();
                world.cut_through_world_explosion_chunk(c);
                total += timer.elapsed().as_micros();
                n += 1;
            }
        }
    }
    println!("total micros: {}", total / n);
}
#[cfg(test)]
#[test]
#[serial]
fn test_explosion_perf_large() {
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);

    let mut total = 0;
    let iters = 16;
    for _ in 0..iters {
        let mut world = WorldManager::new(
            true,
            OmniPeerId(0),
            SaveState::new(
                std::env::temp_dir().join(format!("ew-world-perf-{}", std::process::id())),
            ),
        );
        world
            .materials
            .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid), 0));
        world
            .materials
            .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static), 0));
        world
            .materials
            .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static), 0));
        let w = 48;
        for i in -w..w {
            for j in -w..w {
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            }
        }
        let timer = std::time::Instant::now();
        world.cut_through_world_explosion(vec![
            ExplosionData::new(
                0,
                0,
                380,
                14,
                2_000_000_000,
                true,
                true,
                1,
                50
            );
            4
        ]);
        total += timer.elapsed().as_micros();
    }
    println!("total micros: {}", total / iters);
}
#[cfg(test)]
#[test]
#[serial]
fn test_line_perf() {
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);

    let mut total = 0;
    let iters = 64;
    for _ in 0..iters {
        let mut world = WorldManager::new(
            true,
            OmniPeerId(0),
            SaveState::new(
                std::env::temp_dir().join(format!("ew-world-perf-{}", std::process::id())),
            ),
        );
        world
            .materials
            .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid), 0));
        world
            .materials
            .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static), 0));
        world
            .materials
            .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static), 0));
        let w = 48;
        for i in -w..w {
            for j in -w..w {
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            }
        }
        let timer = std::time::Instant::now();
        world.cut_through_world_line(0, 0, 64, 64, 64, 50);
        total += timer.elapsed().as_micros();
    }
    println!("total micros: {}", total / iters);
}

#[cfg(test)]
#[test]
#[serial]
fn test_circle_perf() {
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);

    let mut total = 0;
    let iters = 64;
    for _ in 0..iters {
        let mut world = WorldManager::new(
            true,
            OmniPeerId(0),
            SaveState::new(
                std::env::temp_dir().join(format!("ew-world-perf-{}", std::process::id())),
            ),
        );
        world
            .materials
            .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid), 0));
        world
            .materials
            .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static), 0));
        world
            .materials
            .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static), 0));
        let w = 48;
        for i in -w..w {
            for j in -w..w {
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            }
        }
        let timer = std::time::Instant::now();
        world.cut_through_world_circle(0, 0, 512, None, 80);
        total += timer.elapsed().as_micros();
    }
    println!("total micros: {}", total / iters);
}

#[cfg(test)]
#[test]
#[serial]
fn test_cut_perf() {
    let _dirt = ChunkData::new(1);
    let _brickwork = ChunkData::new(2);

    let mut total = 0;
    let iters = 64;
    for _ in 0..iters {
        let mut world = WorldManager::new(
            true,
            OmniPeerId(0),
            SaveState::new(
                std::env::temp_dir().join(format!("ew-world-perf-{}", std::process::id())),
            ),
        );
        world
            .materials
            .insert(0, (0, 100, CellType::Liquid(LiquidType::Liquid), 0));
        world
            .materials
            .insert(1, (6, 2000, CellType::Liquid(LiquidType::Static), 0));
        world
            .materials
            .insert(2, (14, 1_000_000, CellType::Liquid(LiquidType::Static), 0));
        let w = 48;
        for i in -w..w {
            for j in -w..w {
                world
                    .chunk_storage
                    .insert(ChunkCoord(i, j), _brickwork.clone());
            }
        }
        let timer = std::time::Instant::now();
        world.cut_through_world(0, i32::MIN, i32::MAX, 128);
        total += timer.elapsed().as_micros();
    }
    println!("total micros: {}", total / iters);
}

#[cfg(test)]
mod world_reset_authority_tests {
    use super::*;

    #[test]
    fn reset_discards_old_world_deferred_explosion_and_request_state() {
        let path = std::env::temp_dir().join(format!(
            "ew-world-authority-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let mut world = WorldManager::new(false, OmniPeerId(1), SaveState::new(&path));
        let chunk = ChunkCoord(2, 4);
        world.last_request_priority.insert(chunk, 2);
        world.nice_terraforming = true;
        world.cut_through_world_explosion(vec![ExplosionData::new(
            chunk.0 * CHUNK_SIZE as i32, chunk.1 * CHUNK_SIZE as i32, 180,
            12, 100, true, true, 1, 4,
        )]);
        assert!(world.has_pending_blast(chunk));

        world.reset();
        assert!(world.last_request_priority.is_empty());
        assert_eq!(world.partial.counts(), (0, 0));
        assert!(!world.has_pending_blast(chunk));
        drop(world);
        let _ = std::fs::remove_dir_all(path);
    }
}

#[cfg(test)]
mod snapshot_recovery_tests {
    use super::*;

    fn manager(host: bool) -> (WorldManager, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "ew-snapshot-recovery-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let world = WorldManager::new(host, OmniPeerId(1), SaveState::new(&path));
        (world, path)
    }

    fn due(world: &WorldManager, chunk: ChunkCoord, peer: OmniPeerId) -> Instant {
        world.pending_chunk_snapshots[&(chunk, peer)].next_retry
    }

    #[test]
    fn host_snapshot_retry_is_bounded_and_only_matching_owner_can_complete() {
        let (mut world, path) = manager(true);
        let chunk = ChunkCoord(2, 4);
        let peer = OmniPeerId(2);
        let incorrect_peer = OmniPeerId(3);
        world.nice_terraforming = true;
        world.cut_through_world_explosion(vec![ExplosionData::new(
            chunk.0 * CHUNK_SIZE as i32 + 40, chunk.1 * CHUNK_SIZE as i32 + 40,
            12, 12, 100, true, true, 0, 0,
        )]);
        assert!(world.has_pending_blast(chunk));
        world.handle_msg(
            peer,
            WorldNetMessage::RequestAuthority {
                chunk,
                priority: 7,
                can_wait: true,
            },
        );
        assert!(matches!(
            world.get_emitted_msgs().as_slice(),
            [MessageRequest {
                msg: WorldNetMessage::GetChunk { priority: 7, .. },
                ..
            }]
        ));
        world.handle_msg(
            peer,
            WorldNetMessage::UpdateStorage {
                chunk,
                chunk_data: None,
                world_num: 0,
                priority: Some(7),
            },
        );
        assert!(!world.authority_map.contains_key(&chunk));
        let when = due(&world, chunk, peer);
        world.retry_missing_snapshots(when - Duration::from_secs(1));
        assert!(world.get_emitted_msgs().is_empty());
        for _ in 0..SNAPSHOT_RETRY_COUNT {
            let when = due(&world, chunk, peer);
            world.retry_missing_snapshots(when);
            assert!(matches!(
                world.get_emitted_msgs().as_slice(),
                [MessageRequest {
                    msg: WorldNetMessage::GetChunk { priority: 7, .. },
                    ..
                }]
            ));
        }
        let when = due(&world, chunk, peer);
        world.retry_missing_snapshots(when);
        assert!(world.get_emitted_msgs().is_empty());

        for (src, world_num, priority) in [
            (incorrect_peer, 0, Some(7)),
            (peer, 1, Some(7)),
            (peer, 0, Some(8)),
        ] {
            world.handle_msg(
                src,
                WorldNetMessage::UpdateStorage {
                    chunk,
                    chunk_data: Some(ChunkData::new(9)),
                    world_num,
                    priority,
                },
            );
            assert!(!world.authority_map.contains_key(&chunk));
            assert!(!world.chunk_storage.contains_key(&chunk));
        }
        // A delayed but matching reply is still valid after retries exhaust.
        world.handle_msg(
            peer,
            WorldNetMessage::UpdateStorage {
                chunk,
                chunk_data: Some(ChunkData::new(5)),
                world_num: 0,
                priority: Some(7),
            },
        );
        assert_eq!(world.authority_map.get(&chunk), Some(&(peer, 7)));
        assert!(world.chunk_storage.contains_key(&chunk));
        assert!(world.pending_chunk_snapshots.is_empty());
        assert!(matches!(
            world.get_emitted_msgs().as_slice(),
            [MessageRequest {
                msg: WorldNetMessage::GotAuthority {
                    chunk_data: Some(_),
                    ..
                },
                ..
            }]
        ));
        drop(world);
        let _ = std::fs::remove_dir_all(path);
    }

    #[test]
    fn listen_snapshot_recovers_and_negative_response_keeps_local_terrain() {
        let (mut world, path) = manager(false);
        let chunk = ChunkCoord(5, 6);
        let host = OmniPeerId(2);
        let owner = OmniPeerId(3);
        let wrong = OmniPeerId(4);
        world
            .chunk_state
            .insert(chunk, ChunkState::WaitingForAuthority);
        world.last_request_priority.insert(chunk, 9);
        world
            .outbound_model
            .apply_chunk_data(chunk, &ChunkData::new(1));
        world.handle_msg(
            host,
            WorldNetMessage::AuthorityAlreadyTaken {
                chunk,
                authority: owner,
            },
        );
        assert!(matches!(world.get_emitted_msgs().as_slice(),
            [MessageRequest { dst: Destination::Peer(p), msg: WorldNetMessage::ListenRequest { .. }, .. }] if *p == owner));
        world.handle_msg(
            owner,
            WorldNetMessage::ListenInitialResponse {
                chunk,
                chunk_data: None,
                priority: 4,
            },
        );
        assert!(
            matches!(world.chunk_state.get(&chunk), Some(ChunkState::Listening { authority, .. }) if *authority == owner)
        );
        world.handle_msg(
            wrong,
            WorldNetMessage::ListenInitialResponse {
                chunk,
                chunk_data: Some(ChunkData::new(99)),
                priority: 4,
            },
        );
        assert!(world.inbound_model.get_chunk_data(chunk).is_none());
        let next = world.pending_listen_snapshots[&chunk].1.next_retry;
        world.retry_missing_snapshots(next);
        assert!(matches!(world.get_emitted_msgs().as_slice(),
            [MessageRequest { dst: Destination::Peer(p), msg: WorldNetMessage::ListenRequest { .. }, .. }] if *p == owner));
        world.handle_msg(owner, WorldNetMessage::UnloadChunk { chunk });
        assert!(world.outbound_model.get_chunk_data(chunk).is_some());
        assert!(world.get_emitted_msgs().is_empty());
        let next = world.pending_listen_snapshots[&chunk].1.next_retry;
        // Test fake monotonic clock may have advanced past real now.
        world.retry_missing_snapshots(next.max(world.next_snapshot_retry_scan));
        assert!(matches!(
            world.get_emitted_msgs().as_slice(),
            [MessageRequest {
                dst: Destination::Host,
                msg: WorldNetMessage::RequestAuthority { .. },
                ..
            }]
        ));
        world.handle_msg(
            host,
            WorldNetMessage::AuthorityAlreadyTaken {
                chunk,
                authority: owner,
            },
        );
        assert!(matches!(
            world.get_emitted_msgs().as_slice(),
            [MessageRequest {
                msg: WorldNetMessage::ListenRequest { .. },
                ..
            }]
        ));
        world.handle_msg(
            owner,
            WorldNetMessage::ListenInitialResponse {
                chunk,
                chunk_data: Some(ChunkData::new(2)),
                priority: 4,
            },
        );
        assert!(world.pending_listen_snapshots.is_empty());
        assert!(world.inbound_model.get_chunk_data(chunk).is_some());
        assert!(world.outbound_model.get_chunk_data(chunk).is_some());
        world.handle_msg(wrong, WorldNetMessage::UnloadChunk { chunk });
        assert!(
            matches!(world.chunk_state.get(&chunk), Some(ChunkState::Listening { authority, .. }) if *authority == owner)
        );
        drop(world);
        let _ = std::fs::remove_dir_all(path);
    }

    #[test]
    fn old_authority_cannot_overwrite_new_chunk_pixels() {
        let (mut world,path)=manager(false);
        let chunk=ChunkCoord(5,6);
        let owner=OmniPeerId(7);
        let obsolete=OmniPeerId(3);
        world.chunk_state.insert(chunk,ChunkState::Listening { authority: owner,priority: 4 });
        let delta=ChunkDelta::sparse_fixture(chunk,17,7);
        world.handle_msg(obsolete,WorldNetMessage::ChunkPacket{chunkpacket:vec![(delta.clone(),0)]});
        world.handle_msg(obsolete,WorldNetMessage::ListenUpdate{delta:delta.clone(),priority:0,take_auth:true});
        assert!(world.inbound_model.get_chunk_data(chunk).is_none());
        assert!(world.get_emitted_msgs().is_empty());
        world.handle_msg(owner,WorldNetMessage::ChunkPacket{chunkpacket:vec![(delta,4)]});
        assert!(world.inbound_model.get_chunk_data(chunk).is_some());
        assert!(matches!(world.chunk_state.get(&chunk),Some(ChunkState::Listening{authority,priority:4}) if *authority==owner));
        drop(world);let _=std::fs::remove_dir_all(path);
    }

    #[test]
    fn disconnect_and_world_reset_discard_only_obsolete_requests() {
        let (mut world, path) = manager(false);
        let chunk = ChunkCoord(3, 5);
        let owner = OmniPeerId(2);
        world
            .chunk_state
            .insert(chunk, ChunkState::WaitingForAuthority);
        world.last_request_priority.insert(chunk, 6);
        world.handle_msg(
            OmniPeerId(3),
            WorldNetMessage::AuthorityAlreadyTaken {
                chunk,
                authority: owner,
            },
        );
        world.get_emitted_msgs();
        world.handle_peer_left(owner);
        assert!(world.pending_listen_snapshots.is_empty());
        assert_eq!(
            world.chunk_state.get(&chunk),
            Some(&ChunkState::RequestAuthority {
                priority: 6,
                can_wait: true
            })
        );

        world
            .chunk_state
            .insert(chunk, ChunkState::WaitingForAuthority);
        world.handle_msg(
            OmniPeerId(3),
            WorldNetMessage::GetAuthorityFrom {
                chunk,
                current_authority: owner,
            },
        );
        assert_eq!(world.pending_authority_transfers.get(&chunk), Some(&owner));
        world.get_emitted_msgs();
        world.handle_peer_left(owner);
        assert!(world.pending_authority_transfers.is_empty());
        assert!(matches!(
            world.chunk_state.get(&chunk),
            Some(ChunkState::RequestAuthority { .. })
        ));
        assert!(matches!(
            world.get_emitted_msgs().as_slice(),
            [MessageRequest {
                msg: WorldNetMessage::RelinquishAuthority {
                    chunk_data: None,
                    ..
                },
                ..
            }]
        ));

        // Delayed transfer response must not reassign the chunk.
        world.handle_msg(
            owner,
            WorldNetMessage::TransferOk {
                chunk,
                chunk_data: Some(ChunkData::new(9)),
                listeners: Default::default(),
            },
        );
        assert!(matches!(
            world.chunk_state.get(&chunk),
            Some(ChunkState::RequestAuthority { .. })
        ));
        assert!(world.inbound_model.get_chunk_data(chunk).is_none());
        world
            .pending_chunk_snapshots
            .insert((chunk, owner), SnapshotRetry::new(0, 7, Instant::now()));
        world
            .pending_listen_snapshots
            .insert(chunk, (owner, SnapshotRetry::new(0, 7, Instant::now())));
        world.pending_authority_transfers.insert(chunk, owner);
        world.reset();
        assert!(world.pending_chunk_snapshots.is_empty());
        assert!(world.pending_listen_snapshots.is_empty());
        assert!(world.pending_authority_transfers.is_empty());
        drop(world);
        let _ = std::fs::remove_dir_all(path);
    }
}
