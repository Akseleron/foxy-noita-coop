//! The TCP port only connects the local DLL to its own game proxy. This is
//! independent of Steam or the public direct-play UDP address.
use shared::message_socket::bridge_address;
use socket2::{Domain, Socket, Type};
use std::ffi::OsStr;
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};
use tracing::{info, warn};

// connect_timeout in the DLL only covers TCP establishment. A socket in the
// listener's backlog has already completed that handshake and Noita will
// block its game thread reading Ready until we either attach or close it.
const READY_WAIT: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(super) struct Pending {
    incoming: Option<(TcpStream, SocketAddr, Instant)>,
}

impl Pending {
    /// Own at most one *unattached* socket. Never expire a game already
    /// handed to MessageSocket or change the lobby's stream history.
    pub(super) fn poll(
        &mut self,
        listener: &TcpListener,
        now: Instant,
        can_attach: impl FnOnce() -> bool,
    ) -> Option<(TcpStream, SocketAddr)> {
        if self
            .incoming
            .as_ref()
            .is_some_and(|(_, _, start)| now.saturating_duration_since(*start) >= READY_WAIT)
        {
            self.incoming = None;
            warn!("Noita bridge not ready after {READY_WAIT:?}; closed pending socket, lobby kept");
        }
        // Drain even while busy. Extra launches must not wait in the OS
        // backlog or replace an earlier request and restart its deadline.
        if let Ok((stream, addr)) = listener.accept()
            && self.incoming.is_none()
        {
            self.incoming = Some((stream, addr, now));
        }
        self.incoming.as_ref()?;
        if !can_attach() {
            return None;
        }
        self.incoming.take().map(|(stream, addr, _)| (stream, addr))
    }
}

pub(super) fn listen(
    override_addr: Option<&OsStr>,
    port: u16,
    reuse: bool,
) -> io::Result<TcpListener> {
    let address = bridge_address(override_addr, port)?;
    info!("Listening for noita connection on {address}");
    let socket = Socket::new(Domain::for_address(address), Type::STREAM, None)?;
    // SO_REUSEPORT (and Windows SO_REUSEADDR) may route a game to a
    // different lobby. Keep explicit Unix TIME_WAIT reuse only.
    if reuse {
        #[cfg(unix)]
        socket.set_reuse_address(true)?;
        #[cfg(windows)]
        warn!("NP_ALLOW_REUSE_ADDR is ignored on Windows. Select a unique local port.");
    }
    if let Err(e) = socket.bind(&address.into()) {
        if e.kind() == io::ErrorKind::AddrInUse && override_addr.is_none() {
            warn!("Noita port {address} already in use; picking a free loopback port");
            socket.bind(&SocketAddr::new(address.ip(), 0).into())?;
        } else {
            return Err(io::Error::new(
                e.kind(),
                format!("Error binding to {address}: {e}"),
            ));
        }
    }
    socket.listen(1)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn client(listener: &TcpListener) -> TcpStream {
        let socket =
            TcpStream::connect_timeout(&listener.local_addr().unwrap(), Duration::from_secs(2))
                .unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socket
    }

    fn assert_closed(mut socket: TcpStream) {
        match socket.read(&mut [0]) {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
            result => panic!("a game waiting for Ready must see EOF or reset: {result:?}"),
        }
    }

    #[test]
    fn outage_expires_only_the_pending_socket_and_does_not_extend_on_extra_launch() {
        let listener = listen(None, 0, false).unwrap();
        let mut pending = Pending::default();
        let start = Instant::now();
        let mut playing = client(&listener);
        let (mut attached, _) = pending.poll(&listener, start, || true).unwrap();
        attached.set_nonblocking(false).unwrap();
        let waiting = client(&listener);
        assert!(pending.poll(&listener, start, || false).is_none());
        let extra = client(&listener);
        assert!(
            pending
                .poll(&listener, start + READY_WAIT / 2, || false)
                .is_none()
        );
        assert_closed(extra);
        assert!(
            pending
                .poll(&listener, start + READY_WAIT, || false)
                .is_none()
        );
        assert_closed(waiting);
        attached.write_all(b"ok").unwrap();
        let mut bytes = [0; 2];
        playing.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ok");
    }

    #[test]
    fn short_outage_attaches_once_and_expired_game_cannot_steal_a_retry() {
        let listener = listen(None, 0, false).unwrap();
        let mut pending = Pending::default();
        let start = Instant::now();
        let stale = client(&listener);
        assert!(pending.poll(&listener, start, || false).is_none());
        let retry = client(&listener);
        let now = start + READY_WAIT;
        assert!(pending.poll(&listener, now, || false).is_none());
        assert_closed(stale);
        let live = now + READY_WAIT - Duration::from_millis(1);
        let (_game, peer) = pending.poll(&listener, live, || true).unwrap();
        assert_eq!(peer, retry.local_addr().unwrap());
        assert!(pending.poll(&listener, live, || true).is_none());
    }

    #[test]
    fn explicit_endpoint_cannot_mix_lobbies_but_default_falls_back_to_a_free_port() {
        let first = listen(None, 0, true).unwrap();
        let addr = first.local_addr().unwrap();
        assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);
        let explicit = addr.to_string();
        let second = listen(Some(OsStr::new(&explicit)), 1, true);
        assert!(second.is_err());
        let other = listen(None, addr.port(), false).unwrap();
        let other_addr = other.local_addr().unwrap();
        assert_ne!(other_addr.port(), addr.port());
        let _one = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
        let _two = TcpStream::connect_timeout(&other_addr, Duration::from_secs(2)).unwrap();
        assert_eq!(first.accept().unwrap().0.local_addr().unwrap(), addr);
        assert_eq!(other.accept().unwrap().0.local_addr().unwrap(), other_addr);
    }

    #[test]
    fn ipv6_loopback_uses_the_right_socket_family() {
        let listener = listen(Some(OsStr::new("[::1]:0")), 0, false).unwrap();
        let addr = listener.local_addr().unwrap();
        assert_eq!(addr.ip(), Ipv6Addr::LOCALHOST);
        let _client = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
        assert_eq!(listener.accept().unwrap().0.local_addr().unwrap(), addr);
    }
}
