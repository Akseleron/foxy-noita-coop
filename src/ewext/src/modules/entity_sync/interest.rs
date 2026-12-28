use rustc_hash::FxHashSet;
use shared::des::INTEREST_REQUEST_RADIUS;
use shared::{PeerId, WorldPos, des::InterestRequest};
pub(crate) struct InterestTracker {
    radius_hysteresis: f64,
    x: f64,
    y: f64,
    interested_peers: FxHashSet<PeerId>,
    added_any: Vec<PeerId>,
    lost_interest: Vec<PeerId>,
}

impl InterestTracker {
    pub(crate) fn new(radius_hysteresis: f64) -> Self {
        assert!(radius_hysteresis > 0.0);
        Self {
            radius_hysteresis,
            x: 0.0,
            y: 0.0,
            interested_peers: Default::default(),
            lost_interest: Vec::with_capacity(4),
            added_any: Vec::with_capacity(4),
        }
    }

    pub(crate) fn set_center(&mut self, x: f64, y: f64) {
        self.x = x;
        self.y = y;
    }

    pub(crate) fn handle_interest_request(
        &mut self,
        peer: PeerId,
        request: InterestRequest,
        finishing_arena: Option<WorldPos>,
    ) {
        let rx = request.pos.x as f64;
        let ry = request.pos.y as f64;
        let radius = INTEREST_REQUEST_RADIUS;

        let dist_sq = (rx - self.x).powi(2) + (ry - self.y).powi(2);
        if dist_sq < (radius as f64).powi(2) && self.interested_peers.insert(peer) {
            self.added_any.push(peer);
        }

        if dist_sq > ((radius as f64) + self.radius_hysteresis).powi(2) {
            // Until the existing death coroutine issues KillEntity, a viewer
            // still at the arena needs its original body. Otherwise it sees
            // ExitedInterest and a brief fresh XML spawn via DeadEntities.
            // Never subscribe a new viewer solely for the dying boss.
            if finishing_arena.is_some_and(|p| {
                (rx - p.x as f64).powi(2) + (ry - p.y as f64).powi(2) <= (radius as f64).powi(2)
            }) || !self.interested_peers.remove(&peer)
            {
                return;
            }
            self.lost_interest.push(peer);
        }
    }

    pub(crate) fn got_any_new_interested(&mut self) -> Vec<PeerId> {
        std::mem::take(&mut self.added_any)
    }

    /// Hands over the queue the way `got_any_new_interested` does, rather than
    /// lending out a `Drain`: the caller sends a message per peer, and a `Drain`
    /// dropped on the first failed send would take every peer behind it with it.
    pub(crate) fn drain_lost_interest(&mut self) -> Vec<PeerId> {
        std::mem::take(&mut self.lost_interest)
    }

    pub(crate) fn remove_peer(&mut self, peer: PeerId) {
        self.interested_peers.remove(&peer);
        self.added_any.retain(|p| p != &peer);
        self.lost_interest.retain(|p| p != &peer);
    }

    pub(crate) fn iter_interested(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.interested_peers.iter().copied()
    }

    pub(crate) fn contains(&self, peer_id: PeerId) -> bool {
        self.interested_peers.contains(&peer_id)
    }

    pub(crate) fn reset_interest_for(&mut self, source: PeerId) {
        // No need to count peer as "lost_interest" in this case.
        self.interested_peers.remove(&source);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_existing_viewers_at_the_dying_boss_keep_their_interest() {
        let mut tracker = InterestTracker::new(512.0);
        let arena = WorldPos { x: 3546, y: 13009 };
        let request = InterestRequest { pos: arena };
        let viewer = PeerId(17);
        let other = PeerId(18);
        let stranger = PeerId(19);
        tracker.set_center(3546.0, 13009.0);
        for id in [viewer, other] {
            tracker.handle_interest_request(id, request.clone(), None);
        }
        assert_eq!(tracker.got_any_new_interested(), vec![viewer, other]);
        tracker.set_center(227.0, -79.0);
        for id in [viewer, stranger] {
            tracker.handle_interest_request(id, request.clone(), Some(arena));
        }
        tracker.handle_interest_request(
            other,
            InterestRequest {
                pos: WorldPos {
                    x: i32::MAX,
                    y: i32::MIN,
                },
            },
            Some(arena),
        );
        assert!(tracker.contains(viewer));
        assert!(!tracker.contains(stranger));
        assert!(tracker.got_any_new_interested().is_empty());
        assert_eq!(tracker.drain_lost_interest(), vec![other]);
        tracker.handle_interest_request(viewer, request, None);
        assert_eq!(tracker.drain_lost_interest(), vec![viewer]);
    }
}
