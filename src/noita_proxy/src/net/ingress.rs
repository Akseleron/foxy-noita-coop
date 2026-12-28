//! A read turn must end even when producers refill a bounded inbox faster
//! than the consumer drains it. Always check *before* taking the next frame.
use std::time::{Duration, Instant};

// At the 8 ms service interval the cap still allows 32k transport frames/s.
// Any excess stays in the transport/SDK in its original order.
pub(super) const TRANSPORT_TURN: usize = 256;
pub(super) const LOCAL_TURN: usize = 512;
const BRIDGE_SLICE: Duration = Duration::from_millis(3);

pub(super) struct GameTurn {
    deadline: Instant,
    count: usize,
}

impl GameTurn {
    pub(super) fn new(start: Instant) -> Self {
        Self {
            deadline: start + BRIDGE_SLICE,
            count: 0,
        }
    }

    /// One large frame can always make progress. Never interrupt a handler.
    pub(super) fn available(&mut self, now: Instant) -> bool {
        if self.count >= LOCAL_TURN || (self.count != 0 && now >= self.deadline) {
            return false;
        }
        self.count += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam::channel::bounded;
    use std::collections::VecDeque;

    #[test]
    fn producer_replenishing_every_pop_cannot_own_the_event_loop() {
        let start = Instant::now();
        let mut next = 0;
        let mut queue = VecDeque::from([0, 1, 2]);
        for round in 1..=4 {
            let mut turn = GameTurn::new(start);
            while turn.available(start) {
                assert_eq!(queue.pop_front(), Some(next));
                next += 1;
                queue.push_back(next + 2);
                assert!(next <= round * LOCAL_TURN);
            }
            assert_eq!(next, round * LOCAL_TURN);
            assert_eq!(queue.front(), Some(&next));
        }
    }

    #[test]
    fn oversized_handler_yields_without_consuming_the_next_record() {
        let start = Instant::now();
        let mut turn = GameTurn::new(start);
        assert!(turn.available(start + BRIDGE_SLICE));
        assert!(!turn.available(start + BRIDGE_SLICE));
        let mut turn = GameTurn::new(start);
        for i in 0..3 {
            assert!(turn.available(start + Duration::from_millis(i)));
        }
        assert!(!turn.available(start + BRIDGE_SLICE));
    }

    #[test]
    fn direct_limit_does_not_discard_the_next_message_or_disconnect() {
        let (tx, rx) = bounded(TRANSPORT_TURN + 2);
        for value in 0..=TRANSPORT_TURN {
            tx.send(Some(value)).unwrap();
        }
        tx.send(None).unwrap();
        assert!(
            rx.try_iter()
                .take(TRANSPORT_TURN)
                .eq((0..TRANSPORT_TURN).map(Some))
        );
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [Some(TRANSPORT_TURN), None]
        );
    }
}
