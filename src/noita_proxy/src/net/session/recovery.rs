//! A gap at the very end of a flight is invisible to the receiver when no
//! later action follows. Ask for its actual prefix before retrying the suffix.
//! Existing Hello/Welcome records already verify the run and both endpoints.
use super::{ACK_DELAY, Duration, HEARTBEAT, Instant, Kind, RETRY, Reliability, Run, SILENCE, Stream};

pub(super) struct Check {
    next: u64,
    due: Instant,
    sent: bool,
}

impl Stream {
    pub(super) fn heard(&mut self, kind: Kind, now: Instant) {
        let quiet = now.saturating_duration_since(self.last_receive);
        // A probe after a brief outage may arrive before the receiving end
        // is ready, then back off for several seconds per missing record.
        // Look for both a quiet path and a record already due for retry.
        // Do not change the liveness or gameplay protection thresholds.
        let stalled_tail = quiet >= RETRY
            && self.flight.front().is_some_and(|p| {
                now.saturating_duration_since(p.first_sent) >= RETRY
            });
        self.last_receive = now;
        self.window.note_return();
        if !self.ready || self.flight.is_empty() || self.replay.is_some() {
            self.recovery = None;
        } else if kind == Kind::Welcome && self.recovery.as_ref().is_some_and(|c| c.sent) {
            let check = self.recovery.take().unwrap();
            // The caller has validated the ACK and removed its entire prefix.
            // A delayed response may at worst cause a duplicate transmission.
            if self.tx == check.next {
                self.replay = Some(self.first_pending());
            }
        } else if quiet >= SILENCE || stalled_tail {
            // Even one lost fragment can fill the reduced window. Another
            // Direct guest can renew its hop without us getting a transport
            // callback. Ask after a heartbeat unless the prefix has already
            // advanced. A normal ACK with an empty flight cancels the check.
            self.recovery = Some(Check {
                next: self.tx,
                due: now + HEARTBEAT,
                sent: false,
            });
        }
    }

    pub(super) fn check_suffix(
        &mut self,
        local: u64,
        run: Run,
        now: Instant,
        send: &mut impl FnMut(Vec<u8>, Reliability, Duration) -> bool,
    ) {
        let Some(mut check) = self.recovery.take() else {
            return;
        };
        // Any newer admission already exposes a hole through ordinary Gap.
        if self.tx != check.next || self.flight.is_empty() || self.replay.is_some() {
            return;
        }
        if !check.sent && now >= check.due {
            let hello = self.header(local, run, Kind::Hello, self.first_pending());
            check.sent = send(hello.write(&[]), Reliability::Reliable, Duration::ZERO);
            check.due = now + ACK_DELAY;
        }
        self.recovery = Some(check);
    }
}
