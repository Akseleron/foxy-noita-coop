//! Last-resort recovery for an admitted guest whose ordered transcript no
//! longer exists. Ordinary loss and ACK gaps never use this path. A rebind
//! authorizes a new local game connection, not restoration of a wallet or item.
use super::*;

pub(super) struct Rebind {
    proposed: u64,
    due: Instant,
    introduce: bool,
}

impl Session {
    pub(in crate::net) fn request_rebind(&mut self, proposed: u64, now: Instant) -> bool {
        if self.is_host
            || self.members.evicted
            || self.rebind.is_some()
            || self.run.session == 0
            || proposed == 0
            || proposed == self.local
            || self.peers.values().any(|s| s.remote == proposed)
        {
            return false;
        }
        let Some(host) = self.peers.get(&self.host.0) else {
            return false;
        };
        if !host.announced
            || host.remote == 0
            || matches!(host.fault, Some(Fault::Features | Fault::Version))
        {
            return false;
        }
        let stats = self.stats(now);
        warn!(
            "Rebinding local game after an explicit restart or history loss. Retiring {} queued frames, {} bytes. Unconfirmed actions cannot be assumed committed.",
            stats.count, stats.bytes
        );
        self.rebind = Some(Rebind {
            proposed,
            due: now,
            introduce: false,
        });
        true
    }

    pub(super) fn poll_rebind(
        &mut self,
        now: Instant,
        send: &mut impl FnMut(OmniPeerId, Vec<u8>, Reliability, Duration) -> bool,
    ) -> bool {
        let Some(request) = &mut self.rebind else {
            return false;
        };
        // Only the original host may receive either form of the proposal.
        if let Some(s) = self.peers.get(&self.host.0)
            && !s.suspended
            && now >= request.due
        {
            let (frame, reliability) = if std::mem::take(&mut request.introduce) {
                // The host lost even the pending seat. Introduce the unused
                // nonce without addressing a stream or claiming an ACK.
                // The normal Hello(target=0) path cannot announce a guest.
                let hello = Header {
                    kind: Kind::Hello,
                    features: SUPPORT,
                    run: self.run,
                    sender: request.proposed,
                    target: 0,
                    sequence: 1,
                    ack: 0,
                };
                (hello, Reliability::Reliable)
            } else {
                let retry = s.header(self.local, self.run, Kind::Rebind, request.proposed);
                (retry, Reliability::Unreliable)
            };
            send(self.host, frame.write(&[]), reliability, Duration::ZERO);
            request.due = now + HELLO_INTERVAL;
        }
        true
    }

    pub(super) fn accept_rebind(&mut self, id: OmniPeerId, h: Header, now: Instant) -> Vec<Event> {
        if !self.is_host
            || h.run != self.run
            || h.sequence == self.local
            || self.peers.values().any(|s| s.remote == h.sequence)
        {
            return Vec::new();
        }
        let Some(s) = self.peers.get_mut(&id.0) else {
            return Vec::new();
        };
        // A newly admitted transport can still carry the guest's old
        // transcript after the host has discarded its seat. The addressed
        // Hello/Welcome validated the run and sender but failed the history
        // check before announcing the stream. We have already replied with
        // Resync. Permit a fresh handshake, never replay the old suffix.
        let announced = s.announced;
        if (!announced && !matches!(s.fault, Some(Fault::History)))
            || s.remote != h.sender
            || matches!(s.fault, Some(Fault::Features | Fault::Version))
            || s.last_rebind
                .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(5))
        {
            return Vec::new();
        }
        // Switching remote first fences every prior frame, including a
        // repeated request. Host Hello now targets only the new nonce.
        let stats = s.stats(now);
        warn!(
            "Rebinding guest {id} without changing run epoch. Retiring {} queued frames, {} bytes.",
            stats.count, stats.bytes
        );
        *s = Stream::new(now);
        s.remote = h.sequence;
        // Only a previously admitted seat survives closing the lobby.
        s.last_rebind = announced.then_some(now);
        self.members.dirty = true;
        if announced {
            vec![Event::Withdrawn(id)]
        } else {
            Vec::new()
        }
    }

    /// During the fence only the original host may complete or revoke it.
    /// Returns true if the caller can continue normal handshake processing.
    pub(super) fn confirm_rebind(&mut self, id: OmniPeerId, h: Header, now: Instant) -> bool {
        let Some(request) = &mut self.rebind else {
            return true;
        };
        if id != self.host
            || self.peers.get(&id.0).is_none_or(|s| s.remote != h.sender)
            || h.run.session != self.run.session
            || h.run.epoch < self.run.epoch
        {
            return false;
        }
        if h.kind == Kind::Removed {
            return h.target == self.local || h.target == request.proposed;
        }
        if h.kind != Kind::Hello || h.sequence != 1 || h.ack != 0 {
            return false;
        }
        if h.target == 0 && h.run == self.run {
            // Discovery is not confirmation. Reply once at the normal retry
            // rate and wait for an addressed Hello before switching identity.
            request.introduce = true;
            return false;
        }
        if h.target == self.local && h.run.epoch > self.run.epoch {
            // A new run independently discards the obsolete transcript. Its
            // normal epoch transition handles the new StartGame offer.
            self.rebind = None;
            return true;
        }
        if h.target != request.proposed {
            return false;
        }
        self.local = request.proposed;
        self.rebind = None;
        // Keep the old run until receive() checks this Hello. Advancing
        // here would skip switch_run, NewRun and the NG+ reset if the host
        // started another run after accepting the new instance.
        self.members.reset_run(false);
        for (&peer, s) in &mut self.peers {
            let (suspended, placeholder) = (s.suspended, s.placeholder);
            *s = Stream::new(now);
            s.suspended = suspended;
            s.placeholder = placeholder;
            if peer == self.host.0 {
                s.remote = h.sender;
            }
        }
        true
    }
}
