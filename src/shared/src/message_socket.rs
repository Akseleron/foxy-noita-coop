use std::{
    collections::VecDeque,
    io::{BufReader, BufWriter, Read, Write},
    marker::PhantomData,
    net::{SocketAddr, TcpStream},
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

use bitcode::{DecodeOwned, Encode};
use eyre::{Context, bail};
use tracing::info;

/// Both sides must agree on one numeric loopback endpoint. An explicit but
/// invalid override must never silently select the default lobby. Port zero
/// is permitted for a listener. The launcher passes the actual bound port.
pub fn bridge_address(
    value: Option<&std::ffi::OsStr>,
    default_port: u16,
) -> std::io::Result<SocketAddr> {
    let Some(value) = value else {
        return Ok(SocketAddr::new(
            std::net::Ipv4Addr::LOCALHOST.into(),
            default_port,
        ));
    };
    value
        .to_str()
        .and_then(|s| s.parse::<SocketAddr>().ok())
        .filter(|addr| addr.ip().is_loopback())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "NP_NOITA_ADDR must be a numeric loopback address and port, e.g. 127.0.0.1:21251",
            )
        })
}

/// Upper bound on a single framed message, to stop a corrupt or hostile length
/// prefix from turning into a multi-gigabyte allocation. The largest legitimate
/// message is a world update (~82 KB, see PIXEL_RUN_MAX in world_sync/world.lua)
/// plus entity-sync batches, so this leaves a very wide margin.
pub const MAX_MESSAGE_LEN: u32 = 64 * 1024 * 1024;

fn read_one<T: DecodeOwned>(mut buf: impl Read) -> eyre::Result<(T, usize)> {
    let mut len_buf = [0u8; 4];
    buf.read_exact(&mut len_buf)
        .wrap_err("Couldn't receive the length from stream")?;
    let len = u32::from_le_bytes(len_buf);
    if len == 0 {
        bail!("Failed to decode message body: empty frame");
    }
    if len > MAX_MESSAGE_LEN {
        bail!("Message length {len} exceeds the maximum of {MAX_MESSAGE_LEN}");
    }
    let mut out_buf = vec![0; usize::try_from(len)?];
    buf.read_exact(out_buf.as_mut_slice())
        .wrap_err("Couldn't read message body")?;
    bitcode::decode(&out_buf)
        .map(|value| (value, out_buf.len()))
        .wrap_err("Failed to decode message body")
}

// Bound read-ahead by encoded bytes and object count. One large frame can
// progress through an otherwise empty queue. The reader may own one more
// frame while waiting. The encoded-size bound is not an allocator-size claim.
const QUEUE_BYTES: usize = 8 * 1024 * 1024;
const QUEUE_FRAMES: usize = 512;

struct Pending<T> {
    frames: VecDeque<(eyre::Result<T>, usize)>,
    bytes: usize,
    closed: bool,
}

struct Inbox<T> {
    state: Mutex<Pending<T>>,
    changed: Condvar,
}

impl<T> Inbox<T> {
    fn new() -> Self {
        Self {
            state: Mutex::new(Pending {
                frames: VecDeque::new(),
                bytes: 0,
                closed: false,
            }),
            changed: Condvar::new(),
        }
    }

    fn send(&self, frame: eyre::Result<(T, usize)>) -> bool {
        let size = frame.as_ref().map_or(0, |f| f.1);
        let mut state = self.state.lock().unwrap();
        while !state.closed
            && !state.frames.is_empty()
            && (state.frames.len() >= QUEUE_FRAMES
                || state.bytes.saturating_add(size) > QUEUE_BYTES)
        {
            state = self.changed.wait(state).unwrap();
        }
        if state.closed {
            return false;
        }
        state.bytes += size;
        state.frames.push_back((frame.map(|f| f.0), size));
        self.changed.notify_one();
        true
    }

    fn receive(&self, blocking: bool) -> eyre::Result<Option<T>> {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some((frame, size)) = state.frames.pop_front() {
                state.bytes -= size;
                self.changed.notify_one();
                return frame.map(Some);
            }
            if state.closed {
                bail!("Channel disconnected");
            }
            if !blocking {
                return Ok(None);
            }
            state = self.changed.wait(state).unwrap();
        }
    }

    fn close(&self) {
        self.state.lock().unwrap().closed = true;
        self.changed.notify_all();
    }
}

struct CloseOnDrop<T>(Arc<Inbox<T>>);
impl<T> Drop for CloseOnDrop<T> {
    fn drop(&mut self) {
        self.0.close();
    }
}

pub struct MessageSocket<Inbound, Outbound> {
    socket: BufWriter<TcpStream>,
    recv_messages: Arc<Inbox<Inbound>>,
    reader_thread: Option<JoinHandle<()>>,
    _phantom: PhantomData<fn() -> Outbound>,
}

impl<Inbound: DecodeOwned + Send + 'static, Outbound: Encode> MessageSocket<Inbound, Outbound> {
    pub fn new(socket: TcpStream) -> eyre::Result<Self> {
        if !socket.local_addr()?.ip().is_loopback() || !socket.peer_addr()?.ip().is_loopback() {
            bail!("The Noita bridge is local only");
        }
        socket.set_write_timeout(Some(Duration::from_secs(10)))?;
        // The proxy sets this on its accepted sockets, but the ewext side (which
        // connects) never did - leaving Nagle enabled on the game -> proxy
        // direction, which is the one on the frame-critical path.
        socket.set_nodelay(true)?;
        let recv_messages = Arc::new(Inbox::new());
        let sender = Arc::clone(&recv_messages);
        let reader_thread = Some(thread::spawn({
            let socket = socket.try_clone()?;
            move || {
                let _close = CloseOnDrop(Arc::clone(&sender));
                let mut socket = BufReader::new(socket);
                loop {
                    let res = read_one(&mut socket);
                    let res_was_error = res.is_err();
                    if !sender.send(res) {
                        break;
                    }
                    if res_was_error {
                        break;
                    }
                }
            }
        }));

        Ok(Self {
            // A single world-sync chunk can reach ~82 KB; with the default 8 KB
            // BufWriter capacity every such message went straight to the kernel
            // and could block the game thread. Size the buffer past that.
            socket: BufWriter::with_capacity(256 * 1024, socket),
            recv_messages,
            reader_thread,
            _phantom: PhantomData,
        })
    }

    pub fn connect(addr: &SocketAddr) -> eyre::Result<Self> {
        if !addr.ip().is_loopback() || addr.port() == 0 {
            bail!("Noita requires a bound local proxy address");
        }
        let stream = TcpStream::connect_timeout(addr, Duration::from_secs(1))?;
        Self::new(stream).wrap_err("Failed to wrap socket")
    }

    pub fn read(&mut self) -> eyre::Result<Inbound> {
        self.recv_messages
            .receive(true)?
            .ok_or_else(|| eyre::eyre!("Channel disconnected"))
    }

    pub fn try_read(&mut self) -> eyre::Result<Option<Inbound>> {
        self.recv_messages.receive(false)
    }

    /// Wait for a complete incoming frame, a terminal reader error, or
    /// timeout. Keep the frame queued for the normal bounded read turn.
    /// The reader and the predicate share the same lock, so a notification
    /// just before this call cannot strand an already queued action.
    pub fn wait_readable(&self, timeout: Duration) -> bool {
        let inbox = &self.recv_messages;
        let (state, _) = inbox
            .changed
            .wait_timeout_while(inbox.state.lock().unwrap(), timeout, |state| {
                state.frames.is_empty() && !state.closed
            })
            .unwrap();
        state.closed || !state.frames.is_empty()
    }

    // Reject oversized writes before the length prefix reaches the peer.
    pub fn write(&mut self, value: &Outbound) -> eyre::Result<()> {
        let encoded = bitcode::encode(value);
        if encoded.is_empty() || encoded.len() > MAX_MESSAGE_LEN as usize {
            bail!("Invalid encoded message size");
        }
        self.socket
            .write_all(&u32::to_le_bytes(
                u32::try_from(encoded.len()).wrap_err("Message too large to be sent")?,
            ))
            .wrap_err("Couldn't write length to stream")?;
        self.socket
            .write_all(&encoded)
            .wrap_err("Couldn't write message body to stream")?;
        Ok(())
    }

    pub fn flush(&mut self) -> eyre::Result<()> {
        self.socket.flush()?;
        Ok(())
    }
}

impl<Inbound, Outbound> Drop for MessageSocket<Inbound, Outbound> {
    fn drop(&mut self) {
        self.recv_messages.close();
        self.socket
            .get_mut()
            .shutdown(std::net::Shutdown::Both)
            .ok();
        if let Some(handle) = self.reader_thread.take() {
            handle.join().ok();
        }
        info!("Message socket dropped");
    }
}
