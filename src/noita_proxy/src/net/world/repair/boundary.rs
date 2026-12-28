//! Avoid handing the ground to a neighbour during a short hop. Losing
//! ownership just before touching down can leave edits underneath the
//! jumper where normal listener repair must not touch the terrain.
use super::*;

const GRACE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy)]
pub(super) struct Crossing {
    pub(super) previous: ChunkCoord,
    until: Instant,
    held: bool,
}

impl WorldManager {
    fn can_hold_ground(&self, chunk: ChunkCoord, now: Instant) -> bool {
        !self.is_notplayer
            && self.steady(chunk, self.my_peer_id)
            && self.nearby_body(chunk, now).is_some()
            && matches!(self.chunk_state.get(&chunk),
                Some(ChunkState::Authority { priority: 0, listeners, new_authority: None, invited: false })
                if !listeners.is_empty())
    }

    pub(in crate::net::world) fn observe_center(
        &mut self,
        to: (i32, i32),
        normal: bool,
        now: Instant,
    ) {
        if !normal || self.is_notplayer {
            self.checks.crossing = None;
            return;
        }
        if to == self.my_pos {
            return;
        }
        let adjacent = |c: ChunkCoord| c.0.abs_diff(to.0) <= 1 && c.1.abs_diff(to.1) <= 1;
        if let Some(edge) = self.checks.crossing.take() {
            if edge.previous == ChunkCoord(to.0, to.1) {
                if edge.held {
                    tracing::trace!(target:"foxy_terrain","returned to held area {} {}", to.0, to.1);
                }
            } else if edge.held
                && adjacent(edge.previous)
                && self.can_hold_ground(edge.previous, now)
            {
                // A second step around a corner must not restart the clock.
                self.checks.crossing = Some(edge);
                return;
            }
        }
        let previous = ChunkCoord(self.my_pos.0, self.my_pos.1);
        if adjacent(previous) && self.can_hold_ground(previous, now) {
            self.checks.crossing = Some(Crossing {
                previous,
                until: now + GRACE,
                held: false,
            });
        }
    }

    // Only defer the routine priority change, never pixels or an offer.
    pub(in crate::net::world) fn ground_priority(
        &mut self,
        chunk: ChunkCoord,
        priority: u8,
        now: Instant,
    ) -> u8 {
        if let Some(edge) = self.checks.crossing
            && edge.previous == chunk
        {
            if priority == 1 && now < edge.until && self.can_hold_ground(chunk, now) {
                if !edge.held {
                    tracing::trace!(target:"foxy_terrain","hold previous area {} {}", chunk.0, chunk.1);
                    self.checks.crossing = Some(Crossing { held: true, ..edge });
                }
                return 0;
            }
            self.checks.crossing = None;
        }
        priority
    }

    // Do not publish a cached priority on timeout. Ask the game about the
    // old centre once, on the same limited budget as other local reads.
    pub(in crate::net::world) fn expired_ground(&mut self, now: Instant) -> Option<ChunkCoord> {
        let edge = self.checks.crossing?;
        if now < edge.until {
            return None;
        }
        self.checks.crossing = None;
        (edge.held && self.can_hold_ground(edge.previous, now)).then_some(edge.previous)
    }
}
