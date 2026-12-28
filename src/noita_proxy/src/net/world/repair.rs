//! Sparse recovery of missed terrain writes in a listener's game.
//!
//! The ordinary delta stream preserves concurrent local edits. When a stable
//! gap or a proven missed removal survives repeated samples, ask the owner
//! to certify their next full sample. No remote cell values are accepted via
//! this path. Only an exact match to the ordered inbound model is useful.
use super::*;
use crate::net::LiquidType;
use world_model::chunk::{CompactPixel, PixelFlags};

mod boundary;
mod cuts;
mod moss;

fn air() -> CompactPixel {
    Pixel {
        material: 0,
        flags: PixelFlags::Normal,
    }
    .to_compact()
}

fn is_static(p: Pixel, materials: &FxHashMap<u16, (u32, u32, CellType, u32)>) -> bool {
    // Fluid is the historical name for the raw is_static flag. Verify
    // the material too, excluding liquids, sand, fire and rigid bodies.
    p.material != 0
        && p.flags == PixelFlags::Fluid
        && matches!(
            materials.get(&p.material),
            Some((_, _, CellType::Liquid(LiquidType::Static), _))
        )
}

struct Body {
    origin: (i32, i32),
    at: (i32, i32),
}
impl Body {
    fn close(&self, i: usize) -> bool {
        let px = self.origin.0 + (i % CHUNK_SIZE) as i32;
        let py = self.origin.1 + (i / CHUNK_SIZE) as i32;
        px.abs_diff(self.at.0) <= 32 && py.abs_diff(self.at.1) <= 32
    }
}

const LIMIT: usize = 8;
const REGULAR_CELLS: usize = 16;
const MAX_CELLS: usize = 4096;
const TICK: Duration = Duration::from_millis(800);
const CONTROL_INTERVAL: Duration = Duration::from_millis(500);
const MAX_WAIT: Duration = Duration::from_secs(4);
const COOLDOWN: Duration = Duration::from_secs(12);

type Mask = Vec<(u16, CompactPixel)>;

#[derive(Default)]
pub(super) struct Checks {
    crossing: Option<boundary::Crossing>,
    surface: Option<moss::Surface>,
    enabled: bool,
    position: Option<(i32, i32, Instant)>,
    candidates: FxHashMap<ChunkCoord, Candidate>,
    views: FxHashMap<ChunkCoord, cuts::View>,
    responding: FxHashMap<ChunkCoord, Response>,
    last_ticket: u64,
    next_probe: Option<Instant>,
    next_response: Option<Instant>,
}

struct Response {
    listener: OmniPeerId,
    ticket: u64,
    deadline: Instant,
}

struct Candidate {
    owner: OmniPeerId,
    mask: Mask,
    moss: bool,
    phase: Phase,
    until: Instant,
    next_sample: Instant,
}

#[derive(Clone, Copy)]
enum Phase {
    Observe { count: u8, due: Instant },
    Asked(u64),
    Verify([u8; 16]),
    Cooldown,
}

impl Candidate {
    fn new(owner: OmniPeerId, mask: Mask, moss: bool, now: Instant) -> Self {
        Self {
            owner,
            mask,
            moss,
            phase: Phase::Observe {
                count: 1,
                due: now + TICK,
            },
            until: now + MAX_WAIT,
            next_sample: now + TICK,
        }
    }

    fn rest(&mut self, now: Instant) {
        self.phase = Phase::Cooldown;
        self.until = now + COOLDOWN;
        self.mask = Vec::new();
    }

    fn wants_sample(&self) -> bool {
        matches!(self.phase, Phase::Observe { .. } | Phase::Verify(_))
    }
}

impl Checks {
    // A reattached local game may still have the same peers and world.
    // Avoid reusing a ticket from a previous subscription.
    pub(super) fn reset(&mut self) {
        self.position = None;
        self.crossing = None;
        self.candidates.clear();
        self.views.clear();
        self.responding.clear();
    }

    pub(super) fn forget(&mut self, chunk: ChunkCoord) {
        if self.crossing.is_some_and(|c| c.previous == chunk) {
            self.crossing = None;
        }
        self.candidates.remove(&chunk);
        self.views.remove(&chunk);
        self.responding.remove(&chunk);
    }

    pub(super) fn unsubscribe(&mut self, chunk: ChunkCoord, source: OmniPeerId) {
        if self
            .responding
            .get(&chunk)
            .is_some_and(|r| r.listener == source)
        {
            self.responding.remove(&chunk);
        }
    }

    pub(super) fn disconnected(&mut self, source: OmniPeerId) {
        self.crossing = None;
        self.responding.retain(|_, r| r.listener != source);
        self.candidates.retain(|_, c| c.owner != source);
        self.views.retain(|_, v| v.owner != source);
    }

    pub(super) fn poll(&mut self, queue: &mut sampling::Resample, now: Instant) {
        self.responding.retain(|_, r| now < r.deadline);
        self.views.retain(|_, v| v.recent(now));
        self.candidates.retain(|&chunk, c| {
            if now >= c.until {
                if matches!(c.phase, Phase::Asked(_) | Phase::Verify(_)) {
                    c.rest(now);
                } else {
                    return false;
                }
            }
            if c.wants_sample() && now >= c.next_sample {
                queue.request(chunk);
                c.next_sample = now + TICK;
            }
            true
        });
    }
}

impl WorldManager {
    pub(in crate::net) fn track_body(&mut self, x: i32, y: i32, now: Instant) {
        self.checks.position = Some((x, y, now));
    }

    pub(in crate::net) fn allow_terrain_checks(&mut self, enabled: bool) {
        if !enabled && self.checks.enabled {
            self.checks.reset();
        }
        self.checks.enabled = enabled;
    }

    fn steady(&self, chunk: ChunkCoord, owner: OmniPeerId) -> bool {
        self.checks.enabled
            && !self.is_storage_recent.contains(&chunk)
            && !self.pending_authority_transfers.contains_key(&chunk)
            && !self.pending_listen_snapshots.contains_key(&chunk)
            && self.handoffs.returning(chunk).is_none()
            && (!self.is_host || self.owns(chunk, owner))
    }

    fn listening_to(&self, chunk: ChunkCoord) -> Option<OmniPeerId> {
        let ChunkState::Listening { authority, .. } = self.chunk_state.get(&chunk)? else {
            return None;
        };
        (self.steady(chunk, *authority) && *authority != self.my_peer_id && !self.is_notplayer)
            .then_some(*authority)
    }

    fn can_respond(&self, chunk: ChunkCoord, listener: OmniPeerId) -> bool {
        self.steady(chunk, self.my_peer_id)
            && listener != self.my_peer_id
            && matches!(self.chunk_state.get(&chunk),
                Some(ChunkState::Authority { listeners, new_authority: None, invited: false, .. })
                if listeners.contains(&listener))
    }

    pub(super) fn can_sample_check(&self, chunk: ChunkCoord, now: Instant) -> bool {
        self.checks
            .responding
            .get(&chunk)
            .is_some_and(|r| r.deadline > now && self.can_respond(chunk, r.listener))
            || self.checks.candidates.get(&chunk).is_some_and(|c| {
                c.until > now && c.wants_sample() && self.listening_to(chunk) == Some(c.owner)
            })
    }

    pub(super) fn request_terrain_check(
        &mut self,
        chunk: ChunkCoord,
        source: OmniPeerId,
        ticket: u64,
        now: Instant,
    ) {
        if ticket == 0
            || !self.can_respond(chunk, source)
            || self.checks.next_response.is_some_and(|t| t > now)
            || self.checks.responding.len() >= LIMIT
            || self.checks.responding.contains_key(&chunk)
            || self
                .checks
                .responding
                .values()
                .any(|r| r.listener == source)
        {
            return;
        }
        self.checks.next_response = Some(now + CONTROL_INTERVAL);
        self.checks.responding.insert(
            chunk,
            Response {
                listener: source,
                ticket,
                deadline: now + MAX_WAIT,
            },
        );
        self.early_samples.request(chunk);
    }

    fn certify(&mut self, chunk: ChunkCoord, response: Response, now: Instant) {
        if now >= response.deadline || !self.can_respond(chunk, response.listener) {
            return;
        }
        if let Some(digest) = self
            .outbound_model
            .chunk(chunk)
            .and_then(Chunk::fingerprint)
        {
            self.emit_msg(
                Destination::Peer(response.listener),
                WorldNetMessage::ConfirmTerrain {
                    chunk,
                    ticket: response.ticket,
                    digest,
                },
            );
        }
    }

    pub(super) fn confirm_terrain(
        &mut self,
        chunk: ChunkCoord,
        source: OmniPeerId,
        ticket: u64,
        digest: [u8; 16],
        now: Instant,
    ) {
        if self.listening_to(chunk) != Some(source) {
            return;
        }
        let Some(c) = self.checks.candidates.get_mut(&chunk) else {
            return;
        };
        if c.owner != source || !matches!(c.phase, Phase::Asked(id) if id==ticket) || now >= c.until
        {
            return;
        }
        if self.inbound_model.chunk(chunk).and_then(Chunk::fingerprint) != Some(digest) {
            c.rest(now);
            return;
        }
        // The reply itself must never trigger a write. Re-read the local
        // engine first, then check that neither side changed in between.
        c.phase = Phase::Verify(digest);
        c.next_sample = now;
    }

    fn nearby_body(&self, chunk: ChunkCoord, now: Instant) -> Option<Body> {
        let (x, y, seen) = self.checks.position?;
        let span = CHUNK_SIZE as i32;
        if now.saturating_duration_since(seen) > Duration::from_secs(2)
            || chunk.0.abs_diff(x.div_euclid(span)) > 1
            || chunk.1.abs_diff(y.div_euclid(span)) > 1
            || !chunk.valid()
        {
            return None;
        }
        Some(Body {
            at: (x, y),
            origin: (chunk.0 * span, chunk.1 * span),
        })
    }

    fn missing(&self, chunk: ChunkCoord, now: Instant) -> Option<(Mask, bool)> {
        let body = self.nearby_body(chunk, now)?;
        let local = self.outbound_model.chunk(chunk)?;
        let owner = self.inbound_model.chunk(chunk)?;
        if local.same_grid(owner) || self.materials.is_empty() {
            return None;
        }
        let air = air();
        let mut mask = Vec::new();
        let view = self.checks.views.get(&chunk);
        let surface = self
            .surface_types()
            .filter(|_| view.is_some_and(|v| v.next_growth.is_none_or(|t| now >= t)));
        let mut cover = Vec::new();
        // Long cuts and liquids often leave hundreds of equal candidates.
        // Reuse only the material classification inside this one immutable
        // scan. Support, proximity and the repair limit remain per cell.
        let (mut previous, mut solid) = (air, false);
        for i in local.air_gaps(owner, air) {
            let pixel = owner.compact_pixel(i);
            if pixel != previous {
                solid = is_static(Pixel::from_compact(pixel), &self.materials);
                previous = pixel;
            }
            if !solid {
                if cover.len() < moss::LIMIT_PER_CHUNK
                    && surface.is_some_and(|s| s.absent(i, local, owner))
                    && !body.close(i)
                {
                    cover.push((i as u16, pixel));
                }
                continue;
            }
            // Do not wall the local player in, even with a partial repair.
            if body.close(i) || mask.len() >= MAX_CELLS {
                return None;
            }
            mask.push((i as u16, pixel));
        }
        if let Some(view) = view {
            view.append_pending(&mut mask, owner);
        }
        if !mask.is_empty() {
            let ready = view.and_then(|v| v.next_solid).is_none_or(|t| now >= t);
            return (ready && mask.len() <= MAX_CELLS).then_some((mask, false));
        }
        if surface.is_some()
            && let Some(view) = view
        {
            view.append_growth(&mut cover);
        }
        (!cover.is_empty()).then_some((cover, true))
    }

    // Explicit trace mode only. No dumps of level data or peer identifiers.
    // Count differences in both directions even when safety stops a repair.
    fn trace_sample(&self, chunk: ChunkCoord, priority: u8) {
        if priority > 1 {
            return;
        }
        let role = match self.chunk_state.get(&chunk) {
            Some(ChunkState::Authority { .. }) => "owner",
            Some(ChunkState::Listening { .. }) => "listener",
            _ => "changing",
        };
        let Some(local) = self.outbound_model.chunk(chunk) else {
            return;
        };
        let Some(owner) = self.inbound_model.chunk(chunk) else {
            return;
        };
        if local.same_grid(owner) {
            return;
        }
        let static_rock = |p: Pixel| is_static(p, &self.materials);
        let mut missing = 0;
        let mut extra = 0;
        let mut close = 0;
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            if local.compact_pixel(i) == owner.compact_pixel(i) {
                continue;
            }
            let a = local.pixel(i);
            let b = owner.pixel(i);
            if static_rock(a) && b.material == 0 && b.flags == PixelFlags::Normal {
                extra += 1;
            } else if static_rock(b) && a.material == 0 && a.flags == PixelFlags::Normal {
                missing += 1;
            } else {
                continue;
            }
            if let Some((x, y, _)) = self.checks.position {
                let px = chunk.0 * CHUNK_SIZE as i32 + (i % CHUNK_SIZE) as i32;
                let py = chunk.1 * CHUNK_SIZE as i32 + (i / CHUNK_SIZE) as i32;
                if px.abs_diff(x) <= 32 && py.abs_diff(y) <= 32 {
                    close += 1;
                }
            }
        }
        tracing::trace!(target:"foxy_terrain","view {} {} role={} priority={} ready={} missing={} extra={} near={}",
            chunk.0, chunk.1,role,priority,self.listening_to(chunk).is_some(),missing,extra,close);
    }

    pub(super) fn terrain_sampled(&mut self, chunk: ChunkCoord, priority: u8, now: Instant) {
        if tracing::enabled!(target:"foxy_terrain",tracing::Level::TRACE) {
            self.trace_sample(chunk, priority);
        }
        if !self.checks.enabled {
            return;
        }
        if let Some(response) = self.checks.responding.remove(&chunk) {
            self.certify(chunk, response, now);
        }
        let Some(owner) = self.listening_to(chunk).filter(|_| priority <= 1) else {
            self.checks.candidates.remove(&chunk);
            self.checks.views.remove(&chunk);
            return;
        };
        self.observe_view(chunk, owner, now);
        let old = self.checks.candidates.get(&chunk);
        if old.is_none() && self.checks.candidates.len() >= LIMIT {
            return;
        }
        let cooldown =
            old.filter(|c| c.owner == owner && matches!(c.phase, Phase::Cooldown) && now < c.until);
        if let Some(c) = cooldown {
            let Some(view) = self.checks.views.get_mut(&chunk) else {
                return;
            };
            // Keep each cooldown even when a different repair starts.
            // Only a new, directly witnessed sprout can interrupt the
            // ordinary backoff. Never spend a probe on the same scar.
            if c.moss {
                view.next_growth = Some(c.until);
            } else if view.saw_new_growth() {
                view.next_solid = Some(c.until);
            } else {
                return;
            }
        }
        // Never delay an ordinary stone repair for a changing surface.
        // Track the two classes separately even if both would write air.
        let Some((mask, moss)) = self.missing(chunk, now) else {
            if cooldown.is_none() {
                self.checks.candidates.remove(&chunk);
            }
            return;
        };
        if !old
            .is_some_and(|c| c.owner == owner && now < c.until && c.moss == moss && c.mask == mask)
        {
            self.checks
                .candidates
                .insert(chunk, Candidate::new(owner, mask, moss, now));
            return;
        }
        let Some(c) = self.checks.candidates.get_mut(&chunk) else {
            return;
        };
        match c.phase {
            Phase::Observe { count, due } if now >= due => {
                // A drill crossing a chunk boundary can leave fewer than
                // 16 missing cells on each side. Require an extra unchanged
                // sample for small gaps before spending a shared probe slot.
                // Retried removals are appended after missing solids.
                let cuts = mask.last().is_some_and(|&(_, p)| p == air());
                let required = if mask.len() < REGULAR_CELLS || cuts || moss {
                    4
                } else {
                    3
                };
                let count = count.saturating_add(1);
                if count < required || self.checks.next_probe.is_some_and(|t| t > now) {
                    c.phase = Phase::Observe {
                        count,
                        due: now + TICK,
                    };
                    c.next_sample = now + TICK;
                    return;
                }
                let Some(ticket) = self.checks.last_ticket.checked_add(1) else {
                    return;
                };
                self.checks.last_ticket = ticket;
                self.checks.next_probe = Some(now + CONTROL_INTERVAL);
                c.phase = Phase::Asked(ticket);
                c.until = now + MAX_WAIT;
                self.emit_msg(
                    Destination::Peer(owner),
                    WorldNetMessage::ProbeTerrain { chunk, ticket },
                );
            }
            Phase::Verify(digest) => {
                if self.inbound_model.chunk(chunk).and_then(Chunk::fingerprint) == Some(digest) {
                    self.inbound_model.reassert(chunk, &mask);
                    if let Some(view) = self.checks.views.get_mut(&chunk) {
                        if moss {
                            view.consumed_growth(&mask, now);
                        } else {
                            view.consumed();
                        }
                    }
                    if moss {
                        debug!(target:"foxy_terrain","confirmed moss {} {} pixels={}",chunk.0,chunk.1,mask.len());
                        self.checks.candidates.remove(&chunk);
                        return;
                    }
                    debug!(target:"foxy_terrain","confirmed repair {} {} pixels={}",chunk.0,chunk.1,mask.len());
                }
                c.rest(now);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
