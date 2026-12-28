//! Tangled - a work-in-progress UDP networking crate.

use std::{net::SocketAddr, sync::Arc};

use connection_manager::{
    ConnectionManager, Lease, OutboundMessage, RemotePeer, Shared, TangledInitError,
};

pub use error::NetError;

/// Generic maximum for applications that do not supply a smaller Settings limit.
pub const MAX_MESSAGE_LEN: usize = 64 * 1024 * 1024;

mod common;
mod connection_manager;
mod error;
mod helpers;

pub use common::*;
use tracing::debug;

/// Represents a network endpoint. Can be constructed in either `host` or `client` mode.
///
/// Client can only connect to hosts, but they are able to send messages to any other peer connected to the same host, including the host itself.
#[derive(Clone)]
pub struct Peer {
    shared: Arc<Shared>,
    _lease: Arc<Lease>,
}

impl Peer {
    fn new(
        bind_addr: SocketAddr,
        host_addr: Option<SocketAddr>,
        settings: Option<Settings>,
    ) -> Result<Self, TangledInitError> {
        let connection_manager = ConnectionManager::new(host_addr, settings, bind_addr)?;
        let shared = connection_manager.shared();
        if host_addr.is_none() {
            shared.remote_peers.insert(PeerId(0), RemotePeer);
            shared
                .inbound_channel
                .0
                .send(NetworkEvent::PeerConnected(PeerId(0)))
                .unwrap();
        }
        debug!("Starting connection manager");
        let lease = connection_manager.start()?;
        Ok(Peer {
            shared,
            _lease: Arc::new(lease),
        })
    }

    pub fn remove(&self, peer: PeerId) {
        self.shared.disconnect(peer);
    }

    /// The actual local UDP socket address, including an OS-assigned port.
    pub fn local_addr(&self) -> SocketAddr {
        self.shared.local_addr
    }

    /// Host at a specified `bind_addr`.
    pub fn host(
        bind_addr: SocketAddr,
        settings: Option<Settings>,
    ) -> Result<Self, TangledInitError> {
        Self::new(bind_addr, None, settings)
    }

    /// Connect to a specified `host_addr`.
    pub fn connect(
        host_addr: SocketAddr,
        settings: Option<Settings>,
    ) -> Result<Self, TangledInitError> {
        let local = if host_addr.ip().is_loopback() {
            SocketAddr::new(host_addr.ip(), 0)
        } else {
            "[::]:0".parse().unwrap()
        };
        Self::new(local, Some(host_addr), settings)
    }

    /// Measured transport counters, if a direct hop is available.
    pub fn direct_path(&self, peer: PeerId) -> Option<DirectPath> {
        self.shared.direct_path(peer)
    }

    /// Send a message to a specified single peer.
    pub fn send(
        &self,
        destination: PeerId,
        data: Vec<u8>,
        reliability: Reliability,
    ) -> Result<(), NetError> {
        self.send_internal(Destination::One(destination), data, reliability)
    }

    pub fn broadcast(&self, data: Vec<u8>, reliability: Reliability) -> Result<(), NetError> {
        self.send_internal(Destination::Broadcast, data, reliability)
    }

    fn send_internal(
        &self,
        destination: Destination,
        data: Vec<u8>,
        reliability: Reliability,
    ) -> Result<(), NetError> {
        self.shared.try_send(OutboundMessage {
            src: self.my_id().ok_or(NetError::Disconnected)?,
            dst: destination,
            data,
            reliability,
        })
    }

    /// Return an iterator over received messages.
    /// Does not block.
    pub fn recv(&self) -> impl Iterator<Item = NetworkEvent> + '_ {
        self.shared
            .inbound_channel
            .1
            .try_iter()
            .inspect(|_| self.shared.room.notify_one())
    }

    /// Return an iterator over received messages.
    /// Blocking.
    pub fn recv_blocking(&self) -> impl Iterator<Item = NetworkEvent> + '_ {
        self.shared
            .inbound_channel
            .1
            .iter()
            .inspect(|_| self.shared.room.notify_one())
    }

    /// Returns own `PeerId`, which can be used by any remote peer to send a message to this one.
    /// None is returned when not connected yet.
    pub fn my_id(&self) -> Option<PeerId> {
        self.shared.my_id.load()
    }

    /// Current state of the peer.
    pub fn state(&self) -> PeerState {
        self.shared.peer_state.load()
    }

    /// Iterate over connected peers, returning ther `PeerId`.
    pub fn iter_peer_ids(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.shared
            .remote_peers
            .iter()
            .map(|item| item.key().to_owned())
    }
}

#[cfg(test)]
mod test {
    use std::time::Duration;

    use tracing::info;

    use crate::{NetworkEvent, Peer, PeerId, Reliability, Settings, common::Message};

    async fn until(mut ready: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(8), async {
            while !ready() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("loopback condition was not reached");
    }

    fn queued(p: &Peer) -> usize {
        p.shared.inbound_channel.1.len()
    }

    async fn joined(peers: &[&Peer]) {
        until(|| {
            peers
                .iter()
                .all(|p| p.iter_peer_ids().count() == peers.len() && queued(p) >= peers.len())
        })
        .await;
    }

    #[test_log::test(tokio::test)]
    async fn test_create_host() {
        let addr = "127.0.0.1:0".parse().unwrap();
        let _host = Peer::host(addr, None).unwrap();
    }

    #[test_log::test(tokio::test)]
    async fn test_peer() {
        info!("Starting test_peer");
        let settings: Option<Settings> = Some(Default::default());
        let addr = "127.0.0.1:0".parse().unwrap();
        let host = Peer::host(addr, settings.clone()).unwrap();
        assert_eq!(host.shared.remote_peers.len(), 1);
        let peer = Peer::connect(host.local_addr(), settings.clone()).unwrap();
        joined(&[&host, &peer]).await;
        assert_eq!(peer.shared.remote_peers.len(), 2);
        let data = vec![128, 51, 32];
        peer.send(PeerId(0), data.clone(), Reliability::Reliable)
            .unwrap();
        until(|| queued(&host) >= 3).await;
        let host_events: Vec<_> = host.recv().collect();
        assert!(host_events.contains(&NetworkEvent::PeerConnected(PeerId(1))));
        assert!(host_events.contains(&NetworkEvent::Message(Message {
            data,
            src: PeerId(1)
        })));
        let peer_events: Vec<_> = peer.recv().collect();
        assert!(peer_events.contains(&NetworkEvent::PeerConnected(PeerId(0))));
        assert!(peer_events.contains(&NetworkEvent::PeerConnected(PeerId(1))));
        drop(peer);
        until(|| queued(&host) == 1).await;
        assert_eq!(
            host.recv().next(),
            Some(NetworkEvent::PeerDisconnected(PeerId(1)))
        );
        assert_eq!(host.shared.remote_peers.len(), 1);
    }

    #[test_log::test(tokio::test)]
    async fn test_broadcast() {
        let settings: Option<Settings> = Some(Default::default());
        let addr = "127.0.0.1:0".parse().unwrap();
        let host = Peer::host(addr, settings.clone()).unwrap();
        assert_eq!(host.shared.remote_peers.len(), 1);
        let peer1 = Peer::connect(host.local_addr(), settings.clone()).unwrap();
        let peer2 = Peer::connect(host.local_addr(), settings.clone()).unwrap();
        joined(&[&host, &peer1, &peer2]).await;
        assert_eq!(host.shared.remote_peers.len(), 3);

        let data = vec![123, 112, 51, 23];
        peer1
            .broadcast(data.clone(), Reliability::Reliable)
            .unwrap();
        until(|| queued(&host) >= 4 && queued(&peer2) >= 4).await;

        let host_events: Vec<_> = host.recv().collect();
        let peer1_events: Vec<_> = peer1.recv().collect();
        let peer2_events: Vec<_> = peer2.recv().collect();

        assert!(peer2_events.contains(&NetworkEvent::Message(Message {
            src: peer1.my_id().unwrap(),
            data: data.clone(),
        })));
        assert!(!peer1_events.contains(&NetworkEvent::Message(Message {
            src: peer1.my_id().unwrap(),
            data: data.clone(),
        })));
        assert!(host_events.contains(&NetworkEvent::Message(Message {
            src: peer1.my_id().unwrap(),
            data: data.clone(),
        })));
    }

    #[test_log::test(tokio::test)]
    async fn test_host_has_conn() {
        let settings: Option<Settings> = Some(Default::default());
        let addr = "127.0.0.1:0".parse().unwrap();
        let host = Peer::host(addr, settings.clone()).unwrap();
        joined(&[&host]).await;
        assert_eq!(
            host.recv().next(),
            Some(NetworkEvent::PeerConnected(PeerId(0)))
        );
    }

    #[test_log::test(tokio::test)]
    async fn test_single_connection_event() {
        let settings: Option<Settings> = Some(Default::default());
        let addr = "127.0.0.1:0".parse().unwrap();
        let host = Peer::host(addr, settings.clone()).unwrap();
        assert_eq!(host.shared.remote_peers.len(), 1);
        let peer1 = Peer::connect(host.local_addr(), settings.clone()).unwrap();
        joined(&[&host, &peer1]).await;

        assert_eq!(
            peer1.recv().next(),
            Some(NetworkEvent::PeerConnected(PeerId(0)))
        );
        assert_eq!(
            peer1.recv().next(),
            Some(NetworkEvent::PeerConnected(PeerId(1)))
        );

        assert_eq!(peer1.recv().next(), None);
    }

    #[test_log::test(tokio::test)]
    async fn test_p2p() {
        let settings: Option<Settings> = Some(Default::default());
        let addr = "127.0.0.1:0".parse().unwrap();
        let host = Peer::host(addr, settings.clone()).unwrap();
        assert_eq!(host.shared.remote_peers.len(), 1);
        let peer1 = Peer::connect(host.local_addr(), settings.clone()).unwrap();
        let peer2 = Peer::connect(host.local_addr(), settings.clone()).unwrap();
        joined(&[&host, &peer1, &peer2]).await;
        assert_eq!(host.shared.remote_peers.len(), 3);

        peer1
            .send(
                peer2.my_id().unwrap(),
                vec![123, 32, 51],
                Reliability::Reliable,
            )
            .unwrap();
        until(|| queued(&peer2) >= 4).await;
        let events = peer2.recv().collect::<Vec<_>>();
        assert!(events.contains(&NetworkEvent::Message(Message {
            src: peer1.my_id().unwrap(),
            data: vec![123, 32, 51],
        })))
    }

    #[test_log::test(tokio::test)]
    async fn test_p2p_ipv6() {
        let settings: Option<Settings> = Some(Default::default());
        let addr = "[::1]:0".parse().unwrap();
        let host = Peer::host(addr, settings.clone()).unwrap();
        assert_eq!(host.shared.remote_peers.len(), 1);
        let peer1 = Peer::connect(host.local_addr(), settings.clone()).unwrap();
        let peer2 = Peer::connect(host.local_addr(), settings.clone()).unwrap();
        joined(&[&host, &peer1, &peer2]).await;
        assert_eq!(host.shared.remote_peers.len(), 3);

        peer1
            .send(
                peer2.my_id().unwrap(),
                vec![123, 32, 51],
                Reliability::Reliable,
            )
            .unwrap();
        until(|| queued(&peer2) >= 4).await;
        let events = peer2.recv().collect::<Vec<_>>();
        assert!(events.contains(&NetworkEvent::Message(Message {
            src: peer1.my_id().unwrap(),
            data: vec![123, 32, 51],
        })))
    }

    #[test_log::test(tokio::test)]
    async fn test_p2p_ipv6_2() {
        let settings: Option<Settings> = Some(Default::default());
        let baddr = "[::]:0".parse().unwrap();
        let host = Peer::host(baddr, settings.clone()).unwrap();
        let port = host.local_addr().port();
        let addr = format!("[::1]:{port}").parse().unwrap();
        let addr2 = format!("127.0.0.1:{port}").parse().unwrap();
        assert_eq!(host.shared.remote_peers.len(), 1);
        let peer1 = Peer::connect(addr, settings.clone()).unwrap();
        let peer2 = Peer::connect(addr2, settings.clone()).unwrap();
        joined(&[&host, &peer1, &peer2]).await;
        assert_eq!(host.shared.remote_peers.len(), 3);

        peer1
            .send(
                peer2.my_id().unwrap(),
                vec![123, 32, 51],
                Reliability::Reliable,
            )
            .unwrap();
        until(|| queued(&peer2) >= 4).await;
        let events = peer2.recv().collect::<Vec<_>>();
        assert!(events.contains(&NetworkEvent::Message(Message {
            src: peer1.my_id().unwrap(),
            data: vec![123, 32, 51],
        })))
    }
    #[tokio::test]
    async fn full_destination_does_not_admit_partial_broadcast_or_block_another_peer() {
        let host = Peer::host("127.0.0.1:0".parse().unwrap(), None).unwrap();
        let slow = Peer::connect(host.local_addr(), None).unwrap();
        let fast = Peer::connect(host.local_addr(), None).unwrap();
        joined(&[&host, &slow, &fast]).await;
        slow.recv().for_each(drop);
        fast.recv().for_each(drop);
        // Current-thread runtime. Nothing drains the sender until we await.
        let mut count = 0u16;
        loop {
            let result = host.send(
                slow.my_id().unwrap(),
                count.to_le_bytes().to_vec(),
                Reliability::Reliable,
            );
            if matches!(result, Err(crate::NetError::Dropped)) {
                break;
            }
            result.unwrap();
            count += 1;
            assert!(count <= 64);
        }
        assert_eq!(count, 32);
        assert!(matches!(
            host.broadcast(vec![99], Reliability::Reliable),
            Err(crate::NetError::Dropped)
        ));
        host.send(fast.my_id().unwrap(), vec![55], Reliability::Reliable)
            .unwrap();
        until(|| queued(&fast) > 0 && queued(&slow) >= count as usize).await;
        assert_eq!(
            fast.recv().collect::<Vec<_>>(),
            vec![NetworkEvent::Message(Message {
                src: PeerId::HOST,
                data: vec![55]
            })]
        );
        for (i, event) in slow.recv().enumerate() {
            assert_eq!(
                event,
                NetworkEvent::Message(Message {
                    src: PeerId::HOST,
                    data: (i as u16).to_le_bytes().to_vec()
                })
            );
        }
        host.broadcast(vec![66], Reliability::Reliable).unwrap();
        until(|| queued(&fast) == 1 && queued(&slow) == 1).await;
    }

    #[tokio::test]
    async fn framed_chunks_keep_exact_boundaries_under_simultaneous_writes() {
        for settings in [
            Settings::bounded(24704),
            Settings::bounded(24704).with_session_recovery(),
        ] {
            let host = Peer::host("127.0.0.1:0".parse().unwrap(), Some(settings.clone())).unwrap();
            let guest = Peer::connect(host.local_addr(), Some(settings)).unwrap();
            joined(&[&host, &guest]).await;
            host.recv().for_each(drop);
            guest.recv().for_each(drop);
            let guest_id = guest.my_id().unwrap();
            let sizes = [
                1, 125, 126, 255, 256, 1167, 1200, 1536, 24512, 4, 17, 16_384, 2,
            ];
            let mut to_host = Vec::new();
            let mut to_guest = Vec::new();
            for (index, size) in sizes.into_iter().enumerate() {
                let body = |marker: usize| {
                    (0..size)
                        .map(|i| (marker + index * 19 + i * 7) as u8)
                        .collect::<Vec<_>>()
                };
                let request = body(5);
                let reply = body(241);
                guest
                    .send(PeerId::HOST, request.clone(), Reliability::Reliable)
                    .unwrap();
                host.send(guest_id, reply.clone(), Reliability::Reliable)
                    .unwrap();
                to_host.push(NetworkEvent::Message(Message {
                    src: guest_id,
                    data: request,
                }));
                to_guest.push(NetworkEvent::Message(Message {
                    src: PeerId::HOST,
                    data: reply,
                }));
            }
            until(|| queued(&host) == sizes.len() && queued(&guest) == sizes.len()).await;
            assert_eq!(host.recv().collect::<Vec<_>>(), to_host);
            assert_eq!(guest.recv().collect::<Vec<_>>(), to_guest);
        }
    }

    #[tokio::test]
    async fn path_counters_only_describe_real_hops_and_reset_on_removal() {
        let cfg = Some(Settings::bounded(24704).with_session_recovery());
        let host = Peer::host("127.0.0.1:0".parse().unwrap(), cfg.clone()).unwrap();
        let a = Peer::connect(host.local_addr(), cfg.clone()).unwrap();
        let b = Peer::connect(host.local_addr(), cfg).unwrap();
        joined(&[&host, &a, &b]).await;
        let aid = a.my_id().unwrap();
        let bid = b.my_id().unwrap();
        assert!(a.direct_path(aid).is_none());
        assert!(a.direct_path(bid).is_none());
        assert!(host.direct_path(PeerId::HOST).is_none());
        a.send(bid, vec![42; 128], Reliability::Unreliable).unwrap();
        until(|| {
            b.direct_path(PeerId::HOST)
                .is_some_and(|p| p.received_datagrams > 0)
        })
        .await;
        let path = a.direct_path(PeerId::HOST).unwrap();
        assert!(path.sent_datagrams > 0 && path.sent_bytes >= 128 && path.sent_packets > 0);
        let back = host.direct_path(aid).unwrap();
        assert!(back.received_datagrams > 0 && back.received_bytes >= 128 && back.window_bytes > 0);
        assert!(host.direct_path(bid).unwrap().sent_datagrams > 0);
        assert!(path.counters.udp > 0 && back.counters.udp > 0);
        let payload = vec![7; 4096];
        a.send(PeerId::HOST, payload.clone(), Reliability::Reliable)
            .unwrap();
        // Bitcode can pack long runs of small byte values. Check the
        // actual payload independently from the on-wire counters.
        until(|| {
            host.recv().any(|e| {
                e == NetworkEvent::Message(Message {
                    src: aid,
                    data: payload.clone(),
                })
            })
        })
        .await;
        until(|| {
            a.direct_path(PeerId::HOST).is_some_and(|p| {
                p.counters.udp > path.counters.udp
                    && p.counters.streams > path.counters.streams
                    && p.sent_bytes > path.sent_bytes
            }) && host.direct_path(aid).is_some_and(|p| {
                p.counters.acks > back.counters.acks && p.received_bytes > back.received_bytes
            })
        })
        .await;
        host.remove(aid);
        assert!(host.direct_path(aid).is_none());
        assert!(host.direct_path(bid).is_some());
    }

    #[tokio::test]
    async fn bounded_receiver_releases_in_order_after_consumer_pause() {
        let host = Peer::host("127.0.0.1:0".parse().unwrap(), None).unwrap();
        let peer = Peer::connect(host.local_addr(), None).unwrap();
        joined(&[&host, &peer]).await;
        host.recv().for_each(drop);
        assert_eq!(host.shared.inbound_channel.1.capacity(), Some(256));
        let id = peer.my_id().unwrap();
        for index in 0..720u16 {
            until(|| {
                match peer.send(
                    PeerId::HOST,
                    index.to_le_bytes().to_vec(),
                    Reliability::Reliable,
                ) {
                    Ok(()) => true,
                    Err(crate::NetError::Dropped) => false,
                    Err(e) => panic!("premature send failure {e}"),
                }
            })
            .await;
        }
        until(|| queued(&host) == 256).await;
        let mut got = 0;
        until(|| {
            for event in host.recv() {
                assert_eq!(
                    event,
                    NetworkEvent::Message(Message {
                        src: id,
                        data: (got as u16).to_le_bytes().to_vec()
                    })
                );
                got += 1;
            }
            got == 720
        })
        .await;
        assert_eq!(host.state(), crate::PeerState::Connected);
    }

    #[tokio::test]
    async fn only_last_handle_closes_and_host_removal_stops_relay() {
        let host = Peer::host("127.0.0.1:0".parse().unwrap(), None).unwrap();
        let original = Peer::connect(host.local_addr(), None).unwrap();
        let peer = original.clone();
        let other = Peer::connect(host.local_addr(), None).unwrap();
        joined(&[&host, &peer, &other]).await;
        let id = peer.my_id().unwrap();
        drop(original);
        peer.send(PeerId::HOST, vec![7], Reliability::Reliable)
            .unwrap();
        until(|| queued(&host) == 4).await;
        // A guest cannot close its neighbor's connection.
        other.remove(id);
        assert_eq!(other.iter_peer_ids().count(), 3);
        host.remove(id);
        assert!(matches!(
            host.send(id, vec![8], Reliability::Reliable),
            Err(crate::NetError::UnknownPeer)
        ));
        until(|| {
            peer.state() == crate::PeerState::Disconnected
                && other.iter_peer_ids().count() == 2
                && queued(&host) == 5
        })
        .await;
        assert!(matches!(
            peer.send(PeerId::HOST, vec![1], Reliability::Reliable),
            Err(crate::NetError::Disconnected)
        ));
        let replacement = Peer::connect(host.local_addr(), None).unwrap();
        until(|| replacement.iter_peer_ids().count() == 3).await;
        assert_ne!(replacement.my_id(), Some(id));
        let weak = std::sync::Arc::downgrade(&replacement.shared);
        drop(replacement);
        until(|| weak.upgrade().is_none() && host.iter_peer_ids().count() == 2).await;
    }

    #[tokio::test]
    async fn smaller_frame_limit_guards_local_send_and_remote_length() {
        let host =
            Peer::host("127.0.0.1:0".parse().unwrap(), Some(Settings::bounded(160))).unwrap();
        let peer = Peer::connect(host.local_addr(), None).unwrap();
        joined(&[&host, &peer]).await;
        let id = peer.my_id().unwrap();
        host.send(id, vec![1; 96], Reliability::Reliable).unwrap();
        assert!(matches!(
            host.send(id, vec![1; 97], Reliability::Reliable),
            Err(crate::NetError::MessageTooLong)
        ));
        until(|| queued(&peer) == 3).await;
        peer.send(PeerId::HOST, (0..=255).collect(), Reliability::Reliable)
            .unwrap();
        until(|| {
            host.iter_peer_ids().count() == 1 && peer.state() == crate::PeerState::Disconnected
        })
        .await;
        assert!(host.recv().all(|e| !matches!(e, NetworkEvent::Message(_))));
    }
}
