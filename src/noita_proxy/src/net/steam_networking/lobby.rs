//! Membership transitions run on the network worker, not on the SDK callback
//! stack. Each transition carries its original reason to the session driver.
use super::*;
use ChatMemberStateChange::*;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Ignore,
    Peer(Action),
    Pause(Vec<SteamId>),
    Lost,
}

impl InnerState {
    pub(super) fn mesh_ready(&self, me: SteamId) -> bool {
        self.state == ExtraPeerState::CreatingMesh
            && self.reconnect.is_none()
            && self.members.ready()
            && (self.host_id == me || self.members.active().any(|id| id == self.host_id))
    }

    fn change(&mut self, update: MemberUpdate, me: SteamId, is_host: bool, now: Instant) -> Step {
        if self.lobby_id != Some(update.lobby) {
            return Step::Ignore;
        }
        if update.user_changed != me {
            return self
                .members
                .change(update.user_changed, self.host_id, update.change, now)
                .map_or(Step::Ignore, Step::Peer);
        }
        match update.change {
            Entered => Step::Ignore, // Only join_lobby and a fresh snapshot can complete a rejoin.
            Disconnected if !is_host && self.host_id != me && self.host_id.raw() != 0 => {
                self.members.pause();
                if self.reconnect.is_some() {
                    return Step::Ignore;
                }
                self.reconnect = Some(LobbyReconnect::new(now));
                self.state = ExtraPeerState::CreatingMesh;
                Step::Pause(self.members.active().collect())
            }
            Left | Kicked | Banned | Disconnected => Step::Lost,
        }
    }

    pub(super) fn rejoined(&mut self, attempt: u64, result: Result<LobbyId, ()>, now: Instant) -> Step {
        if !self.reconnect.as_mut().is_some_and(|r| r.finish(attempt)) {
            return Step::Ignore;
        }
        if let Ok(lobby) = result {
            if Some(lobby) != self.lobby_id {
                return Step::Lost;
            }
            // The join callback can precede usable local membership. Retry
            // the SDK cache, not a second join, until ready or the deadline.
            self.members.begin(now);
        }
        Step::Ignore
    }

    fn expired(&self, now: Instant) -> bool {
        self.members.timed_out(now) || self.reconnect.as_ref().is_some_and(|r| r.expired(now))
    }

    pub(super) fn next_attempt(&mut self, now: Instant, online: bool) -> Option<(LobbyId, u64)> {
        if self.members.waiting() {
            return None;
        }
        Some((
            self.lobby_id?,
            self.reconnect
                .as_mut()?
                .next(now, online, &mut self.join_serial)?,
        ))
    }

    pub(super) fn snapshot(
        &mut self,
        now: Instant,
        me: SteamId,
        owner: SteamId,
        version: Option<Version>,
        ids: &[SteamId],
    ) -> Result<Vec<Action>, ()> {
        if self.expired(now) {
            return Err(());
        }
        if owner.raw() == 0 || !ids.contains(&me) || !ids.contains(&owner) {
            return Ok(Vec::new());
        }
        if self.host_id.raw() == 0 && self.reconnect.is_none() {
            if owner == me {
                return Err(());
            }
            self.host_id = owner;
        }
        if self.host_id != owner {
            // Invalid owner on join. During normal operation a temporary
            // election must not migrate the run, even while the owner is away.
            return if self.members.ready() {
                Ok(Vec::new())
            } else {
                Err(())
            };
        }
        if self.reconnect.is_some() && version != Some(Version::network()) {
            return Err(());
        }
        let actions = self.members.confirm(me, self.host_id, ids, now);
        if self.members.ready() && self.reconnect.take().is_some() {
            info!("Verified membership of the original Steam lobby");
        }
        Ok(actions)
    }
}

impl SteamPeer {
    fn apply_member(&self, action: Action, out: &mut Vec<OmniNetworkEvent>) {
        match action {
            Action::Connect(id) => self.connections.connect(id),
            Action::Suspend(id) => {
                self.connections.disconnect(id);
                out.push(OmniNetworkEvent::PeerSuspended(id.into()));
            }
            Action::Remove(id) => {
                self.connections.disconnect(id);
                out.push(OmniNetworkEvent::PeerDisconnected(id.into()));
            }
        }
    }

    fn lost(&self, out: &mut Vec<OmniNetworkEvent>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        inner.reconnect = None;
        inner.members.pause();
        inner.state = ExtraPeerState::Tangled(PeerState::Disconnected);
        let lobby = inner.lobby_id.take();
        drop(inner);
        if let Some(id) = lobby {
            self.client.matchmaking().leave_lobby(id);
        }
        out.push(OmniNetworkEvent::LocalLobbyLost);
        false
    }

    pub(super) fn poll_membership(&self, out: &mut Vec<OmniNetworkEvent>) -> bool {
        for event in self.events.try_iter() {
            let now = Instant::now();
            let step = match event {
                SteamEvent::LobbyCreatedOrJoined(id) => {
                    let owner = if self.is_host {
                        self.my_id
                    } else {
                        self.client.matchmaking().lobby_owner(id)
                    };
                    let mut inner = self.inner.lock().unwrap();
                    inner.lobby_id = Some(id);
                    inner.host_id = owner;
                    inner.state = ExtraPeerState::CreatingMesh;
                    inner.members.begin(now);
                    if !self.is_host && owner == self.my_id {
                        Step::Lost
                    } else {
                        Step::Ignore
                    }
                }
                SteamEvent::LobbyError(err) => {
                    warn!("Could not create lobby: {err}");
                    self.inner.lock().unwrap().state =
                        ExtraPeerState::Tangled(PeerState::Disconnected);
                    return false;
                }
                SteamEvent::LobbyJoinError(err) => {
                    warn!("Could not join lobby: {err:?}");
                    self.inner.lock().unwrap().state = ExtraPeerState::CouldNotConnect(err);
                    return false;
                }
                SteamEvent::PeerStateChanged(update) => {
                    self.inner
                        .lock()
                        .unwrap()
                        .change(update, self.my_id, self.is_host, now)
                }
                SteamEvent::LobbyRejoined { attempt, result } => {
                    self.inner.lock().unwrap().rejoined(attempt, result, now)
                }
            };
            match step {
                Step::Ignore => {}
                Step::Lost => return self.lost(out),
                Step::Pause(peers) => {
                    warn!("Steam membership disconnected, retrying the original lobby");
                    for id in peers {
                        self.connections.disconnect(id);
                    }
                    out.push(OmniNetworkEvent::LocalLobbyReconnecting);
                }
                Step::Peer(action) => self.apply_member(action, out),
            }
        }

        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        let Some(lobby) = inner.lobby_id else {
            return false;
        };
        if inner.expired(now) {
            drop(inner);
            warn!("Steam membership verification timed out");
            return self.lost(out);
        }
        let expired = inner.members.expire(now);
        let refresh = inner.members.refresh_due(now);
        let recovering = inner.reconnect.is_some();
        let attempt = if recovering {
            inner.next_attempt(now, self.client.user().logged_on())
        } else {
            None
        };
        drop(inner);
        for action in expired {
            self.apply_member(action, out);
        }
        if let Some((id, attempt)) = attempt {
            let sender = self.sender.clone();
            info!("Trying same Steam lobby again (attempt {attempt})");
            self.client.matchmaking().join_lobby(id, move |result| {
                sender
                    .send(SteamEvent::LobbyRejoined { attempt, result })
                    .ok();
            });
        }
        if refresh {
            let lobby_api = self.client.matchmaking();
            let owner = lobby_api.lobby_owner(lobby);
            let version = if recovering {
                lobby_api
                    .lobby_data(lobby, "ew_version")
                    .and_then(Version::parse_from_display)
            } else {
                None
            };
            let ids = lobby_api.lobby_members(lobby);
            let actions = self
                .inner
                .lock()
                .unwrap()
                .snapshot(now, self.my_id, owner, version, &ids);
            let Ok(actions) = actions else {
                warn!("Steam lobby identity or version changed during join");
                return self.lost(out);
            };
            for action in actions {
                self.apply_member(action, out);
            }
        }
        true
    }
}

#[cfg(test)]
#[path = "lobby_tests.rs"]
mod tests;
