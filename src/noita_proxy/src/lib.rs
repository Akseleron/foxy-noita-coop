use std::{
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    ops::Deref,
    sync::{Arc, atomic::Ordering},
    thread::JoinHandle,
};

pub use app::App;
pub use bookkeeping::mod_manager::is_mod_ok as verify_mod;
pub use cli::{Args, connect_cli, host_cli};
pub use util::{lang, steam_helper};

use audio_settings::AudioSettings;
use bookkeeping::{mod_manager, releases};
use game_map::ImageMap;
use game_settings::{DefaultSettings, GameSettings};
use lang::tr;
use player_settings::{PlayerAppearance, PlayerColor, PlayerPicker};

mod bookkeeping;
#[path = "../../update/processes.rs"]
mod processes;
#[path = "../../update/manifest.rs"]
mod release_manifest;

/// CLI and GUI must agree about the installed payload before opening a lobby.
pub fn select_build() -> eyre::Result<()> {
    let exe = std::env::current_exe()?;
    let Some(platform) = exe.parent() else {
        return Ok(());
    };
    if platform
        .file_name()
        .is_some_and(|name| name == release_manifest::ARCH)
    {
        let root = platform
            .parent()
            .ok_or_else(|| eyre::eyre!("Missing package root"))?;
        release_manifest::set_current(root)?;
    }
    Ok(())
}
mod integrity;
mod lobby_code;
pub mod net;
pub mod paths;
mod player_cosmetics;
mod util;

mod app;
mod audio_settings;
mod connection_view;
mod game_map;
mod game_settings;
mod log_view;
mod moderation;
mod perk_options;
mod player_settings;

mod cli;

const DEFAULT_PORT: u16 = 5123;

pub(crate) fn parse_connect_addr(raw: &str) -> eyre::Result<SocketAddr> {
    let addr = raw.trim();

    if let Ok(addr) = addr.parse::<SocketAddr>() {
        return Ok(addr);
    }

    if let Ok(ip) = addr.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_PORT));
    }

    let mut addrs = if addr.contains(':') {
        addr.to_socket_addrs()?
    } else {
        (addr, DEFAULT_PORT).to_socket_addrs()?
    };

    addrs
        .next()
        .ok_or_else(|| eyre::eyre!("could not resolve address: {addr}"))
}

pub struct NetManStopOnDrop(pub Arc<net::NetManager>, Option<JoinHandle<()>>);

impl Deref for NetManStopOnDrop {
    type Target = Arc<net::NetManager>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for NetManStopOnDrop {
    fn drop(&mut self) {
        self.0.continue_running.store(false, Ordering::Relaxed);
        self.1.take().unwrap().join().unwrap();
    }
}

#[cfg(test)]
#[path = "../../shared/wire_examples.rs"]
mod wire_examples;
