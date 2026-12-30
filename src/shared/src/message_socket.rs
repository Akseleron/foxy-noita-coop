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

// Once a write has failed we cannot tell how much of a frame the peer
// received. Only a new bridge can safely accept further writes.
struct FrameWriter<W: Write> {
    output: Option<BufWriter<W>>,
    shutdown: fn(W),
}

impl<W: Write> FrameWriter<W> {
    fn write_frame(&mut self, encode: impl FnOnce() -> Vec<u8>) -> std::io::Result<()> {
        let writer = self.output.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;
        let bytes = encode();
        // Validation happens before either write. A rejected frame leaves
        // earlier buffered frames and the connection intact.
        if bytes.is_empty() || bytes.len() > MAX_MESSAGE_LEN as usize {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Invalid encoded message size",
            ));
        }
        let result = writer
            .write_all(&(bytes.len() as u32).to_le_bytes())
            .and_then(|_| writer.write_all(&bytes));
        self.finish(result)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let writer = self.output.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;
        let result = writer.flush();
        self.finish(result)
    }

    fn finish(&mut self, result: std::io::Result<()>) -> std::io::Result<()> {
        if result.is_err() {
            self.close();
        }
        result
    }

    // Lua relies on this context only for a terminal I/O failure. A size
    // check can reject one item without damaging this writer.
    fn report(&self, error: std::io::Error) -> eyre::Report {
        let cause = eyre::Report::new(error);
        if self.output.is_none() {
            cause.wrap_err("Local bridge writer closed")
        } else {
            cause
        }
    }

    fn close(&mut self) {
        if let Some(writer) = self.output.take() {
            // Dropping a BufWriter normally tries to resend pending bytes.
            let (stream, _) = writer.into_parts();
            (self.shutdown)(stream);
        }
    }
}

pub struct MessageSocket<Inbound, Outbound> {
    socket: FrameWriter<TcpStream>,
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
            socket: FrameWriter {
                output: Some(BufWriter::with_capacity(256 * 1024, socket)),
                shutdown: |stream| {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                },
            },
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

    pub fn write(&mut self, value: &Outbound) -> eyre::Result<()> {
        self.socket
            .write_frame(|| bitcode::encode(value))
            .map_err(|e| self.socket.report(e))
    }

    pub fn flush(&mut self) -> eyre::Result<()> {
        self.socket.flush().map_err(|e| self.socket.report(e))
    }
}

impl<Inbound, Outbound> Drop for MessageSocket<Inbound, Outbound> {
    fn drop(&mut self) {
        self.recv_messages.close();
        self.socket.close();
        if let Some(handle) = self.reader_thread.take() {
            handle.join().ok();
        }
        info!("Message socket dropped");
    }
}

#[cfg(test)]
mod writer_tests {
    use super::*;
    use std::{cell::RefCell, io, rc::Rc};

    #[derive(Default)]
    struct Sink {
        bytes: Vec<u8>,
        fail_at: Option<usize>,
        fail_flush: bool,
        flushes: usize,
        shutdowns: usize,
    }

    // Fail exactly once. A retry or a BufWriter drop would otherwise succeed
    // and append extra bytes, even after shutdown in this deliberately lax sink.
    struct Probe(Rc<RefCell<Sink>>);

    impl Write for Probe {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            let mut s = self.0.borrow_mut();
            let limit = s.fail_at.map_or(data.len(), |at| at - s.bytes.len());
            if limit == 0 {
                s.fail_at = None;
                return Err(io::ErrorKind::TimedOut.into());
            }
            let n = limit.min(data.len());
            s.bytes.extend_from_slice(&data[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            let mut s = self.0.borrow_mut();
            s.flushes += 1;
            if std::mem::take(&mut s.fail_flush) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(())
        }
    }

    fn pair(capacity: usize) -> (FrameWriter<Probe>, Rc<RefCell<Sink>>) {
        let sink = Rc::new(RefCell::new(Sink::default()));
        let writer = FrameWriter {
            output: Some(BufWriter::with_capacity(capacity, Probe(sink.clone()))),
            shutdown: |probe| probe.0.borrow_mut().shutdowns += 1,
        };
        (writer, sink)
    }

    fn terminal(mut writer: FrameWriter<Probe>, sink: Rc<RefCell<Sink>>, expected: &[u8]) {
        assert_eq!(sink.borrow().shutdowns, 1);
        assert_eq!(
            writer
                .write_frame(|| panic!("encoded after failure"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(
            writer.flush().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        writer.close();
        drop(writer);
        assert_eq!(sink.borrow().shutdowns, 1);
        assert_eq!(sink.borrow().bytes, expected);
    }

    #[test]
    fn partial_next_frame_in_production_buffer_is_terminal() {
        const CAP: usize = 256 * 1024;
        let large = vec![0x55; CAP - 9];
        let mut raw = (large.len() as u32).to_le_bytes().to_vec();
        raw.extend_from_slice(&large);
        raw.extend_from_slice(&[4, 0, 0, 0, 1, 2, 3, 4]);
        for cut in [CAP - 3, CAP - 1, CAP + 1] {
            let (mut writer, sink) = pair(CAP);
            writer.write_frame(|| large.clone()).unwrap();
            sink.borrow_mut().fail_at = Some(cut);
            let err = writer
                .write_frame(|| vec![1, 2, 3, 4])
                .and_then(|_| writer.flush())
                .unwrap_err();
            let failure = writer.report(err);
            assert_eq!(failure.to_string(), "Local bridge writer closed");
            assert_eq!(
                failure.downcast_ref::<io::Error>().unwrap().kind(),
                io::ErrorKind::TimedOut
            );
            terminal(writer, sink, &raw[..cut]);
        }
    }

    #[test]
    fn closed_writer_rejects_both_entry_points_while_a_new_socket_starts_clean() {
        fn connect() -> (MessageSocket<Vec<u8>, Vec<u8>>, TcpStream) {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let sender = MessageSocket::connect(&listener.local_addr().unwrap()).unwrap();
            let (reader, _) = listener.accept().unwrap();
            reader
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            (sender, reader)
        }
        let (mut failed, mut peer) = connect();
        failed.write(&vec![1, 2]).unwrap();
        failed.socket.close();
        for e in [
            failed.flush().unwrap_err(),
            failed.write(&vec![3]).unwrap_err(),
        ] {
            assert_eq!(e.to_string(), "Local bridge writer closed");
        }
        drop(failed);
        assert_eq!(peer.read(&mut [0u8]).unwrap(), 0);
        let (mut fresh, mut reader) = connect();
        let bytes = vec![4, 5, 6];
        fresh.write(&bytes).unwrap();
        fresh.flush().unwrap();
        assert_eq!(read_one::<Vec<u8>>(&mut reader).unwrap().0, bytes);
    }

    #[test]
    fn short_prefix_or_body_is_terminal() {
        let frame = [4, 0, 0, 0, 7, 8, 9, 10];
        for cut in 0..frame.len() {
            let (mut writer, sink) = pair(1);
            sink.borrow_mut().fail_at = Some(cut);
            let error = writer.write_frame(|| frame[4..].to_vec()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            terminal(writer, sink, &frame[..cut]);
        }
    }

    #[test]
    fn failed_buffer_drain_never_replays_even_on_drop() {
        for explicit in [false, true] {
            let (mut writer, sink) = pair(10);
            writer.write_frame(|| vec![1, 2, 3]).unwrap();
            sink.borrow_mut().fail_at = Some(5);
            let result = if explicit {
                writer.flush()
            } else {
                writer.write_frame(|| vec![4]) // prefix triggers implicit drain
            };
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
            terminal(writer, sink, &[3, 0, 0, 0, 1]);
        }
    }

    #[test]
    fn flush_failure_is_terminal_even_after_all_bytes_were_sent() {
        let (mut writer, sink) = pair(64);
        writer.write_frame(|| vec![6]).unwrap();
        sink.borrow_mut().fail_flush = true;
        assert_eq!(writer.flush().unwrap_err().kind(), io::ErrorKind::TimedOut);
        terminal(writer, sink.clone(), &[1, 0, 0, 0, 6]);
        assert_eq!(sink.borrow().flushes, 1);
    }

    #[test]
    fn rejected_frame_preserves_order_and_buffering() {
        let (mut writer, sink) = pair(64);
        writer.write_frame(|| vec![7, 8]).unwrap();
        assert_eq!(
            writer.write_frame(Vec::new).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let rejected = writer.write_frame(Vec::new).unwrap_err();
        assert_eq!(
            writer.report(rejected).to_string(),
            "Invalid encoded message size"
        );
        writer.write_frame(|| vec![9]).unwrap();
        assert!(sink.borrow().bytes.is_empty());
        writer.flush().unwrap();
        assert_eq!(sink.borrow().bytes, [2, 0, 0, 0, 7, 8, 1, 0, 0, 0, 9]);
        assert_eq!(sink.borrow().flushes, 1);
        assert_eq!(sink.borrow().shutdowns, 0);
    }
}
