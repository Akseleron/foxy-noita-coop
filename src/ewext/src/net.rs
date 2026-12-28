//! The DES dispatcher owns the bridge until it has finished handling a message.
//! Applying damage can synchronously enter Lua again, including a vanilla
//! on-death money drop. Let that callback write a whole frame on this same
//! connection. It must not drive the receiver or borrow the active module.
use std::{
    cell::RefCell,
    env,
    marker::PhantomData,
    sync::{Arc, Mutex, MutexGuard, TryLockError},
};

use shared::{
    NoitaInbound, NoitaOutbound,
    message_socket::{MessageSocket, bridge_address},
};

type Socket = MessageSocket<NoitaInbound, NoitaOutbound>;
type Bridge = Arc<Mutex<Socket>>;

pub(crate) struct NetManager {
    socket: Bridge,
}

thread_local! {
    static CALLBACK: RefCell<Option<Bridge>> = const { RefCell::new(None) };
}

// Scope and drop on the calling thread. NETMANAGER still serializes dispatch,
// connect, finalization and reads. No alias to the outer &mut NetManager.
#[must_use]
pub(crate) struct CallbackScope(PhantomData<*mut ()>);

impl Drop for CallbackScope {
    fn drop(&mut self) {
        CALLBACK.with_borrow_mut(Option::take);
    }
}

fn io(bridge: &Bridge) -> eyre::Result<MutexGuard<'_, Socket>> {
    match bridge.try_lock() {
        Ok(socket) => Ok(socket),
        Err(TryLockError::WouldBlock) => Err(eyre::eyre!("Bridge I/O already in progress")),
        Err(TryLockError::Poisoned(_)) => Err(eyre::eyre!("Bridge I/O poisoned")),
    }
}

// A real I/O error must propagate. Falling back after a partially written
// length or payload would duplicate bytes and corrupt the ordered stream.
pub(crate) fn callback_write(message: Option<&NoitaOutbound>) -> Option<eyre::Result<()>> {
    CALLBACK.with_borrow(|slot| {
        slot.as_ref().map(|bridge| {
            let mut socket = io(bridge)?;
            match message {
                Some(msg) => socket.write(msg),
                None => socket.flush(),
            }
        })
    })
}

impl NetManager {
    pub(crate) fn new() -> eyre::Result<Self> {
        let address = bridge_address(env::var_os("NP_NOITA_ADDR").as_deref(), 21251)?;
        #[cfg(debug_assertions)]
        println!("Connecting to {address:?}");
        let socket = MessageSocket::connect(&address)?;

        Ok(Self::from_socket(socket))
    }

    fn from_socket(socket: Socket) -> Self {
        Self {
            socket: Arc::new(Mutex::new(socket)),
        }
    }

    pub(crate) fn allow_callback_writes(&self) -> eyre::Result<CallbackScope> {
        CALLBACK.with_borrow_mut(|slot| {
            eyre::ensure!(slot.is_none(), "Nested bridge dispatcher");
            *slot = Some(Arc::clone(&self.socket));
            Ok(CallbackScope(PhantomData))
        })
    }

    pub(crate) fn send(&mut self, msg: &NoitaOutbound) -> eyre::Result<()> {
        io(&self.socket)?.write(msg)
    }

    pub(crate) fn recv(&mut self) -> eyre::Result<NoitaInbound> {
        io(&self.socket)?.read()
    }

    pub(crate) fn try_recv(&mut self) -> eyre::Result<Option<NoitaInbound>> {
        io(&self.socket)?.try_read()
    }

    pub(crate) fn flush(&mut self) -> eyre::Result<()> {
        io(&self.socket)?.flush()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use shared::des::{DesToProxy, Gid};
    use std::net::{TcpListener, TcpStream};

    pub(crate) fn pair() -> (NetManager, MessageSocket<NoitaOutbound, NoitaInbound>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        (
            NetManager::from_socket(Socket::new(client).unwrap()),
            MessageSocket::new(peer).unwrap(),
        )
    }

    fn des(id: u64) -> NoitaOutbound {
        NoitaOutbound::DesToProxy(DesToProxy::ReleaseAuthority(Gid(id)))
    }

    #[test]
    fn nested_binary_drops_preserve_order_on_one_writer() {
        let (mut net, mut peer) = pair();
        assert!(callback_write(None).is_none());
        net.send(&des(42)).unwrap();
        {
            let _scope = net.allow_callback_writes().unwrap();
            assert!(net.allow_callback_writes().is_err());
            assert!(
                std::thread::spawn(|| callback_write(None).is_none())
                    .join()
                    .unwrap()
            );
            crate::send_raw(vec![6, 0, 255, 0]).unwrap();
            crate::send_raw(vec![6, 0, 255, 1]).unwrap();
            callback_write(None).unwrap().unwrap();
            net.send(&des(43)).unwrap();
        }
        assert!(callback_write(None).is_none());
        net.flush().unwrap();
        assert!(matches!(
            peer.read().unwrap(),
            NoitaOutbound::DesToProxy(DesToProxy::ReleaseAuthority(Gid(42)))
        ));
        for i in 0..2 {
            assert!(matches!(peer.read().unwrap(), NoitaOutbound::Raw(v) if v == [6, 0, 255, i]));
        }
        assert!(matches!(
            peer.read().unwrap(),
            NoitaOutbound::DesToProxy(DesToProxy::ReleaseAuthority(Gid(43)))
        ));
    }

    #[test]
    fn callback_error_never_falls_back_or_leaks_to_successor() {
        fn fail(net: &NetManager) -> eyre::Result<()> {
            let _scope = net.allow_callback_writes()?;
            crate::send_raw(vec![6, 11])?;
            let _busy = io(&net.socket)?;
            crate::send_raw(vec![6, 12])
        }
        let (mut net, mut peer) = pair();
        assert_eq!(
            fail(&net).unwrap_err().to_string(),
            "Bridge I/O already in progress"
        );
        assert!(callback_write(None).is_none());
        net.send(&des(11)).unwrap();
        net.flush().unwrap();
        assert!(matches!(peer.read().unwrap(), NoitaOutbound::Raw(v) if v == [6, 11]));
        assert!(matches!(
            peer.read().unwrap(),
            NoitaOutbound::DesToProxy(DesToProxy::ReleaseAuthority(Gid(11)))
        ));
        let (mut next, mut other) = pair();
        let _scope = next.allow_callback_writes().unwrap();
        crate::send_raw(vec![6, 13]).unwrap();
        next.flush().unwrap();
        assert!(matches!(other.read().unwrap(), NoitaOutbound::Raw(v) if v == [6, 13]));
    }
}
