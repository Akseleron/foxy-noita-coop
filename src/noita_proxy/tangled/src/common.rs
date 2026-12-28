//! Various common public types.

use std::fmt::Display;

use bitcode::{Decode, Encode};

/// Counters for one real QUIC hop, from the start of its current path.
/// A guest has a path to the host only. Never attribute a relay's RTT to
/// a guest on the far side of the host.
#[derive(Clone, Copy, Debug)]
pub struct DirectPath {
    pub rtt: std::time::Duration,
    pub window_bytes: u64,
    pub lost_packets: u64,
    pub sent_packets: u64,
    pub sent_bytes: u64,
    pub received_bytes: u64,
    pub sent_datagrams: u64,
    pub received_datagrams: u64,
    pub datagram_space: usize,
    pub counters: DirectCounters,
}

/// Transport observations only. Several QUIC frames may share one UDP
/// datagram. None of these counts represent acknowledged game actions.
#[derive(Clone, Copy, Debug, Default)]
pub struct DirectCounters {
    pub udp: u64,
    pub acks: u64,
    pub streams: u64,
    pub pings: u64,
    pub frequency: u64,
    pub lost_bytes: u64,
    pub congestion: u64,
}

/// Per-peer settings. Peers that are connected to the same host, as well as the host itself, should have the same settings.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    max_frame_bytes: Option<usize>,
    pub(crate) session_recovery: bool,
}

impl Settings {
    /// Set a smaller upper bound, including the bitcode routing header.
    pub fn bounded(max_frame_bytes: usize) -> Self {
        Self {
            session_recovery: false,
            max_frame_bytes: Some(max_frame_bytes.clamp(64, crate::MAX_MESSAGE_LEN)),
        }
    }

    /// Enable only for applications which keep an ordered, acknowledged log
    /// above the transport. A second PeerConnected for an existing id means
    /// the authenticated path changed. Replay unacknowledged messages.
    /// Send regular host heartbeats (FEW5 uses one second). Seven seconds
    /// without a host application record may trigger a path renewal. Neither
    /// transport acknowledgements nor relayed traffic are host heartbeats.
    /// Both ends must explicitly enable this wire format.
    pub fn with_session_recovery(mut self) -> Self {
        self.session_recovery = true;
        self
    }

    pub(crate) fn max_frame_bytes(&self) -> usize {
        self.max_frame_bytes.unwrap_or(crate::MAX_MESSAGE_LEN)
    }
}

/// Tells how reliable a message is.
#[derive(Encode, Decode, Clone, Copy, PartialEq, Debug)]
pub enum Reliability {
    /// Message will be delivered at most once.
    Unreliable,
    /// Message will be resent until its arrival is confirmed.
    /// Will be delivered at most once.
    Reliable,
}

impl Reliability {
    pub fn from_reliability_bool(reliable: bool) -> Reliability {
        if reliable {
            Reliability::Reliable
        } else {
            Reliability::Unreliable
        }
    }
}

#[derive(Debug, Encode, Decode, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    One(PeerId),
    Broadcast,
}

/// A value which refers to a specific peer.
/// Peer 0 is always the host.
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy, Encode, Decode)]
pub struct PeerId(pub u16);

/// Possible network events, returned by `Peer.recv()`.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum NetworkEvent {
    /// A new peer has connected.
    PeerConnected(PeerId),
    /// Peer has disconnected.
    PeerDisconnected(PeerId),
    /// Message has been received.
    Message(Message),
}

/// A message received from a peer.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Message {
    /// Original peer who sent the message.
    pub src: PeerId,
    /// The data that has been sent.
    pub data: Vec<u8>,
}

/// Current peer state
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerState {
    /// Waiting for connection. Switches to `Connected` right after id from the host has been acquired.
    /// Note: hosts switches to 'Connected' basically instantly.
    #[default]
    PendingConnection,
    /// Connected to host and ready to send/receive messages.
    Connected,
    /// No longer connected, won't reconnect.
    Disconnected,
}

impl Display for PeerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PeerState::PendingConnection => write!(f, "Connection pending..."),
            PeerState::Connected => write!(f, "Connected"),
            PeerState::Disconnected => write!(f, "Disconnected"),
        }
    }
}

impl PeerId {
    pub const HOST: PeerId = PeerId(0);
}

impl Display for PeerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl Destination {
    pub(crate) fn is_broadcast(self) -> bool {
        matches!(self, Destination::Broadcast)
    }
    pub(crate) fn to_one(self) -> Option<PeerId> {
        if let Self::One(peer_id) = self {
            Some(peer_id)
        } else {
            None
        }
    }
}
