//! LobbyChatUpdate describes one change. GetLobbyMembers is a cache, not
//! an ordered event stream. A stale snapshot must never undo a departure.
//! The caller applies each action synchronously before taking another event.
use super::{
    ChatMemberStateChange, Duration, Instant, MembershipGrace, SEND_BACKLOG_TIMEOUT, SteamId,
};
use std::collections::{BTreeMap, BTreeSet};

const REFRESH: Duration = Duration::from_millis(250);

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum Action {
    Connect(SteamId),
    Suspend(SteamId),
    Remove(SteamId),
}

#[derive(Default)]
pub(super) struct Members {
    active: BTreeSet<SteamId>,
    grace: MembershipGrace,
    // Requires an Entered callback AND confirmation in GetLobbyMembers.
    pending: BTreeMap<SteamId, Instant>,
    // Also exclude a stale peer when taking a full snapshot on local rejoin.
    closed: BTreeSet<SteamId>,
    verified: bool,
    waiting: Option<Instant>,
    next: Option<Instant>,
}

impl Members {
    pub fn active(&self) -> impl Iterator<Item = SteamId> + '_ {
        self.active.iter().copied()
    }

    pub fn ready(&self) -> bool {
        self.verified
    }

    pub fn pause(&mut self) {
        self.verified = false;
        self.waiting = None;
        self.next = None;
    }

    pub fn begin(&mut self, now: Instant) {
        self.verified = false;
        self.waiting = Some(now);
        self.next = None;
    }

    pub fn waiting(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn timed_out(&self, now: Instant) -> bool {
        self.waiting
            .is_some_and(|t| now.saturating_duration_since(t) >= SEND_BACKLOG_TIMEOUT)
    }

    pub fn refresh_due(&mut self, now: Instant) -> bool {
        if self.waiting.is_none() && (!self.verified || self.pending.is_empty()) {
            return false;
        }
        if self.next.is_some_and(|due| now < due) {
            return false;
        }
        self.next = Some(now + REFRESH);
        true
    }

    pub fn change(
        &mut self,
        peer: SteamId,
        host: SteamId,
        change: ChatMemberStateChange,
        now: Instant,
    ) -> Option<Action> {
        use ChatMemberStateChange::*;
        if change == Entered {
            if !self.active.contains(&peer) {
                self.pending.entry(peer).or_insert(now);
            }
            return None;
        }
        self.pending.remove(&peer);
        let active = self.active.remove(&peer);
        if change == Disconnected {
            if active || peer == host && !self.closed.contains(&peer) {
                self.grace.change(peer, Disconnected, now);
            } else if !self.grace.0.contains_key(&peer) {
                // A departure before the first snapshot is a veto too.
                self.closed.insert(peer);
            }
            return active.then_some(Action::Suspend(peer));
        }
        let was_closed = !self.closed.insert(peer);
        let retained = self.grace.change(peer, change, now);
        (active || retained || peer == host && !was_closed).then_some(Action::Remove(peer))
    }

    pub fn expire(&mut self, now: Instant) -> Vec<Action> {
        self.pending
            .retain(|_, t| now.saturating_duration_since(*t) < SEND_BACKLOG_TIMEOUT);
        let mut expired = self.grace.expire(now);
        expired.sort_unstable();
        expired
            .into_iter()
            .map(|id| {
                self.closed.insert(id);
                self.pending.remove(&id);
                Action::Remove(id)
            })
            .collect()
    }

    /// The caller checks the lobby id, owner and version before rejoining.
    /// Missing entries during steady state are not permission to end a run.
    pub fn confirm(
        &mut self,
        me: SteamId,
        host: SteamId,
        list: &[SteamId],
        now: Instant,
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        if (!self.waiting() && !self.verified)
            || host.raw() == 0
            || !list.contains(&me)
            || !list.contains(&host)
        {
            return actions;
        }
        let full = self.waiting();
        if full
            && !self.pending.contains_key(&host)
            && (self.grace.0.contains_key(&host) || self.closed.contains(&host))
        {
            return actions;
        }
        let listed = list
            .iter()
            .copied()
            .filter(|id| *id != me && id.raw() != 0)
            .collect::<BTreeSet<_>>();
        if full {
            // Existing sockets were disconnected at the start of local loss.
            // Keep the transcript of an unconfirmed third peer bounded while
            // the SDK catches up, without accepting traffic on that path.
            for old in std::mem::take(&mut self.active).difference(&listed) {
                self.grace
                    .change(*old, ChatMemberStateChange::Disconnected, now);
                self.pending.entry(*old).or_insert(now);
                actions.push(Action::Suspend(*old));
            }
            self.waiting = None;
            self.verified = true;
        }
        self.closed.retain(|id| listed.contains(id));
        for id in listed {
            let entered = self.pending.remove(&id).is_some();
            if !entered && (!full || self.closed.contains(&id) || self.grace.0.contains_key(&id)) {
                continue;
            }
            self.closed.remove(&id);
            self.grace.change(id, ChatMemberStateChange::Entered, now);
            if self.active.insert(id) {
                actions.push(Action::Connect(id));
            }
        }
        actions
    }
}
