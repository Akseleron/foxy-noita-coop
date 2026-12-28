use std::env;

use shared::{
    NoitaInbound, NoitaOutbound,
    message_socket::{bridge_address, MessageSocket},
};

pub(crate) struct NetManager {
    socket: MessageSocket<NoitaInbound, NoitaOutbound>,
}

impl NetManager {
    pub(crate) fn new() -> eyre::Result<Self> {
        let address = bridge_address(env::var_os("NP_NOITA_ADDR").as_deref(), 21251)?;
        #[cfg(debug_assertions)]
        println!("Connecting to {address:?}");
        let socket = MessageSocket::connect(&address)?;

        Ok(NetManager { socket })
    }

    pub(crate) fn send(&mut self, msg: &NoitaOutbound) -> eyre::Result<()> {
        self.socket.write(msg)
    }

    pub(crate) fn recv(&mut self) -> eyre::Result<NoitaInbound> {
        self.socket.read()
    }

    pub(crate) fn try_recv(&mut self) -> eyre::Result<Option<NoitaInbound>> {
        self.socket.try_read()
    }

    pub(crate) fn flush(&mut self) -> eyre::Result<()> {
        self.socket.flush()
    }
}
