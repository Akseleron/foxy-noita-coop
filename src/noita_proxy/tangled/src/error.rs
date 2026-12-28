use std::{error::Error, fmt::Display};

use crossbeam::channel::SendError;

/// Describes possible errors
#[derive(Debug)]
pub enum NetError {
    /// Tried to use an invalid peer id.
    UnknownPeer,
    /// Peer is not able to communicate with other peers anymore.
    Disconnected,
    /// Tried to send a message larger than the configured maximum.
    MessageTooLong,
    /// Queue full. Nothing was accepted. The caller must retry reliable data.
    Dropped,
    Other,
}

impl Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::UnknownPeer => write!(f, "No peer with this id"),
            NetError::Disconnected => write!(f, "Not connected"),
            NetError::MessageTooLong => {
                write!(f, "Message exceeds the configured frame limit")
            }
            NetError::Dropped => write!(f, "Send queue full"),
            NetError::Other => write!(f, "Other"),
        }
    }
}

impl Error for NetError {}

impl<T> From<SendError<T>> for NetError {
    fn from(_: SendError<T>) -> Self {
        Self::Disconnected
    }
}
