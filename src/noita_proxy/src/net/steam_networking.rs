use std::{
    collections::HashMap,
    fmt::Display,
    mem,
    sync::{
        Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use crossbeam::channel;
use dashmap::DashMap;
use fluent_templates::fluent_bundle::FluentValue;
use steamworks::{
    CallbackHandle, ChatMemberStateChange, ClientManager, LobbyId, LobbyType, SteamError, SteamId,
    networking_sockets::{ListenSocket, NetPollGroup},
    networking_types::{
        ListenSocketEvent, NetConnectionRealTimeInfo, NetworkingConfigEntry, NetworkingConfigValue, NetworkingConnectionState,
        NetworkingIdentity, SendFlags,
    },
};
use tangled::{PeerState, Reliability};
use tracing::{info, warn};

use crate::{
    lang::{tr, tr_a},
    releases::Version,
    steam_helper::LobbyExtraData,
};

use super::omni::{OmniNetworkEvent, OmniPeerId};
#[cfg(test)]
use super::messages::NetMsg;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectError {
    VersionMismatch { remote_version: Version },
    VersionMissing,
    LobbyDoesNotExist,
}

impl Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::VersionMismatch { remote_version } => {
                let translated = tr_a(
                    "error_version_mismatch",
                    &[
                        (
                            "remote_version".to_string(),
                            FluentValue::from(remote_version.to_string()),
                        ),
                        (
                            "current_version".to_string(),
                            FluentValue::from(Version::network().to_string()),
                        ),
                    ],
                );
                write!(f, "{translated}")
            }
            ConnectError::VersionMissing => write!(f, "{}", tr("error_missing_version_field")),
            ConnectError::LobbyDoesNotExist => write!(f, "{}", tr("error_lobby_does_not_exist")),
        }
    }
}

mod callback;
mod lobby;
mod membership;
mod recovery;
use recovery::{PathWatch, MEMBER_GRACE};
use callback::{LobbyKicked, MemberUpdate};
use membership::{Action, Members};

enum SteamEvent {
    LobbyCreatedOrJoined(LobbyId),
    LobbyError(SteamError),
    LobbyJoinError(ConnectError),
    PeerStateChanged(MemberUpdate),
    LobbyRejoined { attempt: u64, result: Result<LobbyId, ()> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtraPeerState {
    Tangled(PeerState),
    CreatingMesh,
    CouldNotConnect(ConnectError),
}

// A confirmed involuntary loss can preserve the FEW5 transcript. All other
// departures, especially a ban or kick, terminate the stream immediately.
#[derive(Default)]
struct MembershipGrace(HashMap<SteamId, Instant>);

impl MembershipGrace {
    fn change(&mut self, peer: SteamId, change: ChatMemberStateChange, now: Instant) -> bool {
        match change {
            ChatMemberStateChange::Disconnected => {
                self.0.entry(peer).or_insert(now);
                false
            }
            ChatMemberStateChange::Entered => { self.0.remove(&peer); false }
            _ => self.0.remove(&peer).is_some(),
        }
    }

    fn expire(&mut self, now: Instant) -> Vec<SteamId> {
        let mut expired = Vec::new();
        self.0.retain(|id, since| {
            if now.saturating_duration_since(*since) < MEMBER_GRACE { return true; }
            expired.push(*id);
            false
        });
        expired
    }
}

struct LobbyReconnect {
    since: Instant,
    next_attempt: Instant,
    attempts: u16,
    in_flight: Option<(u64, Instant)>,
}

impl LobbyReconnect {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            next_attempt: now,
            attempts: 0,
            in_flight: None,
        }
    }
    fn next(&mut self, now: Instant, online: bool, serial: &mut u64) -> Option<u64> {
        if !online || now < self.next_attempt || self.expired(now) {
            return None;
        }
        if self.in_flight.is_some_and(|(_, at)| now.duration_since(at) < Duration::from_secs(5)) {
            return None;
        }
        *serial = serial.checked_add(1)?;
        self.in_flight = Some((*serial, now));
        // Do not hammer the lobby API after a sustained outage.
        self.next_attempt = now + Duration::from_secs(1 << self.attempts.min(4));
        self.attempts = self.attempts.saturating_add(1);
        Some(*serial)
    }
    fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.since) >= MEMBER_GRACE
    }
    fn finish(&mut self, attempt: u64) -> bool {
        if self.in_flight.is_some_and(|(active, _)| active == attempt) {
            self.in_flight = None;
            true
        } else { false }
    }
}

pub struct InnerState {
    lobby_id: Option<LobbyId>,
    host_id: SteamId,
    members: Members,
    reconnect: Option<LobbyReconnect>,
    join_serial: u64,
    paths: PathWatch,
    state: ExtraPeerState,
}

// Local to the SDK connection, not sent to any peer. A SteamId alone
// cannot distinguish a queued packet from an earlier connection.
#[derive(Clone, Copy)]
struct PathToken(i64);

impl PathToken {
    fn allocate(next: &AtomicI64) -> Self {
        Self(next.fetch_add(1, Ordering::Relaxed))
    }
    fn matches(self, received: i64) -> bool {
        self.0 > 0 && self.0 == received
    }
}

enum ConnectionState {
    AwaitingIncoming,
    RetryOutgoing(Instant),
    NetConnectionPending(steamworks::networking_sockets::NetConnection<ClientManager>),
    NetConnection(
        steamworks::networking_sockets::NetConnection<ClientManager>,
        PathToken,
    ),
}
impl ConnectionState {
    fn switch_to_connected(&mut self, token: PathToken) {
        let current = mem::replace(self, ConnectionState::AwaitingIncoming);
        if let ConnectionState::NetConnectionPending(conn) = current {
            *self = ConnectionState::NetConnection(conn, token);
        }
    }
    fn connection(&self) -> Option<&steamworks::networking_sockets::NetConnection<ClientManager>> {
        if let ConnectionState::NetConnection(conn, _) = self {
            Some(conn)
        } else {
            None
        }
    }
}

pub enum PerPeerStatus {
    Connected {
        realtimeinfo: NetConnectionRealTimeInfo,
    },
    AwaitingIncoming,
    ConnectionPending,
    NoFurtherInfo,
}

pub struct PerPeerStatusEntry {
    pub peer: OmniPeerId,
    pub status: PerPeerStatus,
}

pub struct ConnectionStatusReport {
    pub per_peer_statuses: Vec<PerPeerStatusEntry>,
}

#[test]
fn sampled_steam_sockets_are_sorted_and_non_connected_paths_are_unknown() {
    let report = ConnectionStatusReport::from_entries(vec![
        PerPeerStatusEntry { peer: OmniPeerId(11), status: PerPeerStatus::ConnectionPending },
        PerPeerStatusEntry { peer: OmniPeerId(5), status: PerPeerStatus::AwaitingIncoming },
        PerPeerStatusEntry { peer: OmniPeerId(8), status: PerPeerStatus::NoFurtherInfo },
    ]);
    assert_eq!(
        report.per_peer_statuses.iter().map(|row| row.peer.0).collect::<Vec<_>>(),
        [5, 8, 11],
    );
    for raw in [5, 7, 8, 11] {
        assert!(report.path(OmniPeerId(raw)).is_none());
    }
}

impl ConnectionStatusReport {
    fn from_entries(mut per_peer_statuses: Vec<PerPeerStatusEntry>) -> Self {
        per_peer_statuses.sort_unstable_by_key(|row| row.peer.0);
        Self { per_peer_statuses }
    }

    pub(super) fn connected(&self, id: OmniPeerId) -> Option<&NetConnectionRealTimeInfo> {
        let index = self.per_peer_statuses
            .binary_search_by_key(&id.0, |row| row.peer.0).ok()?;
        match &self.per_peer_statuses[index].status {
            PerPeerStatus::Connected { realtimeinfo } => Some(realtimeinfo),
            _ => None,
        }
    }

    pub(super) fn path(&self, id: OmniPeerId) -> Option<super::session::SteamPath> {
        Self::measured_path(self.connected(id)?)
    }

    fn measured_path(info: &NetConnectionRealTimeInfo) -> Option<super::session::SteamPath> {
        let reliable = info.pending_reliable();
        let best_effort = info.pending_unreliable();
        if reliable < 0 || best_effort < 0 {
            return None;
        }
        Some(super::session::SteamPath {
            rate: info.send_rate_bytes_per_sec(),
            pending: reliable.saturating_add(best_effort),
            ping: info.ping(),
        })
    }
}

use super::flow::{Admission, SendBudget, SEND_BACKLOG_TIMEOUT};
#[cfg(test)]
use super::flow::{BacklogState, SendBacklog, SEND_BACKLOG_MAX_BYTES};

fn resilient_connection_options() -> [NetworkingConfigEntry; 3] {
    [
        NetworkingConfigEntry::new_int32(NetworkingConfigValue::TimeoutInitial, 15_000),
        NetworkingConfigEntry::new_int32(NetworkingConfigValue::TimeoutConnected, 180_000),
        NetworkingConfigEntry::new_int32(NetworkingConfigValue::SendBufferSize, 512 * 1024),
    ]
}
struct Connections {
    client: steamworks::Client,

    my_id: SteamId,
    listen_socket: ListenSocket<ClientManager>,
    poll_group: Mutex<NetPollGroup<ClientManager>>,

    peers: DashMap<SteamId, ConnectionState>,
    next_token: AtomicI64,
}

impl Connections {
    fn new(client: &steamworks::Client) -> Self {
        let my_id = client.user().steam_id();
        let networking_sockets = client.networking_sockets();
        let listen_socket = networking_sockets
            .create_listen_socket_p2p(0, resilient_connection_options())
            .or_else(|err| {
                warn!("Steam rejected connection tuning: {:?}; using built-in defaults", err);
                networking_sockets.create_listen_socket_p2p(0, None)
            })
            .expect("handle to be valid"); // Unclear in what cases this can fail.
        let poll_group = networking_sockets.create_poll_group().into();
        Connections {
            client: client.clone(),

            my_id,
            listen_socket,
            poll_group,

            peers: Default::default(),
            next_token: AtomicI64::new(1),
        }
    }
    fn flush(&self) {
        for i in &self.peers {
            if let Some(c) = i.connection()
                && let Err(err) = c.flush_messages()
            {
                warn!("Error while flushing a message: {err:?}")
            }
        }
    }

    fn poll_listener(&self) {
        while let Some(event) = self.listen_socket.try_receive_event() {
            match event {
                ListenSocketEvent::Connecting(event) => {
                    // The connection request may race the lobby callback. The
                    // designated initiator retries after discovery in that case.
                    if !event.remote().steam_id().is_some_and(|id| {
                        id > self.my_id && self.peers.contains_key(&id)
                    }) {
                        event.reject(
                            steamworks::networking_types::NetConnectionEnd::AppGeneric,
                            Some("Awaiting lobby membership"),
                        );
                        continue;
                    }
                    info!("Peer {:?} connecting", event.remote());
                    event
                        .accept()
                        .inspect_err(|e| warn!("Error when accepting connection: {}", e))
                        .ok();
                }
                ListenSocketEvent::Connected(event) => {
                    if let Some(mut connection) = event
                        .remote()
                        .steam_id()
                        .filter(|&x| x > self.my_id)
                        .and_then(|x| self.peers.get_mut(&x))
                    {
                        info!("Peer {:?} got connected event", event.remote());
                        let taken_connection = event.take_connection();
                        *connection = ConnectionState::NetConnectionPending(taken_connection);
                    }
                }
                ListenSocketEvent::Disconnected(event) => {
                    info!(
                        "Peer {:?} disconnected, reason: {:?}",
                        event.remote(),
                        event.end_reason(),
                    )
                }
            }
        }
    }
    fn poll_status(&self, out: &mut Vec<OmniNetworkEvent>) -> bool {
        let networking_sockets = self.client.networking_sockets();
        let mut all_connected = true;
        // Postpone reconnect so we don't get deadlocked.
        let mut pending_reconnect = Vec::new();
        let mut retry_later = Vec::new();
        for mut state in self.peers.iter_mut() {
            match state.value() {
                ConnectionState::AwaitingIncoming => {
                    all_connected = false;
                }
                ConnectionState::RetryOutgoing(at) => {
                    all_connected = false;
                    if Instant::now() >= *at {
                        pending_reconnect.push(*state.key());
                    }
                }
                ConnectionState::NetConnectionPending(connection) => {
                    let Ok(info) = networking_sockets.get_connection_info(connection) else {
                        all_connected = false;
                        retry_later.push(*state.key());
                        continue;
                    };
                    let Ok(connection_state) = info.state() else {
                        all_connected = false;
                        retry_later.push(*state.key());
                        continue;
                    };
                    match connection_state {
                        // Wait.
                        NetworkingConnectionState::Connecting
                        | NetworkingConnectionState::FindingRoute => {
                            all_connected = false;
                        }
                        // Switch to connected state.
                        NetworkingConnectionState::Connected => {
                            let token = PathToken::allocate(&self.next_token);
                            // The SDK exposes local user data on each received
                            // message. Bind before joining the receive group.
                            if connection.set_connection_user_data(token.0).is_err() {
                                retry_later.push(*state.key());
                                all_connected = false;
                                continue;
                            }
                            connection.set_poll_group(&self.poll_group.lock().unwrap());
                            info!("Connected to peer {:?}", *state.key());
                            state.value_mut().switch_to_connected(token);
                            out.push(OmniNetworkEvent::PeerConnected((*state.key()).into()));
                            all_connected = false;
                        }

                        NetworkingConnectionState::None
                        | NetworkingConnectionState::ClosedByPeer
                        | NetworkingConnectionState::ProblemDetectedLocally => {
                            info!(
                                "Some problem happened for peer {:?} while making connection. Will try to connect again.",
                                *state.key()
                            );
                            retry_later.push(*state.key());
                            all_connected = false;
                        }
                    }
                }
                ConnectionState::NetConnection(connection, _) => {
                    let Ok(info) = networking_sockets.get_connection_info(connection) else {
                        all_connected = false;
                        retry_later.push(*state.key());
                        continue;
                    };
                    let Ok(connection_state) = info.state() else {
                        all_connected = false;
                        retry_later.push(*state.key());
                        continue;
                    };
                    match connection_state {
                        NetworkingConnectionState::Connecting
                        | NetworkingConnectionState::FindingRoute => {
                            // Not supposed to happen, as we're in NetConnectionPending state while connecting.
                            warn!("Not supposed to be in connecting state here.");
                            // Still recreate connection.
                            retry_later.push(*state.key());
                            all_connected = false;
                        }
                        NetworkingConnectionState::Connected => {
                            // All is ok, no need to do anything.
                        }
                        NetworkingConnectionState::None
                        | NetworkingConnectionState::ClosedByPeer
                        | NetworkingConnectionState::ProblemDetectedLocally => {
                            // Something broke, we need to recreate the connection.
                            info!(
                                "Some problem happened for peer {:?} while connection was established. Will try to connect again.",
                                *state.key()
                            );
                            retry_later.push(*state.key());
                            // On reconnect, PeerConnected triggers a session handshake and replay.
                            all_connected = false;
                        }
                    }
                }
            }
        }
        for peer_id in retry_later {
            // Lower layers used to keep FEW5 ready while retrying the SDK socket.
            // Retain the transcript, suspend the failed path just once.
            if self.peers.get(&peer_id).is_some_and(|s| s.connection().is_some()) {
                out.push(OmniNetworkEvent::PeerSuspended(peer_id.into()));
            }
            let state = if peer_id > self.my_id {
                ConnectionState::AwaitingIncoming
            } else {
                ConnectionState::RetryOutgoing(Instant::now() + Duration::from_millis(500))
            };
            self.peers.insert(peer_id, state);
        }
        for peer_id in pending_reconnect {
            self.connect(peer_id);
        }

        all_connected
    }

    /// Returns true if everyone is connected.
    fn poll(&self, out: &mut Vec<OmniNetworkEvent>) -> bool {
        self.poll_listener();
        self.poll_status(out)
    }

    fn connect(&self, peer: SteamId) {
        let networking_sockets = self.client.networking_sockets();
        let peer_identity = NetworkingIdentity::new_steam_id(peer);
        if peer > self.my_id {
            info!("Awaiting incoming connection from {:?}", peer);
            self.peers.insert(peer, ConnectionState::AwaitingIncoming);
        } else {
            info!("Initiating connection to {:?}", peer);
            match networking_sockets
                .connect_p2p(peer_identity.clone(), 0, resilient_connection_options())
                .or_else(|_| networking_sockets.connect_p2p(peer_identity, 0, None))
            {
                Ok(connection) => {
                    self.peers
                        .insert(peer, ConnectionState::NetConnectionPending(connection));
                }
                Err(err) => {
                    warn!("Could not reconnect to {:?}: {:?}; retrying in 2s", peer, err);
                    self.peers.insert(peer, ConnectionState::RetryOutgoing(Instant::now() + Duration::from_secs(2)));
                }
            }
        }
    }
    fn disconnect(&self, id: SteamId) {
        info!("Removing connection to peer {:?}", id);
        self.peers.remove(&id);
    }

    fn recv(&self) -> Vec<steamworks::networking_types::NetworkingMessage<ClientManager>> {
        // Limit the SDK request itself. Truncating a returned batch would
        // discard messages Steam has already accepted as delivered.
        self.poll_group
            .lock()
            .unwrap()
            .receive_messages(super::ingress::TRANSPORT_TURN)
    }

    fn send_budget(
        &self,
        connection: &steamworks::networking_sockets::NetConnection<ClientManager>,
        wait: Admission,
    ) -> Option<SendBudget> {
        let (info, _) = self.client.networking_sockets()
            .get_realtime_connection_status(connection, 0).ok()?;
        Some(SendBudget::sdk(
            info.send_rate_bytes_per_sec(),
            info.pending_reliable(),
            info.pending_unreliable(),
            info.ping(),
            wait,
        ))
    }

    fn send_paced(&self, peer: SteamId, msg: &[u8], wait: Admission) -> Result<(), SteamError> {
        if let Some(entry)=self.peers.get(&peer) {
            if let Some(connection)=entry.value().connection() {
                if self.send_budget(connection, wait).is_some_and(|b| !b.can_send(msg.len())) {
                    return Err(SteamError::LimitExceeded);
                }
                return connection.send_message(msg,SendFlags::RELIABLE).map(|_|());
            }
            return Err(SteamError::NoConnection);
        }
        Err(SteamError::InvalidSteamID)
    }

    fn send_now(&self, peer: SteamId, send_flags: SendFlags, msg: &[u8]) -> Result<(), SteamError> {
        if let Some(peer) = self.peers.get(&peer) {
            if let Some(connection) = peer.value().connection() {
                connection.send_message(msg, send_flags)?;
                Ok(())
            } else {
                // A missing socket cannot prove forward progress, grant
                // admission credit, or clear a pending game ACK.
                Err(SteamError::NoConnection)
            }
        } else {
            Err(SteamError::InvalidSteamID)
        }
    }
}

pub struct SteamPeer {
    client: steamworks::Client,
    events: channel::Receiver<SteamEvent>,
    sender: channel::Sender<SteamEvent>,
    my_id: SteamId,
    is_host: bool,
    inner: Mutex<InnerState>,
    _cbs: Vec<CallbackHandle>,

    connections: Connections,
}

impl SteamPeer {
    pub fn flush(&self) {
        self.connections.flush()
    }
    pub fn new_host(
        lobby_type: LobbyType,
        client: steamworks::Client,
        max_players: u32,
        lobby_data: LobbyExtraData,
    ) -> Self {
        let (sender, events) = channel::unbounded();

        let connections = Connections::new(&client);

        let matchmaking = client.matchmaking();
        {
            let sender = sender.clone();
            matchmaking.create_lobby(lobby_type, max_players, {
                let client = client.clone();
                move |lobby| {
                    let matchmaking = client.matchmaking();
                    let event = match lobby {
                        Ok(id) => {
                            matchmaking.set_lobby_data(
                                id,
                                "ew_version",
                                &Version::network().to_string(),
                            );
                            matchmaking.set_lobby_data(id, "name", &lobby_data.name);
                            if let Some(game_mode) = lobby_data.game_mode {
                                matchmaking.set_lobby_data(id, "game_mode", &game_mode.to_string());
                            }
                            SteamEvent::LobbyCreatedOrJoined(id)
                        }
                        Err(err) => SteamEvent::LobbyError(err),
                    };
                    sender.send(event).ok();
                }
            });
        }

        let my_id = client.user().steam_id();
        let _cbs = make_callbacks(&sender, &client);
        Self {
            my_id,
            client,

            events,
            sender,
            is_host: true,
            inner: Mutex::new(InnerState {
                lobby_id: None,
                host_id: my_id,
                members: Members::default(),
                reconnect: None,
                join_serial: 0,
                paths: PathWatch::default(),
                state: ExtraPeerState::Tangled(PeerState::PendingConnection),
            }),
            _cbs,
            connections,
        }
    }

    pub fn new_connect(lobby: LobbyId, client: steamworks::Client) -> Self {
        let (sender, events) = channel::unbounded();
        let connections = Connections::new(&client);
        let matchmaking = client.matchmaking();
        {
            let sender = sender.clone();

            matchmaking.join_lobby(lobby, {
                let client = client.clone();
                move |lobby| {
                    let matchmaking = client.matchmaking();

                    let event = match lobby {
                        Ok(id) => {
                            match matchmaking
                                .lobby_data(id, "ew_version")
                                .and_then(Version::parse_from_display)
                            {
                                Some(remote_version) => {
                                    if remote_version != Version::network() {
                                        warn!(
                                            "Could not connect: version mismatch, remote: {}, current: {}",
                                            remote_version,
                                            Version::network()
                                        );
                                        matchmaking.leave_lobby(id);
                                        SteamEvent::LobbyJoinError(ConnectError::VersionMismatch { remote_version })
                                    } else {
                                        SteamEvent::LobbyCreatedOrJoined(id)
                                    }
                                }
                                None => {
                                    warn!("Could not connect: version data missing/could not be parsed");
                                    matchmaking.leave_lobby(id);
                                    SteamEvent::LobbyJoinError(ConnectError::VersionMissing)
                                }
                            }
                        }
                        Err(_) => SteamEvent::LobbyJoinError(ConnectError::LobbyDoesNotExist),
                    };

                    sender.send(event).ok();
                }
            });
        }

        let my_id = client.user().steam_id();
        let _cbs = make_callbacks(&sender, &client);
        Self {
            my_id,
            client,

            events,
            sender,
            is_host: false,
            inner: Mutex::new(InnerState {
                lobby_id: None,
                members: Members::default(),
                reconnect: None,
                join_serial: 0,
                paths: PathWatch::default(),
                host_id: my_id,
                state: ExtraPeerState::Tangled(PeerState::PendingConnection),
            }),
            _cbs,
            connections,
        }
    }

    pub(super) fn send_frame(&self, peer: SteamId, frame: &[u8], reliability: Reliability, wait: Admission) -> bool {
        let result = match reliability {
            Reliability::Reliable => self.connections.send_paced(peer, frame, wait),
            Reliability::Unreliable => self.connections.send_now(peer, SendFlags::UNRELIABLE_NO_DELAY, frame),
        };
        result.is_ok()
    }

    pub fn recv(&self) -> Vec<OmniNetworkEvent> {
        let mut returned_events = Vec::new();
        // Apply membership decisions before polling P2P. Do not reconnect a
        // kicked member or emit a ready event for a path retired this turn.
        if !self.poll_membership(&mut returned_events) {
            return returned_events;
        }
        if self.connections.poll(&mut returned_events) {
            let mut inner = self.inner.lock().unwrap();
            if inner.mesh_ready(self.my_id) {
                info!("Switched to connected state");
                inner.state = ExtraPeerState::Tangled(PeerState::Connected);
            }
        }
        // A pending SDK socket can become usable on the very tick a retry
        // is due. Apply membership revocations first, then promote actual
        // connected paths above, and only then consider a lobby rejoin.
        // poll_membership dispatches the join on its next iteration.
        if !self.is_host {
            let pause = {
                let mut inner = self.inner.lock().unwrap();
                inner.paths.note_promotions(&returned_events);
                self.probe_lost_paths(&mut inner, Instant::now())
            };
            if let Some(peers) = pause {
                for id in peers {
                    self.connections.disconnect(id);
                }
                returned_events.push(OmniNetworkEvent::LocalLobbyReconnecting);
                return returned_events;
            }
        }
        // A newly connected path and its handshake always precede data.
        let messages = self.connections.recv();
        for message in messages {
            let Some(steam_id) = message.identity_peer().steam_id() else {
                continue;
            };
            let current=self.connections.peers.get(&steam_id).is_some_and(|s| {
                matches!(s.value(),ConnectionState::NetConnection(_,id) if id.matches(message.connection_user_data()))
            });
            if !current || message.data().len() > super::protocol::MAX_FRAME {
                continue;
            }
            returned_events.push(OmniNetworkEvent::Message {
                src: steam_id.into(),
                data: message.data().to_vec(),
            })
        }

        returned_events
    }

    pub fn get_peer_ids(&self) -> Vec<SteamId> {
        let inner = self.inner.lock().unwrap();
        let mut peers = Vec::new();
        if inner.members.ready() {
            peers.extend(inner.members.active());
        }
        peers.push(self.my_id);
        peers
    }

    pub fn my_id(&self) -> SteamId {
        self.my_id
    }

    pub fn host_id(&self) -> SteamId {
        if self.is_host {
            self.my_id
        } else {
            self.inner.lock().unwrap().host_id
        }
    }

    pub fn lobby_id(&self) -> Option<LobbyId> {
        self.inner.lock().unwrap().lobby_id
    }

    pub fn state(&self) -> ExtraPeerState {
        self.inner.lock().unwrap().state
    }

    pub fn is_host(&self) -> bool {
        self.is_host
    }

    pub(super) fn initial_path(&self, id: OmniPeerId) -> Option<super::session::SteamPath> {
        let entry = self.connections.peers.get(&SteamId::from(id))?;
        let connection = entry.value().connection()?;
        let (info, _) = self.client.networking_sockets()
            .get_realtime_connection_status(connection, 0).ok()?;
        ConnectionStatusReport::measured_path(&info)
    }

    pub fn generate_report(&self) -> ConnectionStatusReport {
        let sockets = self.client.networking_sockets();
        let per_peer_statuses = self
            .connections
            .peers
            .iter()
            .map(|item| {
                let peer = (*item.key()).into();
                let status = match item.value() {
                    ConnectionState::AwaitingIncoming => PerPeerStatus::AwaitingIncoming,
                    ConnectionState::NetConnectionPending(_)
                    | ConnectionState::RetryOutgoing(_) => PerPeerStatus::ConnectionPending,
                    ConnectionState::NetConnection(connection, _) => {
                        match sockets.get_realtime_connection_status(connection, 0) {
                            Ok((realtimeinfo, _laneinfo)) => {
                                PerPeerStatus::Connected { realtimeinfo }
                            }
                            Err(_) => PerPeerStatus::NoFurtherInfo,
                        }
                    }
                };

                PerPeerStatusEntry { peer, status }
            })
            .collect();

        ConnectionStatusReport::from_entries(per_peer_statuses)
    }

    pub(crate) fn update_lobby_data(&self, data: LobbyExtraData) {
        let matchmaking = self.client.matchmaking();
        if let Some(id) = self.lobby_id() {
            matchmaking.set_lobby_data(id, "name", &data.name);
            if let Some(game_mode) = data.game_mode {
                matchmaking.set_lobby_data(id, "game_mode", &game_mode.to_string());
            }
        }
    }
}

fn make_callbacks(
    sender: &channel::Sender<SteamEvent>,
    client: &steamworks::Client,
) -> Vec<CallbackHandle> {
    // P2P uses NetworkingSockets and the membership-gated listen socket.
    // There is no NetworkingMessages consumer or reason to accept its sessions.
    let cb_ch = {
        let sender = sender.clone();
        client.register_callback(move |update: MemberUpdate| {
            info!("User state changed {:?}", update);
            sender.send(SteamEvent::PeerStateChanged(update)).ok();
        })
    };
    let cb_kick = {
        let me = client.user().steam_id();
        let sender = sender.clone();
        client.register_callback(move |event: LobbyKicked| {
            sender.send(SteamEvent::PeerStateChanged(event.update(me))).ok();
        })
    };
    vec![cb_ch, cb_kick]
}

impl Drop for SteamPeer {
    fn drop(&mut self) {
        if let Some(lobby) = self.lobby_id() {
            self.client.matchmaking().leave_lobby(lobby);
        }
    }
}

#[cfg(test)]
mod reconnect_backlog_tests {
    use super::*;
    #[test]
    fn delayed_receive_must_match_the_active_socket_not_only_the_player() {
        let next = AtomicI64::new(1);
        let old = PathToken::allocate(&next);
        assert!(old.matches(1));
        for _ in 0..2048 {
            let current = PathToken::allocate(&next);
            assert!(!current.matches(old.0));
            assert!(!current.matches(-1));
            assert!(!current.matches(0));
            assert!(current.matches(current.0));
        }
    }

    #[test]
    fn short_outage_keeps_order() {
        let start = Instant::now();
        let mut b = SendBacklog::new(vec![1], start);
        b.push(vec![2]);
        assert!(matches!(b.drain(start + Duration::from_secs(45), |_| Err(SteamError::LimitExceeded)), BacklogState::Waiting));
        let mut received = Vec::new();
        assert!(matches!(b.drain(start + Duration::from_secs(65), |m| {received.extend_from_slice(m); Ok(())}), BacklogState::Drained));
        assert_eq!(received, vec![1, 2]);
        assert_eq!(b.bytes, 0);
    }
    #[test]
    fn slow_progress_extends_grace() {
        let start = Instant::now();
        let mut b = SendBacklog::new(vec![1], start);
        b.push(vec![2]);
        let mut accepted = false;
        assert!(matches!(b.drain(start + Duration::from_secs(170), |_| {
            if !accepted { accepted = true; Ok(()) } else { Err(SteamError::LimitExceeded) }
        }), BacklogState::Waiting));
        assert!(matches!(b.drain(start + Duration::from_secs(300), |_| Err(SteamError::LimitExceeded)), BacklogState::Waiting));
        assert!(matches!(b.drain(start + Duration::from_secs(351), |_| Err(SteamError::LimitExceeded)), BacklogState::Stuck));
    }
    #[test]
    fn run_boundary_keeps_control_but_removes_old_game_data() {
        let start = Instant::now();
        let encode = |m: NetMsg| lz4_flex::compress_prepend_size(&bitcode::encode(&m));
        let welcome = encode(NetMsg::Welcome);
        let end = encode(NetMsg::EndRun);
        let mut b = SendBacklog::new(welcome.clone(), start);
        b.push(encode(NetMsg::PlayerPosition(1, 2, false, true)));
        b.push(encode(NetMsg::ModRaw { data: vec![1, 2, 3] }));
        b.push(end.clone());
        assert_eq!(b.discard_ended_run(start + Duration::from_secs(60)), 2);
        assert_eq!(b.items.iter().map(|m| m.data.clone()).collect::<Vec<_>>(), vec![welcome.clone(), end.clone()]);
        assert_eq!(b.bytes, welcome.len() + end.len());
        assert!(matches!(b.drain(start + Duration::from_secs(61), |_| Ok(())), BacklogState::Drained));
    }
    #[test]
    fn temporary_loss_is_distinct_from_leave_kick_and_ban() {
        use ChatMemberStateChange::*;
        let id = SteamId::from_raw(42);
        let mut grace = MembershipGrace::default();
        let now = Instant::now();
        for change in [Left, Kicked, Banned] {
            assert!(!grace.change(id, Disconnected, now));
            assert!(grace.change(id, change, now));
            assert!(grace.0.is_empty());
        }
        assert!(!grace.change(id, Disconnected, now));
        assert!(grace.expire(now + Duration::from_secs(120)).is_empty());
        assert!(!grace.change(id, Entered, now + Duration::from_secs(121)));
        assert!(grace.expire(now + Duration::from_secs(181)).is_empty());
        grace.change(id, Disconnected, now);
        grace.change(id, Disconnected, now + Duration::from_secs(80));
        assert_eq!(grace.expire(now + MEMBER_GRACE), [id]);
    }

    #[test]
    fn membership_rejoin_is_fast_but_bounded() {
        let start = Instant::now();
        let mut serial = 0;
        let mut r = LobbyReconnect::new(start);
        assert_eq!(r.next(start, false, &mut serial), None);
        assert_eq!(r.next(start, true, &mut serial), Some(1));
        assert_eq!(
            r.next(start + Duration::from_secs(1), true, &mut serial),
            None
        );
        assert!(r.finish(1));
        assert_eq!(
            r.next(start + Duration::from_secs(1), true, &mut serial),
            Some(2)
        );
        assert!(!r.finish(1));
        assert_eq!(
            r.next(start + Duration::from_secs(6), true, &mut serial),
            Some(3)
        );
        assert_eq!(
            r.next(start + MEMBER_GRACE, true, &mut serial),
            None
        );
        assert!(r.expired(start + MEMBER_GRACE));
    }
    #[test]
    fn paced_sdk_queue_leaves_room_and_large_message_can_progress() {
        let mut b=SendBudget::new(10_000,0);
        assert!(b.can_send(10_000)); // single oversize packet never starves
        b.consume(10_000);
        assert!(!b.can_send(1));
        let mut b=SendBudget::new(100_000,10_000);
        assert!(b.can_send(10_000));b.consume(10_000);
        assert!(!b.can_send(1));
        assert!(SendBudget::new(1_000_000, 47_000).can_send(1000));
    }
    #[test]
    fn compact_backlog_preserves_events_and_reduces_state_bytes() {
        use super::super::world::{WorldNetMessage,world_model::{ChunkCoord,ChunkDelta}};
        use shared::{RemoteMessage,des::{EntityUpdate as U,RemoteDes,Lid}};
        let now=Instant::now();
        let encode=|m:NetMsg| lz4_flex::compress_prepend_size(&bitcode::encode(&m));
        let terrain=|i| NetMsg::WorldMessage(WorldNetMessage::ChunkPacket { chunkpacket:vec![(ChunkDelta::sparse_fixture(ChunkCoord(4,5),i,7),2)] });
        let entity=|i| NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(vec![U::CurrentEntity(Lid(2)),U::SetPosition(i as f32,0.)])));
        let mut b=SendBacklog::new_typed(encode(terrain(0)),"terrain_delta",now);
        let mut raw=b.bytes;
        for i in 1..300 {
            for msg in [entity(i),terrain(i)] {
                let kind=msg.traffic_kind();let bytes=encode(msg);raw+=bytes.len();b.push_typed(bytes,kind);
            }
        }
        assert_eq!(b.len(),2);
        assert!(b.bytes<raw/4,"{} / {raw}",b.bytes);
        let before=b.len();
        let event=encode(NetMsg::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(vec![U::CurrentEntity(Lid(2)),U::SetHp(3.)]))));
        b.push_typed(event.clone(),"entity_event");
        b.push_typed(encode(entity(999)),"entity_kinematic");
        assert_eq!(b.len(),before+2);
        assert_eq!(b.items[before].data,event);
        assert_eq!(b.items[before].kind,"entity_event");
        println!("599 packets -> 2, {raw} raw bytes -> {} (plus the final event and snapshot)",b.bytes);
    }
    #[test]
    fn bounded_queue_fails_closed() {
        let start = Instant::now();
        let mut b = SendBacklog::new(vec![1], start);
        b.push(vec![0; SEND_BACKLOG_MAX_BYTES]);
        assert!(b.overflowed);
        assert_eq!(b.bytes, 1);
        assert!(matches!(b.drain(start, |_| Ok(())), BacklogState::Stuck));
    }
}
