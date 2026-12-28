//! Replacement paths for an *acknowledged application session*.
//!
//! QUIC backs off lost probes exponentially. On an extended blackout, an
//! established connection can remain quiet for tens of seconds or even run
//! out its idle timer. Make one bounded attempt at a new connection to the
//! same endpoint. Keep the old path until both ends prove continuity. This
//! requires the application to replay its own unacknowledged suffix.
//!
//! This does not establish a trusted first contact. The standalone direct
//! mode is still intended for a trusted LAN or an existing private tunnel.
use super::{DirectConnectionError as Error, DirectPeer, PeerId, Shared};
use quinn::{Connection, Endpoint, RecvStream, SendStream, crypto::rustls::HandshakeData};
use ring::hmac;
use std::{sync::Arc, time::Duration};
use tokio::time::{Instant, sleep, timeout};
use tracing::{debug, info};

pub(super) const ALPN: &[u8] = b"foxy-ew/5";
const SILENCE: Duration = Duration::from_secs(7);
const ATTEMPT: Duration = Duration::from_secs(5);
const CHECK: Duration = Duration::from_secs(1);
const HEADER: usize = 2 + 8;
const RECORD: usize = HEADER + 32;
const CLIENT: u8 = 1;
const SERVER: u8 = 2;

#[derive(Clone)]
pub(super) struct Identity {
    key: Arc<hmac::Key>,
    pub generation: u64,
}

fn exported(connection: &Connection, label: &[u8]) -> Result<[u8; 32], Error> {
    let mut bytes = [0; 32];
    connection
        .export_keying_material(&mut bytes, label, ALPN)
        .map_err(|_| Error::InitialExchangeFailed)?;
    Ok(bytes)
}

impl Identity {
    fn new(connection: &Connection) -> Result<Self, Error> {
        let secret = exported(connection, b"EXPORTER-FoxyEW-session-v1")?;
        Ok(Self {
            key: Arc::new(hmac::Key::new(hmac::HMAC_SHA256, &secret)),
            generation: 0,
        })
    }

    pub fn supersedes(&self, current: &Self) -> bool {
        self.generation > current.generation && Arc::ptr_eq(&self.key, &current.key)
    }

    fn header(&self, id: PeerId) -> [u8; HEADER] {
        let mut header = [0; HEADER];
        header[..2].copy_from_slice(&id.0.to_le_bytes());
        header[2..].copy_from_slice(&self.generation.to_le_bytes());
        header
    }

    fn input(&self, role: u8, id: PeerId, channel: &[u8; 32]) -> [u8; 1 + HEADER + 32] {
        let mut value = [0; 1 + HEADER + 32];
        value[0] = role;
        value[1..=HEADER].copy_from_slice(&self.header(id));
        value[1 + HEADER..].copy_from_slice(channel);
        value
    }

    fn record(&self, role: u8, id: PeerId, channel: &[u8; 32]) -> [u8; RECORD] {
        let mut record = [0; RECORD];
        record[..HEADER].copy_from_slice(&self.header(id));
        let tag = hmac::sign(&self.key, &self.input(role, id, channel));
        record[HEADER..].copy_from_slice(tag.as_ref());
        record
    }

    fn check(
        &self,
        role: u8,
        id: PeerId,
        channel: &[u8; 32],
        record: &[u8; RECORD],
    ) -> Result<(), Error> {
        if record[..HEADER] != self.header(id) {
            return Err(Error::InitialExchangeFailed);
        }
        hmac::verify(&self.key, &self.input(role, id, channel), &record[HEADER..])
            .map_err(|_| Error::InitialExchangeFailed)
    }
}

fn binding(connection: &Connection) -> Result<[u8; 32], Error> {
    let protocol = connection
        .handshake_data()
        .and_then(|value| value.downcast::<HandshakeData>().ok())
        .and_then(|data| data.protocol);
    if protocol.as_deref() != Some(ALPN) {
        return Err(Error::IncompatibleVersion);
    }
    exported(connection, b"EXPORTER-FoxyEW-path-v1")
}

async fn read(recv: &mut RecvStream) -> Result<[u8; RECORD], Error> {
    let mut record = [0; RECORD];
    recv.read_exact(&mut record)
        .await
        .map_err(|_| Error::InitialExchangeFailed)?;
    Ok(record)
}

pub(super) async fn accept(shared: Arc<Shared>, conn: Connection) -> Result<(), Error> {
    let channel = binding(&conn)?;
    let (mut send, mut recv) = conn.accept_bi().await?;
    let request = read(&mut recv).await?;
    let requested = PeerId(u16::from_le_bytes(request[..2].try_into().unwrap()));
    let (id, identity) = if requested == PeerId::HOST {
        if request != [0; RECORD] {
            return Err(Error::InitialExchangeFailed);
        }
        (shared.allocate_id()?, Identity::new(&conn)?)
    } else {
        let current = shared
            .current_identity(requested)
            .ok_or(Error::InitialExchangeFailed)?;
        let replacement = Identity {
            key: current.key.clone(),
            generation: u64::from_le_bytes(request[2..HEADER].try_into().unwrap()),
        };
        if !replacement.supersedes(&current) {
            return Err(Error::InitialExchangeFailed);
        }
        replacement.check(CLIENT, requested, &channel, &request)?;
        (requested, replacement)
    };
    send.write_all(&identity.record(SERVER, id, &channel))
        .await
        .map_err(|_| Error::InitialExchangeFailed)?;
    let mut confirmed = [0u8];
    recv.read_exact(&mut confirmed)
        .await
        .map_err(|_| Error::InitialExchangeFailed)?;
    if confirmed != [1] {
        return Err(Error::InitialExchangeFailed);
    }
    DirectPeer::attach(shared, conn, id, send, recv, None, Some(identity)).await
}

struct Proposal {
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
    id: PeerId,
    identity: Identity,
}

impl Proposal {
    // The short attempt timeout must end before this write. A timeout
    // afterwards could drop the very path the host has just committed.
    async fn confirm(mut self, shared: Arc<Shared>) -> Result<(), Error> {
        self.send
            .write_all(&[1])
            .await
            .map_err(|_| Error::InitialExchangeFailed)?;
        DirectPeer::attach(
            shared,
            self.conn,
            PeerId::HOST,
            self.send,
            self.recv,
            Some(self.id),
            Some(self.identity),
        )
        .await
    }
}

pub(super) async fn connect(
    shared: Arc<Shared>,
    conn: Connection,
    previous: Option<Identity>,
) -> Result<(), Error> {
    propose(&shared, conn, previous)
        .await?
        .confirm(shared)
        .await
}

async fn propose(
    shared: &Shared,
    conn: Connection,
    previous: Option<Identity>,
) -> Result<Proposal, Error> {
    let channel = binding(&conn)?;
    let (mut send, mut recv): (SendStream, RecvStream) = conn.open_bi().await?;
    let (expected, identity, request) = if let Some(identity) = previous {
        let id = shared.my_id.load().ok_or(Error::InitialExchangeFailed)?;
        let request = identity.record(CLIENT, id, &channel);
        (Some(id), identity, request)
    } else {
        (None, Identity::new(&conn)?, [0; RECORD])
    };
    send.write_all(&request)
        .await
        .map_err(|_| Error::InitialExchangeFailed)?;
    let response = read(&mut recv).await?;
    let id = PeerId(u16::from_le_bytes(response[..2].try_into().unwrap()));
    if id == PeerId::HOST || expected.is_some_and(|prior| prior != id) {
        return Err(Error::InitialExchangeFailed);
    }
    identity.check(SERVER, id, &channel, &response)?;
    Ok(Proposal {
        conn,
        send,
        recv,
        id,
        identity,
    })
}

/// One datagram burst after a blackout can be the contents of the old
/// connection's loss probe. Require progress in two consecutive samples
/// before restarting a silent path's seven-second timer.
struct Silence {
    previous: Option<(usize, u32)>,
    last: Instant,
    single_burst: bool,
}

impl Silence {
    fn new(now: Instant) -> Self {
        Self {
            previous: None,
            last: now,
            single_burst: false,
        }
    }

    fn should_renew(&mut self, now: Instant, path: usize, records: u32) -> bool {
        let prior = self.previous.replace((path, records));
        let silent = now.saturating_duration_since(self.last) >= SILENCE;
        if prior != self.previous {
            if silent && !self.single_burst && prior.is_some_and(|(old, _)| old == path) {
                self.single_burst = true;
                return false;
            }
            self.single_burst = false;
            self.last = now;
            return false;
        }
        self.single_burst = false;
        silent
    }
}

/// Runs only on the connecting side. A QUIC ACK, keepalive or relayed
/// packet from a third player can arrive for tens of seconds while the
/// host's ordered Hello is still stuck. Observe host messages instead.
pub(super) async fn monitor(shared: Arc<Shared>, endpoint: Endpoint) {
    let Some(address) = shared.host_addr else {
        return;
    };
    let mut silence = Silence::new(Instant::now());
    let mut attempt = 0u64;
    while shared.keep_alive.load(std::sync::atomic::Ordering::Acquire) {
        sleep(CHECK).await;
        let Some((id, records, mut identity)) =
            shared.direct_peers.get(&PeerId::HOST).and_then(|peer| {
                Some((
                    peer.connection.stable_id(),
                    shared
                        .host_records
                        .load(std::sync::atomic::Ordering::Relaxed),
                    peer.identity.clone()?,
                ))
            })
        else {
            break;
        };
        if !silence.should_renew(Instant::now(), id, records) {
            continue;
        }
        let Some(next) = attempt.max(identity.generation).checked_add(1) else {
            break;
        };
        attempt = next;
        identity.generation = attempt;
        let Ok(pending) = endpoint.connect(address, "tangled") else {
            break;
        };
        let result = timeout(ATTEMPT, async {
            let conn = pending.await?;
            if !shared
                .current_identity(PeerId::HOST)
                .is_some_and(|old| identity.supersedes(&old))
            {
                return Err(Error::InitialExchangeFailed);
            }
            propose(&shared, conn, Some(identity)).await
        })
        .await;
        let committed = match result {
            Ok(Ok(proposal)) => proposal.confirm(shared.clone()).await.is_ok(),
            _ => false,
        };
        if committed {
            info!("Reopened silent QUIC path, generation {attempt}");
        } else {
            debug!("Path renewal pending, generation {attempt}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NetworkEvent, Peer, PeerState, Reliability, Settings};

    #[test]
    fn one_delayed_burst_does_not_buy_seven_more_seconds() {
        let start = Instant::now();
        let mut path = Silence::new(start);
        let mut sample =
            |seconds, id, n| path.should_renew(start + Duration::from_secs(seconds), id, n);
        assert!(!sample(0, 5, 11));
        assert!(!sample(6, 5, 11));
        assert!(sample(7, 5, 11));
        assert!(!sample(12, 5, 15)); // Four queued packets arrived together.
        assert!(sample(13, 5, 15)); // No second progress, resume attempts.
        assert!(!sample(18, 5, 19));
        assert!(!sample(19, 5, 20)); // Sustained recovery.
        assert!(!sample(25, 5, 20));
        assert!(sample(26, 5, 20));
        assert!(!sample(31, 6, 20)); // A replacement is immediately active.
        assert!(!sample(37, 6, 20));
        assert!(sample(38, 6, 20));
    }

    fn settings() -> Option<Settings> {
        Some(Settings::bounded(24704).with_session_recovery())
    }

    async fn until(mut condition: impl FnMut() -> bool) {
        timeout(Duration::from_secs(5), async {
            while !condition() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("Private QUIC condition did not settle");
    }

    fn generation(peer: &Peer, remote: PeerId) -> Option<u64> {
        Some(peer.shared.current_identity(remote)?.generation)
    }

    async fn retry(peer: &Peer, host: &Peer, identity: Identity) -> Result<(), Error> {
        let pending = peer
            ._lease
            .endpoint
            .connect(host.local_addr(), "tangled")
            .unwrap();
        timeout(Duration::from_secs(4), async {
            connect(peer.shared.clone(), pending.await?, Some(identity)).await
        })
        .await
        .expect("Replacement exchange did not finish")
    }

    struct Suspended {
        host: Peer,
        guest: Peer,
        id: PeerId,
        _listener: Endpoint,
        task: tokio::task::JoinHandle<Result<(), Error>>,
        conn: Connection,
        send: SendStream,
        recv: RecvStream,
        identity: Identity,
    }

    async fn after_approval() -> Suspended {
        let host = Peer::host("127.0.0.1:0".parse().unwrap(), settings()).unwrap();
        let guest = Peer::connect(host.local_addr(), settings()).unwrap();
        until(|| host.iter_peer_ids().count() == 2 && guest.iter_peer_ids().count() == 2).await;
        let id = guest.my_id().unwrap();
        let _ = guest.recv().count();
        let _ = host.recv().count();

        // A second test-only listener allows us to suspend the acceptor
        // after verifying the same credentials as a normal path renewal.
        let listener = Endpoint::server(
            super::super::server_config(true),
            "127.0.0.1:0".parse().unwrap(),
        )
        .unwrap();
        let mut next = guest.shared.current_identity(PeerId::HOST).unwrap();
        next.generation += 1;
        let pending = guest
            ._lease
            .endpoint
            .connect(listener.local_addr().unwrap(), "tangled")
            .unwrap();
        let shared = guest.shared.clone();
        let task =
            tokio::spawn(async move { connect(shared, pending.await.unwrap(), Some(next)).await });
        let conn = listener.accept().await.unwrap().await.unwrap();
        let channel = binding(&conn).unwrap();
        let (mut send, mut recv) = conn.accept_bi().await.unwrap();
        let request = read(&mut recv).await.unwrap();
        let mut identity = host.shared.current_identity(id).unwrap();
        identity.generation = 1;
        identity.check(CLIENT, id, &channel, &request).unwrap();
        send.write_all(&identity.record(SERVER, id, &channel))
            .await
            .unwrap();
        Suspended {
            host,
            guest,
            id,
            _listener: listener,
            task,
            conn,
            send,
            recv,
            identity,
        }
    }

    #[tokio::test]
    async fn uncommitted_path_leaves_the_incumbent_usable() {
        let Suspended {
            host,
            guest,
            id,
            _listener,
            task,
            conn,
            send,
            mut recv,
            ..
        } = after_approval().await;
        // The confirmation left the guest but wasn't processed by the host
        // before the accept task expired. An authenticated reply authorizes
        // a candidate, but it does not yet prove that it became the live path.
        let mut confirmation = [0];
        recv.read_exact(&mut confirmation).await.unwrap();
        assert_eq!(confirmation, [1]);
        drop((recv, send, conn));
        let result = timeout(Duration::from_secs(2), task)
            .await
            .expect("guest waited after provisional stream closed")
            .unwrap();
        assert!(result.is_err(), "promoted an uncommitted candidate");
        assert_eq!(generation(&guest, PeerId::HOST), Some(0));
        assert_eq!(generation(&host, id), Some(0));
        assert_eq!(guest.state(), PeerState::Connected);
        host.send(id, vec![28], Reliability::Reliable).unwrap();
        until(|| guest.shared.inbound_channel.1.len() >= 1).await;
        assert!(matches!(guest.recv().collect::<Vec<_>>().as_slice(),
                         [NetworkEvent::Message(m)] if m.data == [28]));
        let mut identity = guest.shared.current_identity(PeerId::HOST).unwrap();
        identity.generation = 2;
        retry(&guest, &host, identity).await.unwrap();
        until(|| generation(&guest, PeerId::HOST) == Some(2) && generation(&host, id) == Some(2))
            .await;
        assert_eq!(guest.my_id(), Some(id));
    }

    #[tokio::test]
    async fn revoked_while_confirmation_is_in_flight_cannot_rejoin() {
        let Suspended {
            host,
            guest,
            id,
            _listener,
            task,
            conn,
            send,
            mut recv,
            identity,
        } = after_approval().await;
        let mut confirmation = [0];
        recv.read_exact(&mut confirmation).await.unwrap();
        assert_eq!(confirmation, [1]);
        host.remove(id);
        assert!(
            DirectPeer::attach(
                host.shared.clone(),
                conn,
                id,
                send,
                recv,
                None,
                Some(identity),
            )
            .await
            .is_err()
        );
        assert!(
            timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        until(|| guest.state() == PeerState::Disconnected && host.iter_peer_ids().count() == 1)
            .await;
        assert!(host.shared.current_identity(id).is_none());
        assert_eq!(
            host.recv().collect::<Vec<_>>(),
            [NetworkEvent::PeerDisconnected(id)]
        );
    }

    // The guest has written its confirmation, but the host has not seen
    // it yet. Exercise the real transport in this window. A FIN or STOP
    // on either half of the old stream must not evict the guest.
    #[tokio::test]
    async fn delayed_confirmation_does_not_close_the_incumbent() {
        let Suspended {
            host,
            guest,
            id,
            _listener,
            task,
            conn,
            send,
            mut recv,
            identity,
        } = after_approval().await;
        assert_eq!(generation(&guest, PeerId::HOST), Some(0));

        // The sender in the old host stream must remain usable too.
        // Simply keeping a Connection clone alive does not keep streams open.
        for marker in 0..8 {
            sleep(Duration::from_millis(25)).await;
            assert_eq!(
                generation(&host, id),
                Some(0),
                "old stream ended before confirmation"
            );
            host.send(id, vec![marker], Reliability::Reliable).unwrap();
            until(|| !guest.shared.inbound_channel.1.is_empty()).await;
            assert!(matches!(guest.recv().collect::<Vec<_>>().as_slice(),
                             [NetworkEvent::Message(m)] if m.data == [marker]));
            assert_eq!(generation(&guest, PeerId::HOST), Some(0));
        }
        let mut confirmed = [0];
        recv.read_exact(&mut confirmed).await.unwrap();
        assert_eq!(confirmed, [1]);
        DirectPeer::attach(
            host.shared.clone(),
            conn,
            id,
            send,
            recv,
            None,
            Some(identity),
        )
        .await
        .unwrap();
        timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(generation(&guest, PeerId::HOST), Some(1));
        until(|| generation(&host, id) == Some(1) && host.shared.inbound_channel.1.len() >= 1)
            .await;
        assert_eq!(
            host.recv().collect::<Vec<_>>(),
            [NetworkEvent::PeerConnected(id)]
        );
        host.send(id, vec![42], Reliability::Reliable).unwrap();
        until(|| {
            guest
                .recv()
                .any(|e| matches!(e,NetworkEvent::Message(m) if m.data==[42]))
        })
        .await;
        assert_eq!(guest.state(), PeerState::Connected);
        assert_eq!(guest.my_id(), Some(id));
    }

    #[tokio::test]
    async fn replace_without_departure_and_reconcile_other_peers() {
        let host = Peer::host("127.0.0.1:0".parse().unwrap(), settings()).unwrap();
        let guest = Peer::connect(host.local_addr(), settings()).unwrap();
        let other = Peer::connect(host.local_addr(), settings()).unwrap();
        until(|| {
            [&host, &guest, &other]
                .iter()
                .all(|p| p.iter_peer_ids().count() == 3)
        })
        .await;
        let id = guest.my_id().unwrap();
        let third = other.my_id().unwrap();
        let original = guest.shared.current_identity(PeerId::HOST).unwrap();
        for p in [&host, &guest, &other] {
            let _ = p.recv().count();
        }
        let vanished = PeerId(511);
        guest
            .shared
            .remote_peers
            .insert(vanished, crate::RemotePeer);
        guest.shared.remote_peers.remove(&third);

        for attempt in 1..=3 {
            let mut identity = original.clone();
            identity.generation = attempt;
            retry(&guest, &host, identity).await.unwrap();
            until(|| {
                generation(&guest, PeerId::HOST) == Some(attempt)
                    && generation(&host, id) == Some(attempt)
                    && guest.shared.remote_peers.contains_key(&third)
                    && !guest.shared.remote_peers.contains_key(&vanished)
                    && guest.shared.inbound_channel.1.len() >= 2
                    && host.shared.inbound_channel.1.len() >= 1
            })
            .await;
            assert_eq!(guest.my_id(), Some(id));
            assert_eq!(host.iter_peer_ids().count(), 3);
            assert_eq!(
                host.recv().collect::<Vec<_>>(),
                [NetworkEvent::PeerConnected(id)]
            );
            let events = guest.recv().collect::<Vec<_>>();
            assert!(events.contains(&NetworkEvent::PeerConnected(PeerId::HOST)));
            assert!(events.contains(&NetworkEvent::PeerConnected(third)));
            assert!(!events.contains(&NetworkEvent::PeerDisconnected(PeerId::HOST)));
            assert_eq!(other.recv().count(), 0);
            guest
                .send(third, vec![attempt as u8], Reliability::Reliable)
                .unwrap();
            until(|| other.shared.inbound_channel.1.len() >= 1).await;
            assert_eq!(
                other.recv().collect::<Vec<_>>(),
                [NetworkEvent::Message(crate::Message {
                    src: id,
                    data: vec![attempt as u8]
                })]
            );
        }
        let mut stale = original.clone();
        stale.generation = 2;
        assert!(retry(&guest, &host, stale).await.is_err());
        let mut wrong = other.shared.current_identity(PeerId::HOST).unwrap();
        wrong.generation = 10;
        assert!(retry(&guest, &host, wrong).await.is_err());
        assert_eq!(generation(&host, id), Some(3));
        assert_eq!(generation(&host, third), Some(0));
        assert_eq!(
            host.shared
                .next_id
                .load(std::sync::atomic::Ordering::Relaxed),
            3
        );
        host.remove(id);
        assert!(host.shared.current_identity(id).is_none());
        until(|| guest.state() == PeerState::Disconnected && host.iter_peer_ids().count() == 2)
            .await;
        assert_eq!(other.iter_peer_ids().count(), 2);
    }

    // During a run switch, the host may ACK incoming UDP packets while
    // the first ordered Hello remains behind a missing QUIC stream segment.
    // Forwarded guest traffic must not count as a host heartbeat either.
    #[tokio::test]
    async fn transport_acks_and_relayed_messages_do_not_hide_a_silent_host() {
        let host = Peer::host("127.0.0.1:0".parse().unwrap(), settings()).unwrap();
        let guest = Peer::connect(host.local_addr(), settings()).unwrap();
        let other = Peer::connect(host.local_addr(), settings()).unwrap();
        until(|| {
            [&host, &guest, &other]
                .iter()
                .all(|p| p.iter_peer_ids().count() == 3)
        })
        .await;
        let id = guest.my_id().unwrap();
        let third = other.my_id().unwrap();
        let mut relayed = 0;
        let mut received = 0;
        let end = Instant::now() + SILENCE + Duration::from_secs(5);
        while Instant::now() < end && generation(&guest, PeerId::HOST) == Some(0) {
            guest
                .send(PeerId::HOST, vec![1], Reliability::Reliable)
                .unwrap();
            other.send(id, vec![2], Reliability::Unreliable).unwrap();
            host.send(third, vec![3], Reliability::Unreliable).unwrap();
            sleep(Duration::from_millis(100)).await;
            received += host
                .recv()
                .filter(|v| matches!(v, NetworkEvent::Message(_)))
                .count();
            relayed += guest
                .recv()
                .filter(|v| matches!(v, NetworkEvent::Message(_)))
                .count();
            let _ = other.recv().count();
        }
        assert!(relayed > 30 && received > 30);
        assert!(
            generation(&guest, PeerId::HOST).is_some_and(|n| n > 0),
            "Reverse transport ACKs and third-party datagrams hid the silent host"
        );
        until(|| generation(&host, id) == generation(&guest, PeerId::HOST)).await;
        assert_eq!(generation(&other, PeerId::HOST), Some(0));
        assert_eq!(guest.my_id(), Some(id));
        host.send(id, vec![42], Reliability::Reliable).unwrap();
        until(|| {
            guest.recv().any(
                |e| matches!(e,NetworkEvent::Message(m) if m.src==PeerId::HOST && m.data==[42]),
            )
        })
        .await;
    }

    #[tokio::test]
    async fn mixed_direct_format_is_rejected_before_delivery() {
        for modern_host in [true, false] {
            let host = Peer::host(
                "127.0.0.1:0".parse().unwrap(),
                if modern_host { settings() } else { None },
            )
            .unwrap();
            let guest = Peer::connect(
                host.local_addr(),
                if modern_host { None } else { settings() },
            )
            .unwrap();
            until(|| guest.state() == PeerState::Disconnected).await;
            assert_eq!(host.iter_peer_ids().count(), 1);
            assert!(guest.my_id().is_none());
        }
    }

    #[test]
    fn both_ends_check_direction_peer_and_channel() {
        let id = PeerId(3);
        let identity = Identity {
            key: Arc::new(hmac::Key::new(hmac::HMAC_SHA256, &[1; 32])),
            generation: 2,
        };
        let channel = [2; 32];
        let proof = identity.record(CLIENT, id, &channel);
        assert!(identity.check(CLIENT, id, &channel, &proof).is_ok());
        assert!(identity.check(SERVER, id, &channel, &proof).is_err());
        assert!(identity.check(CLIENT, PeerId(8), &channel, &proof).is_err());
        assert!(identity.check(CLIENT, id, &[3; 32], &proof).is_err());
    }
}
