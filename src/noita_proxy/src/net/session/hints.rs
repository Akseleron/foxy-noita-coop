//! Camera, interest and map coordinates are periodic absolute hints. On
//! congested paths they would otherwise outnumber actual player frames.
//! Keep each class independent. Displacements, death and visibility changes
//! can bypass pacing. Never interpret game RPCs as replaceable hints.
use super::{Duration, Instant, NetMsg, protocol};
use shared::{RemoteMessage, WorldPos, des::RemoteDes};

#[derive(Clone, Copy)]
pub(super) struct Hint {
    slot: usize,
    pos: WorldPos,
    flags: (bool, bool),
}

impl Hint {
    fn same_state(self, other: Self) -> bool {
        self.flags == other.flags && self.pos.x == other.pos.x && self.pos.y == other.pos.y
    }

    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        // Locally encoded packets only. The caller bypasses all decoding
        // on healthy links and for every message outside these three classes.
        let (slot, pos, flags) = match protocol::decode(bytes).ok()? {
            NetMsg::PlayerPosition(x, y, dead, hidden) => (0, WorldPos { x, y }, (dead, hidden)),
            NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::CameraPos(p))) => {
                (1, p, (false, false))
            }
            NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::InterestRequest(i))) => {
                (2, i.pos, (false, false))
            }
            _ => return None,
        };
        Some(Self { slot, pos, flags })
    }
}

#[derive(Clone, Copy)]
struct Sent {
    hint: Hint,
    at: Instant,
    repeated: bool,
}

#[derive(Default)]
pub(super) struct Hints {
    sent: [Option<Sent>; 3],
    pub(super) snapshots: super::snapshots::History,
}

impl Hints {
    pub(super) fn forget_positions(&mut self) {
        self.sent.fill(None);
    }

    pub(super) fn hold(
        &self,
        hint: Hint,
        pressure: u32,
        now: Instant,
        shared: Option<Duration>,
    ) -> bool {
        let Some(sent) = self.sent[hint.slot] else {
            return false;
        };
        let last = sent.hint;
        if last.flags != hint.flags
            || hint.pos.x.abs_diff(last.pos.x) >= 96
            || hint.pos.y.abs_diff(last.pos.y) >= 96
        {
            return false;
        }
        // Repeat a change once at the usual rate in case the first
        // datagram was lost. Pace further identical reports independently
        // of real movement, including a one-pixel step after a long stop.
        let steady = sent.repeated && last.same_state(hint);
        let delay = match (pressure, steady) {
            (0, _) => return false,
            (1, false) => 200,
            (1, true) => 400,
            (2, false) => 350,
            (2, true) | (_, false) => 650,
            (_, true) => 950,
        };
        let minimum = if steady {
            shared.unwrap_or_default()
        } else {
            Duration::ZERO
        };
        now.saturating_duration_since(sent.at) < Duration::from_millis(delay).max(minimum)
    }

    pub(super) fn sent(&mut self, hint: Hint, now: Instant) {
        let repeated = self.sent[hint.slot].is_some_and(|last| last.hint.same_state(hint));
        self.sent[hint.slot] = Some(Sent {
            hint,
            at: now,
            repeated,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::des::InterestRequest;

    #[test]
    fn stationary_backoff_is_not_a_penalty_on_movement_or_a_first_repeat() {
        let start = Instant::now();
        let pos = Hint {
            slot: 0,
            pos: WorldPos { x: 4, y: -7 },
            flags: (false, false),
        };
        let step = Hint {
            pos: WorldPos { x: 4, y: -6 },
            ..pos
        };
        let dead = Hint {
            flags: (true, false),
            ..pos
        };
        for (p, moving, paused) in [(1, 200, 400), (2, 350, 650), (3, 650, 950)] {
            let time = |ms| start + Duration::from_millis(ms);
            let mut history = Hints::default();
            history.sent(pos, start);
            assert!(!history.hold(pos, p, time(moving), None));
            history.sent(pos, time(moving));
            assert!(history.hold(pos, p, time(moving + paused - 1), None));
            assert!(!history.hold(pos, p, time(moving + paused), None));
            assert!(!history.hold(step, p, time(moving * 2), None));
            assert!(!history.hold(dead, p, time(moving + 1), None));
            history.sent(dead, time(moving + 1));
            assert!(!history.hold(dead, p, time(moving * 2 + 1), None));
            assert!(!history.hold(pos, p, time(moving + 2), None));
        }
    }

    #[test]
    fn separate_hints_retain_flag_changes_and_teleports() {
        let mut history = Hints::default();
        let now = Instant::now();
        let decode = |msg: NetMsg| Hint::decode(&protocol::encode(&msg)).unwrap();
        let pos = WorldPos { x: 50, y: -3 };
        for hint in [
            decode(NetMsg::PlayerPosition(50, -3, false, false)),
            decode(NetMsg::RemoteMsg(RemoteMessage::RemoteDes(
                RemoteDes::CameraPos(pos),
            ))),
            decode(NetMsg::RemoteMsg(RemoteMessage::RemoteDes(
                RemoteDes::InterestRequest(InterestRequest { pos }),
            ))),
        ] {
            assert!(!history.hold(hint, 3, now, None));
            history.sent(hint, now);
            for (p, ms) in [(1, 200), (2, 350), (3, 650)] {
                assert!(history.hold(hint, p, now + Duration::from_millis(ms - 1), None));
                assert!(!history.hold(hint, p, now + Duration::from_millis(ms), None));
            }
            assert!(!history.hold(hint, 0, now, None));
        }
        for change in [
            NetMsg::PlayerPosition(50, -3, true, false),
            NetMsg::PlayerPosition(50, -3, false, true),
            NetMsg::PlayerPosition(i32::MIN, -3, false, false),
            NetMsg::PlayerPosition(50, 93, false, false),
        ] {
            assert!(!history.hold(decode(change), 3, now, None));
        }
        assert!(Hint::decode(&protocol::encode(&NetMsg::EndRun)).is_none());
        assert!(Hint::decode(&protocol::encode(&NetMsg::ModRaw { data: vec![1] })).is_none());
        assert!(Hint::decode(&[]).is_none());
    }
    #[test]
    fn longer_refresh_is_only_for_an_exact_repeat_on_the_shared_hop() {
        let start = Instant::now();
        let mut history = Hints::default();
        let pos = Hint {
            slot: 1,
            pos: WorldPos { x: 1, y: 1 },
            flags: (false, false),
        };
        let step = Hint {
            pos: WorldPos { x: 2, y: 1 },
            ..pos
        };
        let death = Hint {
            flags: (true, false),
            ..pos
        };
        let when = |millis| start + Duration::from_millis(millis);
        let delay = Some(Duration::from_millis(2200));
        history.sent(pos, start);
        assert!(!history.hold(pos, 3, when(650), delay));
        history.sent(pos, when(650));
        assert!(history.hold(pos, 3, when(2849), delay));
        assert!(!history.hold(pos, 3, when(2850), delay));
        assert!(!history.hold(step, 3, when(1300), delay));
        assert!(!history.hold(death, 3, when(651), delay));
    }
}
