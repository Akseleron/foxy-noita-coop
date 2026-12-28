//! A new voice packet cannot supersede camera position or player state.
//! Keep one wire sequence for compatibility and reject replays across all
//! classes before decompressing. The bitmap and per-class cursors are bounded.
use super::{Fault, NetMsg, protocol};
use crate::net::messages::RealtimeClass;

#[derive(Default)]
pub(super) struct Realtime {
    latest: [u64; RealtimeClass::COUNT],
    highest: u64,
    seen: u128,
}

impl Realtime {
    #[cfg(test)]
    fn receive(&mut self, sequence: u64, body: &[u8]) -> Result<Option<NetMsg>, Fault> {
        self.admit(sequence, body, None)
    }

    pub(super) fn admit(
        &mut self,
        sequence: u64,
        body: &[u8],
        meter: Option<&mut super::traffic::Meter>,
    ) -> Result<Option<NetMsg>, Fault> {
        if sequence == 0 {
            return Err(Fault::Malformed);
        }
        let age = self.highest.saturating_sub(sequence);
        if sequence <= self.highest
            && (age >= u128::BITS as u64 || self.seen & (1_u128 << age) != 0)
        {
            return Ok(None);
        }
        let data = protocol::decode(body)?;
        let class = data.realtime_class().ok_or(Fault::Malformed)?;
        if sequence > self.highest {
            let advance = sequence - self.highest;
            self.seen = if advance >= u128::BITS as u64 {
                0
            } else {
                self.seen << advance
            };
            self.highest = sequence;
        }
        self.seen |= 1_u128 << age;
        if sequence <= self.latest[class as usize] {
            return Ok(None);
        }
        if let Some(meter) = meter
            && let Some(topic) = class.lua_topic()
        {
            meter.add("lua_received", topic, body.len());
            // With a single cursor the largest accepted sequence among
            // all Lua packets was the cutoff. Count newly useful arrivals.
            if self.latest[RealtimeClass::Lua as usize..]
                .iter()
                .any(|&v| v > sequence)
            {
                meter.add("lua_preserved", topic, body.len());
            }
        }
        self.latest[class as usize] = sequence;
        Ok(Some(data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_window_checks_both_edges_and_rejects_reuse_across_classes() {
        let mut r = Realtime::default();
        let pos = protocol::encode(&NetMsg::PlayerPosition(4, 5, true, true));
        let lua = protocol::encode(&NetMsg::ModRaw { data: vec![1] });
        assert!(r.receive(200, &pos).unwrap().is_some());
        assert!(r.receive(200, &lua).unwrap().is_none());
        assert!(r.receive(72, &lua).unwrap().is_none());
        assert!(r.receive(73, &lua).unwrap().is_some());
        assert!(r.receive(73, &[]).unwrap().is_none());
        assert!(r.receive(198, &pos).unwrap().is_none());
        assert!(r.receive(198, &lua).unwrap().is_none());
        assert!(r.receive(199, &lua).unwrap().is_some());
        assert!(r.receive(201, &pos).unwrap().is_some());
        assert!(r.receive(200, &lua).unwrap().is_none());
        assert!(r.receive(u64::MAX, &pos).unwrap().is_some());
        assert!(r.receive(u64::MAX - 127, &lua).unwrap().is_some());
    }

    #[test]
    fn invalid_or_ordered_messages_cannot_advance_realtime() {
        let mut r = Realtime::default();
        let end = protocol::encode(&NetMsg::EndRun);
        let pos = protocol::encode(&NetMsg::PlayerPosition(4, 5, true, true));
        for (sequence, body) in [(0, &pos[..]), (1000, &end[..]), (990, &[][..])] {
            assert!(matches!(r.receive(sequence, body), Err(Fault::Malformed)));
        }
        assert!(r.receive(1, &pos).unwrap().is_some());
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    fn snapshot(topic: u8) -> Vec<u8> {
        // Bitser table {topic, value={topic+5}, key=topic}. Key/value
        // hash order does not affect the fixed-width array prefix.
        protocol::encode(&NetMsg::ModRaw {
            data: vec![
                240,
                28,
                27 + topic,
                29,
                197,
                b'v',
                b'a',
                b'l',
                b'u',
                b'e',
                240,
                28,
                32 + topic,
                27,
                195,
                b'k',
                b'e',
                b'y',
                27 + topic,
            ],
        })
    }

    #[test]
    fn new_fps_does_not_hide_delayed_health_or_wallet() {
        let mut r = Realtime::default();
        let hp = snapshot(1);
        let wallet = snapshot(2);
        let fps = snapshot(3);
        assert!(r.receive(13, &fps).unwrap().is_some());
        assert!(r.receive(11, &hp).unwrap().is_some());
        assert!(r.receive(12, &wallet).unwrap().is_some());
        assert!(r.receive(10, &hp).unwrap().is_none());
        assert!(r.receive(11, &wallet).unwrap().is_none());
        assert!(r.receive(14, &wallet).unwrap().is_some());
    }

    #[test]
    fn all_periodic_topics_reorder_but_share_one_replay_window() {
        let legacy = protocol::encode(&NetMsg::ModRaw {
            data: vec![240, 27, 29],
        });
        let mut r = Realtime::default();
        assert!(r.receive(800, &legacy).unwrap().is_some());
        for i in 1..=6 {
            let topic = snapshot(i);
            let seq = 800 - u64::from(i);
            assert!(r.receive(seq, &topic).unwrap().is_some());
            assert!(r.receive(seq, &topic).unwrap().is_none());
            assert!(r.receive(seq - 10, &topic).unwrap().is_none());
            assert!(r.receive(seq, &legacy).unwrap().is_none());
        }
        // Unlabelled/unknown data remains in its original class.
        assert!(r.receive(780, &snapshot(7)).unwrap().is_none());
        assert!(r.receive(801, &snapshot(7)).unwrap().is_some());
        assert!(r.receive(799, &legacy).unwrap().is_none());
        assert!(r.receive(1000, &snapshot(1)).unwrap().is_some());
        assert!(r.receive(872, &snapshot(2)).unwrap().is_none());
        assert!(r.receive(873, &snapshot(2)).unwrap().is_some());
    }
}
