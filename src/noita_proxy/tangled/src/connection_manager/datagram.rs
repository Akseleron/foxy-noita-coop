//! Independent, expiring traffic in an admitted FEW5 room.
//! QUIC DATAGRAM has no causal relationship to the reliable message stream.
//! Application messages still carry session, run, sender, target and sequence.
use super::{
    Destination, NetError, NetworkEvent, OutboundMessage, PeerId, Reliability, Shared, Update,
};
use quinn::{Connection, SendDatagramError};
use std::sync::Arc;

// Below QUIC's initial path MTU including packet overhead. If the negotiated
// limit is even lower, keep the old stream route for a large best-effort RPC.
const MAX_BODY: usize = 1024;
const MAX_WIRE: usize = MAX_BODY + 64;

// All logical destinations of a guest share one QUIC connection. Quinn
// evicts the oldest queued datagrams first, including earlier recipients of
// the SAME input. Reserve room for a burst and decline *new* inputs before
// handing Quinn a long tail. A small room needs much less room for bursts.
const RESERVE: usize = 2 * MAX_WIRE;

fn admit(room_size: u32, space: usize, len: usize) -> bool {
    let target = 384 + 256 * room_size.saturating_sub(2).min(7) as usize;
    space >= len && RESERVE.saturating_sub(space) < target
}

pub(super) fn configure(config: &mut quinn::TransportConfig) {
    config.datagram_send_buffer_size(RESERVE);
    config.datagram_receive_buffer_size(Some(16 * MAX_WIRE));
}

fn allowed(
    server: bool,
    remote: PeerId,
    local: PeerId,
    msg: &OutboundMessage,
    limit: usize,
) -> bool {
    let Destination::One(dst) = msg.dst else {
        return false;
    };
    if msg.reliability != Reliability::Unreliable
        || msg.src == dst
        || msg.data.len() > MAX_BODY.min(limit.saturating_sub(64))
    {
        return false;
    }
    if server {
        remote != PeerId::HOST && remote == msg.src
    } else {
        remote == PeerId::HOST && dst == local
    }
}

impl Shared {
    pub(super) fn try_datagram(
        &self,
        hop: PeerId,
        msg: &OutboundMessage,
    ) -> Option<Result<(), NetError>> {
        if !self.recovery
            || msg.reliability != Reliability::Unreliable
            || msg.data.len() > MAX_BODY
            || msg.dst.is_broadcast()
        {
            return None;
        }
        let peer = self.direct_peers.get(&hop)?;
        if peer.revoked {
            return Some(Err(NetError::UnknownPeer));
        }
        let encoded = bitcode::encode(msg);
        if encoded.len() > MAX_WIRE || encoded.len() > peer.connection.max_datagram_size()? {
            return None;
        }
        if !admit(
            self.room_size.load(std::sync::atomic::Ordering::Relaxed),
            peer.connection.datagram_send_buffer_space(),
            encoded.len(),
        ) {
            return Some(Err(NetError::Dropped));
        }
        match peer.connection.send_datagram(encoded.into()) {
            Ok(()) => Some(Ok(())),
            Err(SendDatagramError::ConnectionLost(_)) => Some(Err(NetError::Disconnected)),
            Err(_) => None,
        }
    }
}

pub(super) async fn receive(shared: Arc<Shared>, conn: Connection, remote: PeerId) {
    let path = conn.stable_id();
    let server = shared.host_addr.is_none();
    while let Ok(bytes) = conn.read_datagram().await {
        if bytes.len() > MAX_WIRE {
            continue;
        }
        let Some(local) = shared.my_id.load() else {
            continue;
        };
        if !shared
            .direct_peers
            .get(&remote)
            .is_some_and(|p| !p.revoked && p.connection.stable_id() == path)
        {
            break;
        }
        let Ok(message) = bitcode::decode::<OutboundMessage>(&bytes) else {
            continue;
        };
        if !allowed(server, remote, local, &message, shared.limit) {
            continue;
        }
        if server
            && let Destination::One(dst) = message.dst
            && dst != PeerId::HOST
        {
            // A slow receiver cannot stall the reliable path of a third guest.
            // If that destination does not accept this datagram, let it expire.
            let _ = shared.try_datagram(dst, &message);
            continue;
        }
        shared.note_host_record(message.src);
        let event = NetworkEvent::Message(crate::Message {
            src: message.src,
            data: message.data,
        });
        let _ = shared.events.try_send(Update::Event(event));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Peer, Settings};
    use std::time::Duration;
    use tokio::time::{sleep, timeout};

    #[test]
    fn short_datagram_tail_keeps_room_for_simultaneous_recipients() {
        assert!(admit(2, RESERVE, MAX_WIRE));
        assert!(admit(2, RESERVE - 383, 156));
        assert!(!admit(2, RESERVE - 384, 156));
        for n in 2..=9 {
            for already_sent in 0..n - 1 {
                // A 157-byte datagram for every player plus 64 bytes of
                // control traffic must fit in one scheduling turn.
                assert!(admit(n, RESERVE - (already_sent as usize * 157 + 64), 157));
            }
        }
        assert!(!admit(250, 48, 49));
        assert!(!admit(2, 0, 1));
    }

    #[test]
    fn only_directed_best_effort_from_the_actual_source() {
        let local = PeerId(2);
        let remote = PeerId(4);
        let mut m = OutboundMessage {
            src: remote,
            dst: Destination::One(local),
            reliability: Reliability::Unreliable,
            data: vec![0; 30],
        };
        assert!(allowed(true, remote, PeerId::HOST, &m, 1024));
        assert!(allowed(false, PeerId::HOST, local, &m, 1024));
        assert!(!allowed(true, PeerId(3), PeerId::HOST, &m, 1024));
        assert!(!allowed(false, remote, local, &m, 1024));
        assert!(!allowed(false, PeerId::HOST, PeerId(1), &m, 1024));
        assert!(!allowed(true, remote, PeerId::HOST, &m, 80));
        m.reliability = Reliability::Reliable;
        assert!(!allowed(true, remote, PeerId::HOST, &m, 1024));
        m.dst = Destination::Broadcast;
        m.reliability = Reliability::Unreliable;
        assert!(!allowed(true, remote, PeerId::HOST, &m, 1024));
    }

    #[tokio::test]
    async fn fresh_input_crosses_a_full_reliable_writer_and_two_hops() {
        timeout(Duration::from_secs(5), async {
            let settings = Some(Settings::bounded(24704).with_session_recovery());
            let h = Peer::host("127.0.0.1:0".parse().unwrap(), settings.clone()).unwrap();
            let a = Peer::connect(h.local_addr(), settings.clone()).unwrap();
            let b = Peer::connect(h.local_addr(), settings).unwrap();
            while ![&h, &a, &b].iter().all(|p| p.iter_peer_ids().count() == 3) {
                sleep(Duration::from_millis(5)).await;
            }
            for p in [&h, &a, &b] {
                let _ = p.recv().count();
            }
            let aid = a.my_id().unwrap();
            let bid = b.my_id().unwrap();
            let mut held = Vec::new();
            for _ in 0..super::super::WRITER_DATA {
                held.push(a.shared.writer(PeerId::HOST).unwrap().reserve().unwrap());
                held.push(h.shared.writer(bid).unwrap().reserve().unwrap());
            }
            assert!(matches!(
                a.send(bid, vec![0], Reliability::Reliable),
                Err(NetError::Dropped)
            ));
            a.send(bid, vec![3, 4], Reliability::Unreliable).unwrap();
            while b.shared.inbound_channel.1.is_empty() {
                sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(
                b.recv().collect::<Vec<_>>(),
                [NetworkEvent::Message(crate::Message {
                    src: aid,
                    data: vec![3, 4]
                })]
            );
            assert_eq!(h.recv().count(), 0);
            drop(held);
            for (size, rel) in [
                (1500, Reliability::Unreliable),
                (1600, Reliability::Reliable),
            ] {
                a.send(bid, vec![1; size], rel).unwrap();
                while b.shared.inbound_channel.1.is_empty() {
                    sleep(Duration::from_millis(5)).await;
                }
                assert_eq!(
                    b.recv().collect::<Vec<_>>(),
                    [NetworkEvent::Message(crate::Message {
                        src: aid,
                        data: vec![1; size]
                    })]
                );
            }
        })
        .await
        .expect("QUIC paths should deliver independently");
    }
}
