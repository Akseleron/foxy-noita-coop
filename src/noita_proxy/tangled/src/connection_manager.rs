use std::{
    io,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use crate::NetError;
use bitcode::{Decode, Encode};
use crossbeam::{
    atomic::AtomicCell,
    channel::{Receiver, Sender, TrySendError, bounded},
};
use dashmap::DashMap;
use quinn::{
    ClientConfig, ConnectError, Connecting, ConnectionError, Endpoint, Incoming, RecvStream,
    ServerConfig, TransportConfig,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
    rustls::{
        self,
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    },
};
use socket2::{Domain, Socket, Type};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc};
use tracing::{error, warn};

use crate::{
    common::{Destination, NetworkEvent, PeerId, PeerState, Reliability, Settings},
    helpers::SkipServerVerification,
};

#[cfg(any(windows, test))]
mod basic_udp;
mod datagram;
mod message_stream;
mod renewal;

// Do not lengthen the life of a half-admitted replacement or old path.
// A negotiated Direct session needs its original identity to outlive a
// mobile outage. Proof, revocation and FEW5 run checks still apply.
const SESSION_IDLE: Duration = Duration::from_secs(180);
const RECOVERY_IDLE: Duration = Duration::from_secs(15 * 60);
fn idle_timeout(recovery: bool) -> Duration {
    if recovery { RECOVERY_IDLE } else { SESSION_IDLE }
}
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(12);

fn wrap_socket(
    runtime: &dyn quinn::Runtime,
    socket: std::net::UdpSocket,
) -> io::Result<Arc<dyn quinn::AsyncUdpSocket>> {
    #[cfg(windows)]
    let duplicate = socket.try_clone();
    match runtime.wrap_udp_socket(socket) {
        #[cfg(windows)]
        Err(e) if basic_udp::unsupported(&e) => {
            warn!(
                "Optional WinSock UDP features unavailable ({e}). Using one datagram per I/O with Quinn."
            );
            basic_udp::BasicUdp::wrap(duplicate?)
        }
        result => result,
    }
}

#[derive(Debug, Encode, Decode)]
enum InternalMessage {
    Normal(OutboundMessage),
    RemoteConnected(PeerId),
    RemoteDisconnected(PeerId),
    Roster(Vec<PeerId>),
}

enum Update {
    Event(NetworkEvent),
    Replaced(PeerId),
    Roster(Vec<PeerId>),
}

#[derive(Default)]
pub(crate) struct RemotePeer;

#[derive(Debug, Error)]
enum DirectConnectionError {
    #[error("QUIC Connection error: {0}")]
    QUICConnectionError(#[from] ConnectionError),
    #[error("Incompatible direct protocol. All participants must run Foxy EW 5.")]
    IncompatibleVersion,
    #[error("Initial exchange failed")]
    InitialExchangeFailed,
    #[error("Message read failed")]
    MessageIoFailed,
    #[error("Failed to decode message")]
    DecodeError,
}

// On the client, only the server can relay other peers or announce membership.
// On the server, bind the claimed sender to the actual accepted stream.
fn allowed_source(server: bool, remote: PeerId, msg: &InternalMessage) -> bool {
    if server {
        remote != PeerId::HOST && matches!(msg, InternalMessage::Normal(m) if m.src == remote)
    } else {
        remote == PeerId::HOST
    }
}

const WRITER_DATA: usize = 32;
const WRITER_MEMBERSHIP: usize = 256;
const INBOX: usize = 256;
const MAX_CONNECTIONS: usize = 250;

// Reserve most slots only for small membership announcements. Bulk payloads are
// admitted in two phases so a rejected broadcast never reaches half the peers.
type WriteItem = (InternalMessage, Option<OwnedSemaphorePermit>);
type Slot = (mpsc::OwnedPermit<WriteItem>, OwnedSemaphorePermit);

#[derive(Clone)]
struct Writer {
    tx: mpsc::Sender<WriteItem>,
    data: Arc<Semaphore>,
}

impl Writer {
    fn new() -> (Self, mpsc::Receiver<WriteItem>) {
        let (tx, rx) = mpsc::channel(WRITER_DATA + WRITER_MEMBERSHIP);
        (
            Self {
                tx,
                data: Arc::new(Semaphore::new(WRITER_DATA)),
            },
            rx,
        )
    }

    fn reserve(self) -> Result<Slot, NetError> {
        let permit = self
            .data
            .try_acquire_owned()
            .map_err(|_| NetError::Dropped)?;
        let slot = self.tx.try_reserve_owned().map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => NetError::Dropped,
            mpsc::error::TrySendError::Closed(_) => NetError::Disconnected,
        })?;
        Ok((slot, permit))
    }

    async fn relay(self, value: OutboundMessage) {
        if let Ok(permit) = self.data.acquire_owned().await {
            // A closed channel means this destination is already leaving.
            let _ = self
                .tx
                .send((InternalMessage::Normal(value), Some(permit)))
                .await;
        }
    }

    async fn membership(self, event: InternalMessage) {
        let _ = self.tx.send((event, None)).await;
    }
}

struct DirectPeer {
    connection: quinn::Connection,
    writer: Writer,
    identity: Option<renewal::Identity>,
    retired: tokio::sync::watch::Sender<Option<usize>>,
    seat: Option<OwnedSemaphorePermit>,
    revoked: bool,
}

impl DirectPeer {
    async fn write(
        stream: &mut message_stream::SendMessageStream<InternalMessage>,
        mut queue: mpsc::Receiver<WriteItem>,
    ) {
        while let Some((message, _permit)) = queue.recv().await {
            if let Err(e) = stream.send(&message).await {
                warn!("QUIC writer stopped: {e}");
                break;
            }
        }
    }

    // Only this source is backpressured by a slow relay destination. There
    // are no map guards across awaits, nor a lobby-wide async stream writer.
    async fn read(
        shared: Arc<Shared>,
        stream: &mut message_stream::RecvMessageStream<InternalMessage>,
        remote: PeerId,
        path: usize,
    ) {
        let server = shared.host_addr.is_none();
        while let Ok(msg) = stream.recv().await {
            if !shared
                .direct_peers
                .get(&remote)
                .is_some_and(|p| !p.revoked && p.connection.stable_id() == path)
            {
                break;
            }
            if !allowed_source(server, remote, &msg) {
                warn!("Invalid source on connection {remote}");
                break;
            }
            let event = match msg {
                InternalMessage::RemoteConnected(peer) => NetworkEvent::PeerConnected(peer),
                InternalMessage::RemoteDisconnected(peer) => NetworkEvent::PeerDisconnected(peer),
                InternalMessage::Roster(peers) => {
                    if !shared.recovery
                        || peers.len() > MAX_CONNECTIONS + 1
                        || !peers.contains(&PeerId::HOST)
                        || !shared.my_id.load().is_some_and(|me| peers.contains(&me))
                    {
                        break;
                    }
                    if shared.events.send(Update::Roster(peers)).await.is_err() {
                        break;
                    }
                    continue;
                }
                InternalMessage::Normal(message) => {
                    if message.data.len() > shared.limit - 64 {
                        break;
                    }
                    if server {
                        match message.dst {
                            Destination::One(id) if id != PeerId::HOST => {
                                if id != remote
                                    && let Some(writer) = shared.writer(id)
                                {
                                    writer.relay(message).await;
                                }
                                continue;
                            }
                            Destination::Broadcast => {
                                for writer in shared.others(remote) {
                                    writer.relay(message.clone()).await;
                                }
                            }
                            _ => {}
                        }
                    } else if !message.dst.is_broadcast()
                        && message.dst.to_one() != shared.my_id.load()
                    {
                        continue;
                    }
                    shared.note_host_record(message.src);
                    NetworkEvent::Message(crate::Message {
                        src: message.src,
                        data: message.data,
                    })
                }
            };
            if shared.events.send(Update::Event(event)).await.is_err() {
                break;
            }
        }
    }

    async fn attach(
        shared: Arc<Shared>,
        connection: quinn::Connection,
        remote: PeerId,
        send: quinn::SendStream,
        recv: RecvStream,
        assigned: Option<PeerId>,
        identity: Option<renewal::Identity>,
    ) -> Result<(), DirectConnectionError> {
        use dashmap::mapref::entry::Entry;
        let err = || DirectConnectionError::InitialExchangeFailed;
        // The guest must not evict a usable incumbent on the strength
        // of a provisional approval. A framed record (normally the roster)
        // is possible only after the server's own compare-and-swap.
        let replacing = identity.as_ref().is_some_and(|v| v.generation > 0);
        let mut inbound = message_stream::RecvMessageStream::new(recv, shared.limit);
        if replacing && assigned.is_some() {
            tokio::time::timeout(SESSION_IDLE, inbound.prepare())
                .await
                .map_err(|_| err())??;
        }
        let (writer, queue) = Writer::new();
        let event = shared.events.reserve().await.map_err(|_| err())?;
        let (retired, mut retire) = tokio::sync::watch::channel(None);
        let mut peer = Self {
            connection: connection.clone(),
            writer,
            identity,
            retired,
            seat: None,
            revoked: false,
        };
        // One atomic check and swap. A kick, a newer contender or the old
        // reader closing first all invalidate a pending path replacement.
        match shared.direct_peers.entry(remote) {
            Entry::Vacant(slot) if !replacing => {
                if assigned.is_none() {
                    peer.seat = Some(
                        shared
                            .seats
                            .clone()
                            .try_acquire_owned()
                            .map_err(|_| err())?,
                    );
                }
                slot.insert(peer);
            }
            Entry::Occupied(mut slot) if replacing => {
                let current = slot.get_mut();
                let prior = current.identity.as_ref().ok_or_else(err)?;
                if current.revoked
                    || current.connection.close_reason().is_some()
                    || !peer
                        .identity
                        .as_ref()
                        .is_some_and(|new| new.supersedes(prior))
                {
                    return Err(err());
                }
                peer.seat = current.seat.take();
                let old = slot.insert(peer);
                old.retired.send_replace(Some(connection.stable_id()));
            }
            _ => return Err(err()),
        }
        if let Some(id) = assigned {
            shared.my_id.store(Some(id));
            shared.peer_state.store(PeerState::Connected);
        }
        event.send(if replacing {
            Update::Replaced(remote)
        } else {
            Update::Event(NetworkEvent::PeerConnected(remote))
        });
        tokio::spawn(async move {
            let path = connection.stable_id();
            // The supervisor owns BOTH stream halves. Dropping SendStream
            // sends FIN and dropping RecvStream may send STOP_SENDING,
            // even if Connection itself stays alive. Retire the I/O loops
            // and their queues immediately, keeping the handles independent.
            let mut outbound = message_stream::SendMessageStream::new(send);
            tokio::select! {
                _ = retire.changed() => {}
                _ = datagram::receive(shared.clone(),connection.clone(),remote), if shared.recovery => {}
                _ = connection.closed() => {}
                _ = Self::read(shared.clone(), &mut inbound, remote, path) => {}
                _ = Self::write(&mut outbound, queue) => {}
            }
            if shared
                .direct_peers
                .remove_if(&remote, |_, p| p.connection.stable_id() == path)
                .is_some()
            {
                connection.close(0u32.into(), b"peer I/O stopped");
                let _ = shared
                    .events
                    .send(Update::Event(NetworkEvent::PeerDisconnected(remote)))
                    .await;
            } else if shared.host_addr.is_none() && shared.keep_alive.load(Ordering::Acquire) {
                // A proof can be on the wire when the link goes dark. On
                // the server, keep both old stream handles until the guest
                // switches and closes its end, the replacement itself goes
                // away, or the established session expires. Never chain old
                // paths across multiple replacements or keep their queues.
                let successor = *retire.borrow();
                let next = shared.direct_peers.get(&remote).and_then(|current| {
                    (Some(current.connection.stable_id()) == successor)
                        .then(|| current.retired.subscribe())
                });
                drop(shared);
                if let Some(mut next) = next {
                    tokio::select! {
                        _ = connection.closed() => {}
                        _ = next.changed() => {}
                        _ = tokio::time::sleep(SESSION_IDLE) => {}
                    }
                }
                connection.close(0u32.into(), b"path retired");
            } else {
                // The guest switched after receiving proof from the host.
                connection.close(0u32.into(), b"path retired");
            }
        });
        Ok(())
    }

    async fn accept(
        shared: Arc<Shared>,
        incoming: Incoming,
        reserved: Option<PeerId>,
    ) -> Result<(), DirectConnectionError> {
        let connection = incoming.await?;
        let Some(id) = reserved else {
            return renewal::accept(shared, connection).await;
        };
        let mut sender = connection.open_uni().await?;
        sender
            .write_u16(id.0)
            .await
            .map_err(|_| DirectConnectionError::InitialExchangeFailed)?;
        drop(sender);
        let (send, recv) = connection.open_bi().await?;
        Self::attach(shared, connection, id, send, recv, None, None).await
    }

    async fn connect(
        shared: Arc<Shared>,
        connecting: Connecting,
    ) -> Result<(), DirectConnectionError> {
        let connection = connecting.await?;
        if shared.recovery {
            return renewal::connect(shared, connection, None).await;
        }
        let mut receiver = connection.accept_uni().await?;
        let id = receiver
            .read_u16()
            .await
            .map_err(|_| DirectConnectionError::InitialExchangeFailed)?;
        if id == 0 {
            return Err(DirectConnectionError::InitialExchangeFailed);
        }
        let (send, recv) = connection.accept_bi().await?;
        Self::attach(
            shared,
            connection,
            PeerId::HOST,
            send,
            recv,
            Some(PeerId(id)),
            None,
        )
        .await
    }
}
#[derive(Debug, Encode, Decode, Clone)]
pub(crate) struct OutboundMessage {
    pub src: PeerId,
    pub dst: Destination,
    pub reliability: Reliability,
    pub data: Vec<u8>,
}

pub(crate) type Channel<T> = (Sender<T>, Receiver<T>);

#[derive(Debug, Error)]
pub enum TangledInitError {
    #[error("Could not create endpoint.\nReason: {0}")]
    CouldNotCreateEndpoint(io::Error),
    #[error("Could not connect to host.\nReason: {0}")]
    CouldNotConnectToHost(ConnectError),
    #[error("Async runtime not found")]
    NoRuntimeFound,
}

/// Only API handles own a lease. Background tasks may hold Shared without
/// extending the lifetime of the endpoint after the last Peer is dropped.
pub(crate) struct Lease {
    shared: Arc<Shared>,
    endpoint: Endpoint,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.shared.keep_alive.store(false, Ordering::Release);
        self.endpoint.close(0u32.into(), b"last handle dropped");
        self.shared.stop.notify_one();
        self.shared.room.notify_one();
    }
}

pub(crate) struct Shared {
    pub inbound_channel: Channel<NetworkEvent>,
    pub room: Notify,
    pub peer_state: AtomicCell<PeerState>,
    pub remote_peers: DashMap<PeerId, RemotePeer>,
    pub my_id: AtomicCell<Option<PeerId>>,
    pub local_addr: SocketAddr,
    host_addr: Option<SocketAddr>,
    limit: usize,
    keep_alive: AtomicBool,
    host_records: AtomicU32,
    room_size: AtomicU32,
    stop: Notify,
    direct_peers: DashMap<PeerId, DirectPeer>,
    recovery: bool,
    seats: Arc<Semaphore>,
    next_id: AtomicU32,
    events: mpsc::Sender<Update>,
}

impl Shared {
    // Recovery is opt-in. The application sends a heartbeat every second
    // even if the game is paused. Only an actual host message on either
    // application channel can prove inbound reachability for that session.
    fn note_host_record(&self, source: PeerId) {
        if self.recovery && self.host_addr.is_some() && source == PeerId::HOST {
            self.host_records.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn allocate_id(&self) -> Result<PeerId, DirectConnectionError> {
        self.next_id
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n <= u16::MAX as u32).then_some(n + 1)
            })
            .map(|n| PeerId(n as u16))
            .map_err(|_| DirectConnectionError::InitialExchangeFailed)
    }

    fn current_identity(&self, id: PeerId) -> Option<renewal::Identity> {
        let peer = self.direct_peers.get(&id)?;
        if peer.revoked || peer.connection.close_reason().is_some() {
            return None;
        }
        peer.identity.clone()
    }

    pub(crate) fn direct_path(&self, id: PeerId) -> Option<crate::DirectPath> {
        let connection = {
            let peer = self.direct_peers.try_get(&id).try_unwrap()?;
            if peer.revoked {
                return None;
            }
            peer.connection.clone()
        };
        let stats = connection.stats();
        Some(crate::DirectPath {
            rtt: stats.path.rtt,
            window_bytes: stats.path.cwnd,
            lost_packets: stats.path.lost_packets,
            sent_packets: stats.path.sent_packets,
            sent_bytes: stats.udp_tx.bytes,
            received_bytes: stats.udp_rx.bytes,
            sent_datagrams: stats.frame_tx.datagram,
            received_datagrams: stats.frame_rx.datagram,
            datagram_space: connection.datagram_send_buffer_space(),
            counters: crate::DirectCounters {
                udp: stats.udp_tx.datagrams,
                acks: stats.frame_tx.acks,
                streams: stats.frame_tx.stream,
                pings: stats.frame_tx.ping,
                frequency: stats.frame_tx.ack_frequency,
                lost_bytes: stats.path.lost_bytes,
                congestion: stats.path.congestion_events,
            },
        })
    }

    fn writer(&self, id: PeerId) -> Option<Writer> {
        self.direct_peers
            .get(&id)
            .filter(|p| !p.revoked)
            .map(|p| p.writer.clone())
    }

    fn others(&self, exclude: PeerId) -> Vec<Writer> {
        self.direct_peers
            .iter()
            .filter(|p| *p.key() != exclude && !p.revoked)
            .map(|p| p.writer.clone())
            .collect()
    }

    pub(crate) fn disconnect(&self, id: PeerId) {
        if self.host_addr.is_none()
            && id != PeerId::HOST
            && let Some(mut peer) = self.direct_peers.get_mut(&id)
        {
            peer.revoked = true;
            peer.connection.close(2u32.into(), b"removed by host");
        }
    }

    pub(crate) fn try_send(&self, message: OutboundMessage) -> Result<(), NetError> {
        if message.data.len() > self.limit - 64 {
            return Err(NetError::MessageTooLong);
        }
        if self.peer_state.load() != PeerState::Connected {
            return Err(NetError::Disconnected);
        }
        let target = if self.host_addr.is_some() {
            Some(PeerId::HOST)
        } else {
            message.dst.to_one()
        };
        if let Some(id) = target {
            if let Some(sent) = self.try_datagram(id, &message) {
                return sent;
            }
            let (slot, permit) = self.writer(id).ok_or(NetError::UnknownPeer)?.reserve()?;
            slot.send((InternalMessage::Normal(message), Some(permit)));
        } else {
            let slots = self
                .others(PeerId::HOST)
                .into_iter()
                .map(Writer::reserve)
                .collect::<Result<Vec<_>, _>>()?;
            for (slot, permit) in slots {
                slot.send((InternalMessage::Normal(message.clone()), Some(permit)));
            }
        }
        Ok(())
    }

    async fn publish(&self, mut event: NetworkEvent) {
        if !matches!(event, NetworkEvent::Message(_)) {
            // Only the manager changes membership. Cache the count here
            // instead of locking every map shard on each outgoing input.
            self.room_size
                .store(self.remote_peers.len() as u32, Ordering::Relaxed);
        }
        while self.keep_alive.load(Ordering::Acquire) {
            match self.inbound_channel.0.try_send(event) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => break,
                Err(TrySendError::Full(value)) => {
                    event = value;
                    // One publisher. notify_one stores a permit even if the
                    // consumer makes room just before the await.
                    self.room.notified().await;
                }
            }
        }
    }
}

pub(crate) struct ConnectionManager {
    shared: Arc<Shared>,
    endpoint: Endpoint,
    events: mpsc::Receiver<Update>,
}

impl ConnectionManager {
    pub(crate) fn new(
        host_addr: Option<SocketAddr>,
        settings: Option<Settings>,
        bind_addr: SocketAddr,
    ) -> Result<Self, TangledInitError> {
        let is_server = host_addr.is_none();
        let settings = settings.unwrap_or_default();
        let recovery = settings.session_recovery;
        let socket = Socket::new(Domain::for_address(bind_addr), Type::DGRAM, None)
            .map_err(TangledInitError::CouldNotCreateEndpoint)?;
        if bind_addr.is_ipv6() {
            if let Err(err) = socket.set_only_v6(false) {
                warn!("Dual-stack UDP unavailable: {err}");
            }
        }
        socket
            .bind(&bind_addr.into())
            .map_err(TangledInitError::CouldNotCreateEndpoint)?;
        let runtime = quinn::default_runtime().ok_or(TangledInitError::NoRuntimeFound)?;
        let mut endpoint = Endpoint::new_with_abstract_socket(
            Default::default(),
            is_server.then(|| server_config(recovery)),
            wrap_socket(runtime.as_ref(), socket.into())
                .map_err(TangledInitError::CouldNotCreateEndpoint)?,
            runtime,
        )
        .map_err(TangledInitError::CouldNotCreateEndpoint)?;

        let mut tls = rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(SkipServerVerification::new())
            .with_no_client_auth();
        if recovery {
            tls.alpn_protocols = vec![renewal::ALPN.to_vec()];
        }
        let mut client = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls).unwrap()));
        client.transport_config(transport_config(recovery));
        endpoint.set_default_client_config(client);
        let (events, receiver) = mpsc::channel(INBOX);
        let shared = Arc::new(Shared {
            inbound_channel: bounded(INBOX),
            room: Notify::new(),
            stop: Notify::new(),
            keep_alive: AtomicBool::new(true),
            host_records: AtomicU32::new(0),
            room_size: AtomicU32::new(0),
            host_addr,
            local_addr: endpoint
                .local_addr()
                .map_err(TangledInitError::CouldNotCreateEndpoint)?,
            peer_state: AtomicCell::new(if is_server {
                PeerState::Connected
            } else {
                PeerState::PendingConnection
            }),
            recovery,
            seats: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            next_id: AtomicU32::new(1),
            limit: settings.max_frame_bytes(),
            remote_peers: Default::default(),
            my_id: AtomicCell::new(is_server.then_some(PeerId::HOST)),
            direct_peers: DashMap::default(),
            events,
        });
        Ok(Self {
            shared,
            endpoint,
            events: receiver,
        })
    }

    async fn accept_connections(shared: Arc<Shared>, endpoint: Endpoint) {
        let pending = Arc::new(Semaphore::new(16));
        while let Some(incoming) = endpoint.accept().await {
            if !shared.keep_alive.load(Ordering::Acquire) {
                break;
            }
            let Ok(permit) = pending.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            // A replacement may attach to an existing seat even at capacity.
            // Failed or retried replacement handshakes never consume peer ids.
            let reserved = if shared.recovery {
                None
            } else if let Ok(id) = shared.allocate_id() {
                Some(id)
            } else {
                incoming.refuse();
                continue;
            };
            let shared = shared.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let result = tokio::time::timeout(
                    EXCHANGE_TIMEOUT,
                    DirectPeer::accept(shared, incoming, reserved),
                )
                .await;
                if !matches!(result, Ok(Ok(()))) {
                    warn!("Failed to accept direct peer: {result:?}");
                }
            });
        }
    }

    async fn handle_update(&self, update: Update) -> bool {
        let s = &self.shared;
        match update {
            Update::Event(event) => return self.handle(event).await,
            Update::Replaced(id) => {
                if !s.remote_peers.contains_key(&id) {
                    return true;
                }
                if s.host_addr.is_none()
                    && let Some(writer) = s.writer(id)
                {
                    let peers: Vec<_> = s.remote_peers.iter().map(|p| *p.key()).collect();
                    writer.membership(InternalMessage::Roster(peers)).await;
                }
                // FEW5 connected(id) retains the log and renegotiates ACKs.
                s.publish(NetworkEvent::PeerConnected(id)).await;
            }
            Update::Roster(peers) => {
                // Only received by a guest from its authenticated host. Reconcile
                // announcements that could have gone down the retired stream.
                let known: Vec<_> = s.remote_peers.iter().map(|p| *p.key()).collect();
                for id in known {
                    if !peers.contains(&id) {
                        self.handle(NetworkEvent::PeerDisconnected(id)).await;
                    }
                }
                for id in peers {
                    if id != PeerId::HOST && Some(id) != s.my_id.load() {
                        s.remote_peers.insert(id, RemotePeer);
                        s.publish(NetworkEvent::PeerConnected(id)).await;
                    }
                }
            }
        }
        true
    }

    async fn handle(&self, event: NetworkEvent) -> bool {
        let s = &self.shared;
        let server = s.host_addr.is_none();
        let mut alive = true;
        match &event {
            NetworkEvent::PeerConnected(id) => {
                if s.remote_peers.insert(*id, RemotePeer).is_some() {
                    return true;
                }
                if server {
                    for writer in s.others(*id) {
                        writer
                            .membership(InternalMessage::RemoteConnected(*id))
                            .await;
                    }
                    if let Some(writer) = s.writer(*id) {
                        let peers: Vec<_> = s.remote_peers.iter().map(|p| *p.key()).collect();
                        for peer in peers {
                            writer
                                .clone()
                                .membership(InternalMessage::RemoteConnected(peer))
                                .await;
                        }
                    }
                }
            }
            NetworkEvent::PeerDisconnected(id) => {
                if s.remote_peers.remove(id).is_none() {
                    return true;
                }
                if server {
                    for writer in s.others(*id) {
                        writer
                            .membership(InternalMessage::RemoteDisconnected(*id))
                            .await;
                    }
                } else if *id == PeerId::HOST {
                    s.peer_state.store(PeerState::Disconnected);
                    s.remote_peers.clear();
                    alive = false;
                }
            }
            NetworkEvent::Message(_) => {}
        }
        s.publish(event).await;
        alive
    }

    async fn run(mut self, host_conn: Option<Connecting>) {
        if let Some(host_conn) = host_conn {
            // A long timeout for established connections need not delay
            // reporting failures at the initial CLI/GUI connection screen.
            let result = tokio::time::timeout(
                Duration::from_secs(30),
                DirectPeer::connect(self.shared.clone(), host_conn),
            )
            .await;
            if !matches!(result, Ok(Ok(()))) {
                error!("Could not connect to direct host: {result:?}");
                self.shared.peer_state.store(PeerState::Disconnected);
                self.endpoint
                    .close(1u32.into(), b"initial connection failed");
                return;
            }
            if self.shared.recovery {
                tokio::spawn(renewal::monitor(self.shared.clone(), self.endpoint.clone()));
            }
        } else {
            tokio::spawn(Self::accept_connections(
                self.shared.clone(),
                self.endpoint.clone(),
            ));
        }
        while self.shared.keep_alive.load(Ordering::Acquire) {
            tokio::select! {
                Some(event) = self.events.recv() => {
                    if !self.handle_update(event).await { break; }
                }
                _ = self.shared.stop.notified() => break,
            }
        }
        self.shared.peer_state.store(PeerState::Disconnected);
        self.endpoint
            .close(0u32.into(), b"peer decided to disconnect");
        self.shared.direct_peers.clear();
    }

    pub(crate) fn start(self) -> Result<Lease, TangledInitError> {
        let host_conn = self
            .shared
            .host_addr
            .map(|addr| {
                self.endpoint
                    .connect(addr, "tangled")
                    .map_err(TangledInitError::CouldNotConnectToHost)
            })
            .transpose()?;
        let lease = Lease {
            shared: self.shared.clone(),
            endpoint: self.endpoint.clone(),
        };
        tokio::spawn(self.run(host_conn));
        Ok(lease)
    }

    pub(crate) fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }
}

fn transport_config(recovery: bool) -> Arc<TransportConfig> {
    let mut transport = TransportConfig::default();
    if recovery {
        datagram::configure(&mut transport);
        // A 200 ms jitter range can reorder several independent datagrams
        // before an older stream packet. Ask for less eager gap reporting
        // and tolerate six intervening packets. Keep time-based detection.
        let mut ack = quinn::AckFrequencyConfig::default();
        ack.ack_eliciting_threshold(2u32.into())
            .max_ack_delay(Some(Duration::from_millis(40)))
            .reordering_threshold(6u32.into());
        transport
            .packet_threshold(7)
            .ack_frequency_config(Some(ack));
        // Keep the handshake and initial flight within ten QUIC datagrams.
        let mut controller = quinn::congestion::BbrConfig::default();
        controller.initial_window(12_000);
        transport.congestion_controller_factory(Arc::new(controller));
    }
    transport.keep_alive_interval(Some(Duration::from_secs(if recovery { 2 } else { 10 })));
    transport.max_idle_timeout(Some(idle_timeout(recovery).try_into().expect("valid idle timeout")));
    // A single bidirectional stream carries application frames.
    transport.stream_receive_window((1024 * 1024u32).into());
    transport.receive_window((2 * 1024 * 1024u32).into());
    transport.send_window(1024 * 1024);
    Arc::new(transport)
}
fn server_config(recovery: bool) -> ServerConfig {
    let cert = rcgen::generate_simple_self_signed(vec!["tangled".into()]).unwrap();
    let cert_der = CertificateDer::from(cert.cert);
    let priv_key = PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der());

    let mut tls = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], priv_key.into())
        .unwrap();
    if recovery {
        tls.alpn_protocols = vec![renewal::ALPN.to_vec()];
    }
    let mut config = ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls).unwrap()));
    config.transport_config(transport_config(recovery));
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extended_idle_only_for_recoverable_direct_paths() {
        assert_eq!(idle_timeout(false), Duration::from_secs(180));
        assert_eq!(idle_timeout(true), Duration::from_secs(900));
        assert_eq!(EXCHANGE_TIMEOUT, Duration::from_secs(12));
        let _ = transport_config(true);
        let _ = transport_config(false);
    }

    #[test]
    fn only_host_can_relay_or_announce_membership() {
        let peer = PeerId(9);
        let message = |src| {
            InternalMessage::Normal(OutboundMessage {
                src,
                dst: Destination::Broadcast,
                reliability: crate::Reliability::Reliable,
                data: vec![1],
            })
        };
        assert!(allowed_source(true, peer, &message(peer)));
        assert!(!allowed_source(true, peer, &message(PeerId::HOST)));
        assert!(!allowed_source(true, peer, &message(PeerId(8))));
        assert!(!allowed_source(
            true,
            peer,
            &InternalMessage::RemoteDisconnected(PeerId(8))
        ));
        assert!(!allowed_source(
            true,
            peer,
            &InternalMessage::RemoteConnected(peer)
        ));
        assert!(allowed_source(false, PeerId::HOST, &message(peer)));
    }
}
