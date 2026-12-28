//! Some WinSock implementations lack the ancillary socket options expected
//! by quinn-udp. Keep Quinn's endpoint and protocol; only replace UDP I/O.
//! One datagram per call, no GSO, no ECN metadata, conservative MTU handling.
use quinn::{
    AsyncUdpSocket, UdpPoller,
    udp::{RecvMeta, Transmit},
};
use std::{
    fmt,
    future::Future,
    io::{self, IoSliceMut},
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
};
use tokio::{io::ReadBuf, net::UdpSocket};

pub(super) fn unsupported(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::Unsupported || matches!(e.raw_os_error(), Some(10042 | 10045))
}

#[derive(Debug)]
pub(super) struct BasicUdp(UdpSocket);

impl BasicUdp {
    pub(super) fn wrap(socket: std::net::UdpSocket) -> io::Result<Arc<dyn AsyncUdpSocket>> {
        socket.set_nonblocking(true)?;
        Ok(Arc::new(Self(UdpSocket::from_std(socket)?)))
    }
}
type Writable = Pin<Box<dyn Future<Output = io::Result<()>> + Send + Sync>>;
struct Poller {
    socket: Arc<BasicUdp>,
    waiter: Option<Writable>,
}

impl fmt::Debug for Poller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Poller").finish_non_exhaustive()
    }
}

impl UdpPoller for Poller {
    fn poll_writable(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.waiter.is_none() {
            let socket = self.socket.clone();
            self.waiter = Some(Box::pin(async move { socket.0.writable().await }));
        }
        let ready = ready!(self.waiter.as_mut().unwrap().as_mut().poll(cx));
        self.waiter = None;
        Poll::Ready(ready)
    }
}

impl AsyncUdpSocket for BasicUdp {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Poller {
            socket: self,
            waiter: None,
        })
    }
    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        if transmit
            .segment_size
            .is_some_and(|s| s < transmit.contents.len())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported UDP segmentation",
            ));
        }
        let n = self
            .0
            .try_send_to(transmit.contents, transmit.destination)?;
        if n != transmit.contents.len() {
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(())
    }
    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let (Some(data), Some(info)) = (bufs.first_mut(), meta.first_mut()) else {
            return Poll::Ready(Err(io::ErrorKind::InvalidInput.into()));
        };
        let mut buf = ReadBuf::new(data);
        let source = ready!(self.0.poll_recv_from(cx, &mut buf))?;
        let n = buf.filled().len();
        *info = RecvMeta {
            addr: source,
            len: n,
            stride: n.max(1),
            ecn: None,
            dst_ip: None,
        };
        Poll::Ready(Ok(1))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::poll_fn, time::Duration};
    #[tokio::test]
    async fn portable_socket_preserves_datagrams_without_optional_ancillary_data() {
        let a = BasicUdp::wrap(std::net::UdpSocket::bind("127.0.0.1:0").unwrap()).unwrap();
        let b = BasicUdp::wrap(std::net::UdpSocket::bind("127.0.0.1:0").unwrap()).unwrap();
        assert_eq!(a.max_transmit_segments(), 1);
        assert!(a.may_fragment() && unsupported(&io::Error::from_raw_os_error(10045)));
        assert!(!unsupported(&io::Error::from(io::ErrorKind::AddrInUse)));
        let mut poller = a.clone().create_io_poller();
        tokio::time::timeout(Duration::from_secs(5), async {
            for msg in [b"FEW5".as_slice(), b"one separate datagram"] {
                poll_fn(|cx| poller.as_mut().poll_writable(cx))
                    .await
                    .unwrap();
                a.try_send(&Transmit {
                    destination: b.local_addr().unwrap(),
                    ecn: None,
                    contents: msg,
                    segment_size: None,
                    src_ip: None,
                })
                .unwrap();
                let mut data = [0; 64];
                let mut info = [RecvMeta::default()];
                let len =
                    poll_fn(|cx| b.poll_recv(cx, &mut [IoSliceMut::new(&mut data)], &mut info))
                        .await
                        .unwrap();
                assert_eq!(len, 1);
                assert_eq!(info[0].addr, a.local_addr().unwrap());
                assert_eq!(info[0].stride, msg.len());
                assert_eq!(&data[..info[0].len], msg);
            }
        })
        .await
        .unwrap();
    }
}
