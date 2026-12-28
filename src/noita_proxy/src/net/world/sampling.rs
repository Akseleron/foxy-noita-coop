//! Local terrain observations include ownership and player position, even
//! when the cell data itself is identical to the last sample.
use super::*;

// The Lua scheduler emits 0..4 areas per End. Buffer them until their
// run tag is known, so a stale local game cannot touch the new world.
const MAX_AREAS: usize = 16;
const MAX_RUNS: usize = 4 * 65536;
pub(super) const NO_POSITION: (i32, i32) = (i32::MIN / 2, i32::MIN / 2);

#[derive(Default)]
pub(super) struct LocalSamples {
    updates: Vec<NoitaWorldUpdate>,
    covered: FxHashSet<ChunkCoord>,
    runs: usize,
    invalid: bool,
}

impl LocalSamples {
    fn reject(&mut self, reason: &str) {
        if !self.invalid {
            warn!(
                reason,
                "Rejected local terrain batch before applying pixels"
            );
        }
        self.updates.clear();
        self.invalid = true;
    }
    fn clear(&mut self) {
        self.updates.clear();
        self.covered.clear();
        self.runs = 0;
        self.invalid = false;
    }
}

type Packets = FxHashMap<OmniPeerId, Vec<(ChunkDelta, u8)>>;

// Never accelerate arbitrary areas for a peer. An accepted listener's
// handoff request can advance one local sample. The ordinary scan continues
// to work if the queue fills, the area unloads or the game is paused.
#[derive(Default)]
pub(super) struct Resample {
    pending: std::collections::VecDeque<ChunkCoord>,
    next: Option<Instant>,
}

impl Resample {
    pub(super) fn request(&mut self, chunk: ChunkCoord) {
        if self.pending.len() < 16 && !self.pending.contains(&chunk) {
            self.pending.push_back(chunk);
        }
    }
}

impl WorldManager {
    pub(in crate::net) fn next_sample(&mut self, now: Instant) -> Option<String> {
        if self.early_samples.next.is_some_and(|t| t > now) {
            return None;
        }
        let chunk = self
            .next_requested_area(now)
            .or_else(|| self.expired_ground(now))?;
        self.early_samples.next = Some(now + Duration::from_millis(60));
        debug!(target:"foxy_terrain","request local area {} {}",chunk.0,chunk.1);
        Some(format!("{}:{}:{}", chunk.0, chunk.1, self.world_num))
    }

    fn next_requested_area(&mut self, now: Instant) -> Option<ChunkCoord> {
        while let Some(chunk) = self.early_samples.pending.pop_front() {
            let handoff = matches!(self.chunk_state.get(&chunk), Some(ChunkState::Authority {
                new_authority: Some((id, _)),
                invited: false,
                listeners,
                ..
            }) if listeners.contains(id));
            if handoff || self.can_sample_check(chunk, now) {
                return Some(chunk);
            }
        }
        None
    }

    pub(super) fn clear_sampling(&mut self) {
        self.early_samples = Resample::default();
        self.checks.reset();
        self.samples.clear();
        self.my_pos = NO_POSITION;
        self.cam_pos = NO_POSITION;
        self.is_notplayer = false;
    }

    pub(in crate::net) fn read_area(&mut self, data: &[u8]) {
        if self.samples.invalid {
            return;
        }
        if let Some(update) = NoitaWorldUpdate::load(data) {
            self.add_update(update);
        } else {
            self.samples.reject("malformed area");
        }
    }

    fn add_update(&mut self, update: NoitaWorldUpdate) {
        let local = &mut self.samples;
        if local.invalid {
            return;
        }
        if local.updates.len() >= MAX_AREAS || update.runs.len() > MAX_RUNS - local.runs {
            local.reject("missing End or oversized group");
            return;
        }
        local.runs += update.runs.len();
        local.updates.push(update);
    }

    pub(in crate::net) fn read_end(&mut self, data: &[u8]) {
        // Keep both the old one-field world number and the current position,
        // camera, form and world number. Never absorb a bad batch into the next.
        if let Some((&priority, fields)) = data.split_first()
            && fields.len() <= 96
            && let Ok(text) = std::str::from_utf8(fields)
        {
            let mut values = [0; 6];
            let mut count = 0;
            for field in text.split(':') {
                if let Some(slot) = values.get_mut(count)
                    && let Ok(v) = field.parse::<i32>()
                {
                    *slot = v;
                    count += 1;
                } else {
                    count = 0;
                    break;
                }
            }
            self.add_end(priority, &values[..count]);
        } else {
            self.add_end(0, &[]);
        }
    }

    pub(super) fn add_end(&mut self, priority: u8, pos: &[i32]) {
        if self.samples.invalid {
            self.samples.clear();
            return;
        }
        if priority > 16 || pos.last() != Some(&self.world_num) {
            self.samples.reject("unexpected world or priority");
            self.samples.clear();
            return;
        }
        let now = Instant::now();
        match pos {
            &[x, y, cx, cy, form, _]
                if ChunkCoord(x, y).valid()
                    && ChunkCoord(cx, cy).valid()
                    && matches!(form, 0 | 1) =>
            {
                self.observe_center(
                    (x, y),
                    form == 0 && x.abs_diff(cx) <= 2 && y.abs_diff(cy) <= 2,
                    now,
                );
                self.my_pos = (x, y);
                self.cam_pos = (cx, cy);
                self.is_notplayer = form == 1;
            }
            [_] => self.observe_center(self.my_pos, false, now),
            _ => {
                self.samples.reject("bad local position");
                self.samples.clear();
                return;
            }
        }
        let mut batch = mem::take(&mut self.samples);
        // An authoritative snapshot installed between samples is a new
        // baseline. Never echo it or give it the next area's priority.
        self.outbound_model.reset_change_tracking();
        self.surface_changes(&batch.updates, priority, now);
        for update in &batch.updates {
            let h = &update.header;
            let block = CHUNK_SIZE as i32;
            for cy in h.y.div_euclid(block)..=(h.y + i32::from(h.h)).div_euclid(block) {
                for cx in h.x.div_euclid(block)..=(h.x + i32::from(h.w)).div_euclid(block) {
                    batch.covered.insert(ChunkCoord(cx, cy));
                }
            }
            self.outbound_model
                .apply_noita_update(update, &mut self.is_storage_recent);
        }
        self.current_update = self.current_update.wrapping_add(1);
        let mut packets = Packets::default();
        for &chunk in &batch.covered {
            let dirty = self.outbound_model.updated_chunks().contains(&chunk);
            if dirty {
                self.local_cut_changes(chunk);
            }
            let effective = self.ground_priority(chunk, priority, now);
            self.chunk_observed(chunk, effective, dirty, &mut packets);
        }
        self.outbound_model.reset_change_tracking();
        for (peer, chunkpacket) in packets {
            self.emit_msg(
                Destination::Peer(peer),
                WorldNetMessage::ChunkPacket { chunkpacket },
            );
        }
        // Confirm only a complete observation, after queuing that End's
        // deltas in the same reliable stream. A partial touch cannot count.
        for &chunk in &batch.covered {
            let side = CHUNK_SIZE as i32;
            if batch.updates.iter().any(|update| {
                let h = &update.header;
                h.x == chunk.0 * side
                    && h.y == chunk.1 * side
                    && i32::from(h.w) + 1 == side
                    && i32::from(h.h) + 1 == side
            }) {
                self.terrain_sampled(chunk, priority, now);
            }
        }
        batch.clear();
        self.samples = batch;
    }

    fn chunk_observed(
        &mut self,
        chunk: ChunkCoord,
        priority: u8,
        dirty: bool,
        packets: &mut Packets,
    ) {
        let entry = self.chunk_state.entry(chunk).or_insert_with(|| {
            debug!("Created entry for {chunk:?}");
            ChunkState::RequestAuthority {
                priority,
                can_wait: true,
            }
        });
        let mut emit_queue = Vec::new();
        self.chunk_last_update.insert(chunk, self.current_update);
        match entry {
            ChunkState::RequestAuthority {
                priority: previous, ..
            } => *previous = priority,
            ChunkState::Listening {
                authority,
                priority: old,
            } if *old > priority => {
                let owner = *authority;
                *entry = ChunkState::WantToGetAuth {
                    authority: owner,
                    auth_priority: *old,
                    my_priority: priority,
                };
                emit_queue.push((
                    Destination::Peer(owner),
                    WorldNetMessage::LoseAuthority {
                        chunk,
                        new_priority: priority,
                        new_authority: self.my_peer_id,
                    },
                ));
            }
            ChunkState::WantToGetAuth {
                authority,
                auth_priority,
                my_priority,
            } if *my_priority != priority => {
                *my_priority = priority;
                if *auth_priority <= priority {
                    *entry = ChunkState::Listening {
                        authority: *authority,
                        priority: *auth_priority,
                    };
                } else {
                    emit_queue.push((
                        Destination::Peer(*authority),
                        WorldNetMessage::LoseAuthority {
                            chunk,
                            new_priority: priority,
                            new_authority: self.my_peer_id,
                        },
                    ));
                }
            }
            ChunkState::Authority {
                listeners,
                priority: previous,
                new_authority,
                invited,
            } => {
                let moved = *previous != priority;
                if moved {
                    *previous = priority;
                    emit_queue.push((
                        Destination::Host,
                        WorldNetMessage::ChangePriority { chunk, priority },
                    ));
                }
                let handoff =
                    new_authority.filter(|(peer, p)| *p < priority && listeners.contains(peer));
                let cancelled = handoff.is_none() && new_authority.is_some();
                if handoff.is_none() {
                    *new_authority = None;
                    *invited = false;
                }
                // Encode at most once per changed chunk, only for actual
                // listeners. A handoff can finish even on a silent solid wall.
                let offer = handoff.filter(|_| !*invited);
                if !listeners.is_empty() && (dirty || moved || cancelled || offer.is_some()) {
                    let delta = if dirty {
                        self.outbound_model.get_chunk_delta(chunk, false)
                    } else {
                        Some(ChunkDelta::unchanged(chunk))
                    };
                    if let Some(delta) = delta {
                        for &listener in listeners.iter() {
                            if offer.is_some_and(|(peer, _)| peer == listener) {
                                emit_queue.push((
                                    Destination::Peer(listener),
                                    WorldNetMessage::ListenUpdate {
                                        delta: delta.clone(),
                                        priority,
                                        take_auth: true,
                                    },
                                ));
                                *invited = true;
                            } else if dirty || moved || cancelled {
                                packets
                                    .entry(listener)
                                    .or_default()
                                    .push((delta.clone(), priority));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        for (dst, msg) in emit_queue {
            self.emit_msg(dst, msg);
        }
    }
}

#[cfg(test)]
mod tests;
