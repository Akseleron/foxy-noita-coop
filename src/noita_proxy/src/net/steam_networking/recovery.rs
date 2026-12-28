//! Recover a guest whose Steam lobby still looks populated after a total
//! transport outage. Never replace a live connection or invent a departure.
use super::*;

pub(super) const MEMBER_GRACE: Duration = Duration::from_secs(15 * 60);
const CHECK: Duration = Duration::from_millis(500);
const WAIT_FOR_P2P: Duration = Duration::from_secs(16);
const MIN_REJOIN: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct PathWatch {
    due: Option<Instant>,
    host_seen: bool,
    isolated: Option<Instant>,
    offline: bool,
    requested: bool,
    unverified: bool,
    owner_changed: bool,
    last_join: Option<Instant>,
}

impl PathWatch {
    // A real promotion is rare and more informative than a timer tick.
    // Re-sample immediately, including when a first host path lasts <500 ms.
    pub(super) fn note_promotions(&mut self, events: &[OmniNetworkEvent]) {
        if events.iter().any(|e| matches!(e, OmniNetworkEvent::PeerConnected(_))) {
            self.due = None;
        }
    }

    fn retry_allowed(&self, now: Instant) -> bool {
        self.isolated.is_some()
            && !self.offline
            && self
                .last_join
                .is_none_or(|t| now.saturating_duration_since(t) >= MIN_REJOIN)
    }

    fn observe(&mut self, now: Instant, host_up: bool, any_up: bool, online: bool) -> bool {
        self.due = Some(now + CHECK);
        self.host_seen |= host_up;
        if host_up || any_up || !self.host_seen {
            self.unverified = false;
            self.owner_changed = false;
            self.isolated = None;
            self.offline = false;
            self.requested = false;
            return false;
        }
        let since = *self.isolated.get_or_insert(now);
        let back = self.offline && online;
        self.offline = !online;
        self.retry_allowed(now)
            && (back || self.requested || now.saturating_duration_since(since) >= WAIT_FOR_P2P)
    }
}

impl InnerState {
    fn can_probe(&self, me: SteamId) -> bool {
        self.lobby_id.is_some()
            && self.host_id != me
            && self.host_id.raw() != 0
            && self.reconnect.is_none()
            && self.members.ready()
            && self.members.active().any(|id| id == self.host_id)
    }

    fn recover_isolated(
        &mut self,
        me: SteamId,
        now: Instant,
        owner: SteamId,
        ids: &[SteamId],
    ) -> Option<Vec<SteamId>> {
        if !self.can_probe(me) || !self.paths.retry_allowed(now) {
            return None;
        }
        // The cached list can justify a probe, never admission. An explicit
        // removal, missing self, or elected replacement is not a timeout.
        self.paths.owner_changed = owner.raw() != 0 && owner != self.host_id;
        self.paths.unverified = !ids.contains(&owner) || !ids.contains(&me);
        if self.paths.owner_changed || (self.paths.unverified && !self.paths.requested) {
            self.paths.requested = false;
            self.paths.due = Some(now + Duration::from_secs(2));
            return None;
        }
        // A missing Steam cache requires the guest's button. This never
        // changes the original ID, the host or server-side admission.
        // Kick/leave events are handled before this code and revoke access.
        self.paths.unverified = false;
        self.paths.last_join = Some(now);
        self.paths.requested = false;
        self.members.pause();
        self.reconnect = Some(LobbyReconnect::new(now));
        self.state = ExtraPeerState::CreatingMesh;
        Some(self.members.active().collect())
    }
}

impl SteamPeer {
    pub(crate) fn recovery_hint(&self) -> Option<(&'static str, bool)> {
        let s = self.inner.lock().unwrap();
        if self.is_host {
            return None;
        }
        if s.reconnect.is_some() {
            return Some(("foxy-lobby-verifying", false));
        }
        if !s.can_probe(self.my_id) || s.paths.isolated.is_none() {
            return None;
        }
        if s.paths.owner_changed {
            return Some(("foxy-lobby-owner", false));
        }
        let key = if s.paths.offline {
            "foxy-steam-offline"
        } else if s.paths.unverified {
            "foxy-lobby-unverified"
        } else {
            "foxy-route-wait"
        };
        Some((
            key,
            s.paths.retry_allowed(Instant::now()) && !s.paths.requested,
        ))
    }

    pub(crate) fn request_recovery(&self) {
        let mut s = self.inner.lock().unwrap();
        if !self.is_host && s.can_probe(self.my_id) && s.paths.retry_allowed(Instant::now()) {
            s.paths.requested = true;
        }
    }

    pub(super) fn probe_lost_paths(
        &self,
        s: &mut InnerState,
        now: Instant,
    ) -> Option<Vec<SteamId>> {
        if self.is_host || s.paths.due.is_some_and(|t| now < t) || !s.can_probe(self.my_id) {
            return None;
        }
        // Check the physical sockets, not queue age. Even very slow progress
        // on a living path must not force a new join.
        let host_up = self
            .connections
            .peers
            .get(&s.host_id)
            .is_some_and(|c| c.connection().is_some());
        let any_up = host_up
            || self
                .connections
                .peers
                .iter()
                .any(|c| c.connection().is_some());
        let online = any_up || self.client.user().logged_on();
        if !s.paths.observe(now, host_up, any_up, online) {
            return None;
        }
        let id = s.lobby_id?;
        let mm = self.client.matchmaking();
        let peers =
            s.recover_isolated(self.my_id, now, mm.lobby_owner(id), &mm.lobby_members(id))?;
        warn!(
            "No active Steam paths after a verified session. Rechecking original lobby without leaving"
        );
        Some(peers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChatMemberStateChange::*;

    fn id(n: u64) -> SteamId {
        SteamId::from_raw(n)
    }
    fn guest(now: Instant) -> InnerState {
        let mut s = InnerState {
            lobby_id: Some(LobbyId::from_raw(58)),
            host_id: id(30),
            members: Members::default(),
            reconnect: None,
            join_serial: 0,
            paths: PathWatch::default(),
            state: ExtraPeerState::Tangled(PeerState::Connected),
        };
        s.members.begin(now);
        s.snapshot(
            now,
            id(20),
            id(30),
            None,
            &[id(10), id(20), id(30), id(40), id(50)],
        )
        .unwrap();
        s
    }

    #[test]
    fn four_paths_timeout_without_a_self_callback_then_login_after_twelve_minutes() {
        let start = Instant::now();
        let mut s = guest(start);
        let me = id(20);
        let host = id(30);
        let ids = [id(10), me, host, id(40), id(50)];
        assert!(!s.paths.observe(start, true, true, true));
        for n in 1..720 {
            assert!(
                !s.paths
                    .observe(start + Duration::from_secs(n), false, false, false)
            );
        }
        let now = start + Duration::from_secs(720);
        assert!(s.paths.observe(now, false, false, true));
        assert_eq!(
            s.recover_isolated(me, now, host, &ids).unwrap(),
            [id(10), host, id(40), id(50)]
        );
        assert!(!s.members.ready());
        let (lobby, attempt) = s.next_attempt(now, true).unwrap();
        s.rejoined(attempt, Ok(lobby), now);
        assert!(!s.members.ready());
        assert_eq!(
            s.snapshot(now, me, host, Some(Version::network()), &ids)
                .unwrap()
                .len(),
            4
        );
        assert!(s.mesh_ready(me));
        assert!(!s.paths.observe(now + WAIT_FOR_P2P, false, false, true));
        assert!(!s.paths.observe(now + MIN_REJOIN, true, true, true));
    }

    #[test]
    fn partial_outage_never_replaces_a_live_route_or_bypasses_admission() {
        let start = Instant::now();
        for change in [Left, Kicked, Banned, Disconnected] {
            let mut s = guest(start);
            let host = id(30);
            let me = id(20);
            let ids = [host, me];
            assert!(!s.paths.observe(start, false, false, true));
            assert!(!s.paths.observe(start, true, true, true));
            assert!(!s.paths.observe(start, false, true, true));
            assert!(!s.paths.observe(start + MEMBER_GRACE, false, true, true));
            let now = start + MEMBER_GRACE + WAIT_FOR_P2P;
            assert!(!s.paths.observe(now, false, false, true));
            assert!(s.paths.observe(now + WAIT_FOR_P2P, false, false, true));
            assert!(s.recover_isolated(me, now, id(50), &ids).is_none());
            assert!(s.recover_isolated(me, now, host, &[host]).is_none());
            assert!(s.recover_isolated(me, now, host, &[me]).is_none());
            s.members.change(host, host, change, now);
            assert!(s.recover_isolated(me, now, host, &ids).is_none());
        }
    }

    #[test]
    fn cache_miss_needs_explicit_retry_and_server_confirmation() {
        let start = Instant::now();
        let now = start + WAIT_FOR_P2P;
        let mut s = guest(start);
        s.paths.host_seen = true;
        s.paths.isolated = Some(start);
        assert!(s.recover_isolated(id(20), now, id(0), &[]).is_none());
        s.paths.requested = true;
        assert!(s.recover_isolated(id(20), now, id(45), &[]).is_none());
        assert!(!s.paths.requested);
        s.paths.requested = true;
        assert!(s.recover_isolated(id(20), now, id(0), &[]).is_some());
        assert!(!s.members.ready());
        assert!(s.next_attempt(now, false).is_none());
        let (lobby, attempt) = s.next_attempt(now, true).unwrap();
        s.rejoined(attempt, Ok(lobby), now);
        assert!(
            s.snapshot(
                now,
                id(20),
                id(45),
                Some(Version::network()),
                &[id(20), id(45)]
            )
            .is_err()
        );
    }

    #[test]
    fn short_first_host_path_is_observed_even_between_scheduled_checks() {
        let start = Instant::now();
        let mut paths = PathWatch::default();
        assert!(!paths.observe(start, false, false, true));
        paths.note_promotions(&[OmniNetworkEvent::PeerSuspended(id(40).into())]);
        assert_eq!(paths.due, Some(start + CHECK));
        paths.note_promotions(&[OmniNetworkEvent::PeerConnected(id(30).into())]);
        assert!(paths.due.is_none());
        assert!(!paths.observe(start + CHECK / 2, true, true, true));
        let lost = start + CHECK * 2;
        assert!(!paths.observe(lost, false, false, true));
        assert!(paths.observe(lost + WAIT_FOR_P2P, false, false, true));
    }

    #[test]
    fn promoted_path_on_rejoin_deadline_wins_over_auto_and_manual_retry() {
        let start = Instant::now();
        let deadline = start + WAIT_FOR_P2P;
        for manual in [false, true] {
            for host_up in [false, true] {
                let mut s = guest(start);
                assert!(!s.paths.observe(start, true, true, true));
                assert!(!s.paths.observe(start, false, false, true));
                s.paths.requested = manual;
                assert!(!s.paths.observe(deadline, host_up, true, true));
                assert!(!s.paths.requested);
                assert!(s.recover_isolated(id(20), deadline, id(30), &[id(20), id(30)]).is_none());
                assert!(s.members.ready());
                assert!(s.reconnect.is_none());
            }
        }
    }

    #[test]
    fn user_retry_is_network_worker_only_and_cannot_drop_a_returned_path() {
        let start = Instant::now();
        let mut paths = PathWatch::default();
        assert!(!paths.observe(start, true, true, true));
        assert!(!paths.observe(start, false, false, true));
        paths.requested = true;
        assert!(paths.observe(start + CHECK, false, false, true));
        assert!(!paths.observe(start + CHECK, true, true, true));
        assert!(!paths.requested);
        assert!(!paths.retry_allowed(start + CHECK));
    }
}
