//! Bound only the production of identical, periodic radius queries.
//! There is no queue here. Transfers, checkpoints and all previously
//! submitted messages stay on the original reliable route.
use shared::WorldPos;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct AuthorityPoll {
    last: Option<(WorldPos, Instant)>,
}

impl AuthorityPoll {
    // The usual opportunity is every seventh game frame. When congested
    // we still ask immediately on *any* camera cell change. A wall clock
    // deadline prevents a slow client from multiplying the delay by its FPS.
    pub(super) fn query<E>(
        &mut self,
        level: isize,
        pos: WorldPos,
        now: Instant,
        send: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        let delay = match level {
            -1 => {
                self.last = None;
                return Ok(());
            }
            2 => Duration::from_millis(170),
            3 => Duration::from_millis(270),
            _ => {
                self.last = None;
                return send();
            }
        };
        if let Some((old, sent)) = self.last
            && pos.x == old.x
            && pos.y == old.y
            && now
                .checked_duration_since(sent)
                .is_some_and(|age| age < delay)
        {
            return Ok(());
        }
        send()?;
        self.last = Some((pos, now));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_stationary_congested_guest_produces_fewer_queries() {
        let start = Instant::now();
        for (level, interval, expected) in [
            (0, 116, 90),
            (1, 116, 90),
            (2, 116, 45),
            (3, 116, 30),
            (3, 300, 90),
            (-1, 116, 0),
            (999, 116, 90),
        ] {
            let mut poll = AuthorityPoll::default();
            let mut count = 0;
            for step in 0..90 {
                let now = start + Duration::from_millis(step * interval);
                poll.query(level, WorldPos::default(), now, || {
                    count += 1;
                    Ok::<_, ()>(())
                })
                .unwrap();
            }
            assert_eq!(count, expected);
        }
    }

    #[test]
    fn position_change_reattachment_and_local_write_failure_cannot_be_hidden() {
        let mut poll = AuthorityPoll::default();
        let now = Instant::now();
        let mut sent = Vec::new();
        let origin = WorldPos { x: 8, y: -7 };
        let moved = WorldPos { x: 9, ..origin };
        let portal = WorldPos {
            y: i32::MIN,
            ..moved
        };
        for (step, level, pos) in [
            (0, 2, origin),
            (1, 2, origin),
            (2, 2, moved),
            (3, 2, portal),
            (4, -1, origin),
            (5, 3, portal),
            (6, 3, portal),
            (7, 0, portal),
            (8, 2, portal),
            (9, 2, portal),
        ] {
            poll.query(level, pos, now + Duration::from_millis(step), || {
                sent.push(step);
                Ok::<_, ()>(())
            })
            .unwrap();
        }
        assert_eq!(sent, [0, 2, 3, 5, 7, 8]);
        assert_eq!(poll.query(3, origin, now, || Err(11)), Err(11));
        poll.query(3, origin, now, || {
            sent.push(10);
            Ok::<_, ()>(())
        })
        .unwrap();
        assert_eq!(sent.last(), Some(&10));
    }
}
