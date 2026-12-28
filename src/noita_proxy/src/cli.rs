use std::{net::SocketAddr, path::PathBuf, process::exit, thread::sleep, time::Duration};

use argh::{FromArgValue, FromArgs};
use tangled::Peer;

use crate::{
    AudioSettings,
    bookkeeping::{save_paths::SavePaths, save_state::SaveState, settings::Settings},
    game_settings::GameSettings,
    lobby_code::{LobbyCode, LobbyKind},
    mod_manager,
    net::{NetManager, NetManagerInit, NetManagerPaths, omni::PeerVariant, steam_networking},
    parse_connect_addr, paths, steam_helper,
    util::steam_helper::LobbyExtraData,
};

#[derive(FromArgs, PartialEq, Debug, Clone)]
/// Noita proxy.
pub struct Args {
    /// noita launch command that will be used.
    #[argh(option)]
    pub launch_cmd: Option<String>,
    /// adjust ui scale; default is 1.0.
    #[argh(option)]
    pub ui_zoom_factor: Option<f32>,
    /// steam lobby code.
    #[argh(option)]
    pub lobby: Option<String>,
    /// host either steam or ip.
    #[argh(option)]
    pub host: Option<String>,
    /// use a direct address without Steam initialization, discovery or save lookup (CLI only)
    #[argh(switch)]
    pub direct_only: bool,

    /// disable voice capture and playback for this CLI session
    #[argh(switch)]
    pub no_audio: bool,

    /// validate this quant.ew directory against the bundled manifest and exit without starting Steam
    #[argh(option)]
    pub verify_mod: Option<PathBuf>,

    /// noita.exe path
    #[argh(option)]
    pub exe_path: Option<PathBuf>,
    /// language for gui
    #[argh(option)]
    pub language: Option<String>,

    /// overrides the default settings file location
    #[argh(option)]
    pub settings_path: Option<PathBuf>,

    /// overrides the default save state file location
    #[argh(option)]
    pub save_state_path: Option<PathBuf>,

    // Used internally.
    /// override lobby mode to use. Options: "Gog", "Steam".
    #[argh(option)]
    pub override_lobby_kind: Option<LobbyKind>,
    /// used internally.
    #[argh(option)]
    pub auto_connect_to: Option<LobbyCode>,

    /// also run gdbserver when starting noita. Used for development.
    #[argh(switch)]
    pub run_noita_with_gdb: bool,
}

impl FromArgValue for LobbyKind {
    fn from_arg_value(value: &str) -> Result<Self, String> {
        match value {
            "Steam" => Ok(LobbyKind::Steam),
            "Gog" => Ok(LobbyKind::Gog),
            _ => Err("Unknown mode".to_string()),
        }
    }
}

impl FromArgValue for LobbyCode {
    fn from_arg_value(value: &str) -> Result<Self, String> {
        LobbyCode::parse(value).map_err(|e| e.to_string())
    }
}

fn cli_error(error: impl std::fmt::Display) -> ! {
    tracing::error!("{error}");
    eprintln!("{error}");
    exit(1)
}

fn required<T>(value: Result<T, impl std::fmt::Display>) -> T {
    value.unwrap_or_else(|e| cli_error(e))
}

fn cli_setup(
    args: Args,
) -> (
    Option<steam_helper::SteamState>,
    NetManagerInit,
    LobbyKind,
    AudioSettings,
    steamworks::LobbyType,
    GameSettings,
) {
    let save_paths = SavePaths::new_with_maybe_override(
        args.settings_path.clone(),
        args.save_state_path.clone(),
    );
    let settings = save_paths.load_settings();
    let Settings {
        color: appearance,
        app: saved_state,
        mut audio,
        mut paths,
    } = settings;
    paths.proxy_settings = Some(save_paths.settings_path.clone());
    paths.proxy_save_state = Some(save_paths.save_state_path.clone());
    audio.disabled |= args.no_audio;
    let mut state = if args.direct_only {
        paths.steam_install = None;
        paths.noita_save = None;
        None
    } else {
        paths.steam_install = paths::get_steam_install();
        steam_helper::SteamState::new(saved_state.spacewars).ok()
    };
    let my_nickname = crate::util::local_name::LocalName::new(
        saved_state.nickname.as_deref(),
        state.as_ref(),
        "Player".into(),
    );

    let paths_override = if args.direct_only {
        paths.noita_exe.clone()
    } else {
        None
    };
    setup_game_paths(&mut paths, args.exe_path.or(paths_override), |paths| {
        if let Some(state) = &mut state {
            mod_manager::try_find_game_path(paths, Some(state));
            if paths.noita_exe.is_none() {
                cli_error("No game found. Specify --exe-path.");
            }
        } else {
            cli_error("Specify the path to noita.exe using --exe-path.");
        }
    });
    if !mod_manager::check_noita_exe_path_valid(paths.noita_exe())
        || !mod_manager::is_mod_ok(paths.noita_quantew_install())
    {
        cli_error(
            "Cannot verify Foxy Noita Co-op 5. Check --exe-path and install the matching complete mod before starting a lobby.",
        );
    }
    if !args.direct_only {
        mod_manager::try_find_save_path(&mut paths);
    }
    let run_save_state = SaveState::new(save_paths.save_state_path);
    let player_png_desc = appearance.create_png_desc(paths.noita_save.clone());
    let paths =
        NetManagerPaths::try_from_paths(&paths).expect("necessary paths for networking are some");
    let netmaninit = NetManagerInit {
        motion_rate: saved_state.motion_rate,
        my_nickname,
        save_state: run_save_state,
        paths,
        player_png_desc,
        noita_port: 21251,
    };
    (
        state,
        netmaninit,
        if saved_state.spacewars {
            LobbyKind::Gog
        } else {
            LobbyKind::Steam
        },
        audio,
        if saved_state.public_lobby {
            steamworks::LobbyType::Public
        } else if saved_state.allow_friends {
            steamworks::LobbyType::FriendsOnly
        } else {
            steamworks::LobbyType::Private
        },
        saved_state.game_settings,
    )
}

fn setup_game_paths(
    paths: &mut paths::Paths,
    exe_path: Option<PathBuf>,
    find_game_path: impl FnOnce(&mut paths::Paths),
) {
    // An explicit executable must take precedence over Steam's installed copy, as in the GUI.
    if let Some(exe_path) = exe_path {
        paths.noita_exe = Some(exe_path);
    } else {
        find_game_path(paths);
    }
    paths::realize_noita_paths_from_noita_exe(paths);
}

pub fn connect_cli(lobby: String, args: Args) {
    let (state, netmaninit, kind, audio, _, _) = cli_setup(args);
    let variant = if lobby.contains(':') {
        let p = required(Peer::connect(
            required(parse_connect_addr(&lobby)),
            crate::net::omni::direct_settings(),
        ));
        while p.my_id().is_none() {
            if p.state() == tangled::PeerState::Disconnected {
                cli_error("Direct connection failed. Check the address and use the same Foxy Noita Co-op 5 build on every computer.");
            }
            sleep(Duration::from_millis(100))
        }
        PeerVariant::Tangled(p)
    } else if let Some(state) = state {
        let peer = steam_networking::SteamPeer::new_connect(
            required(LobbyCode::parse(lobby.trim())).code,
            state.client,
        );
        PeerVariant::Steam(peer)
    } else {
        println!("no steam");
        exit(1)
    };
    let player_path = netmaninit.paths.noita_quantew_player_spritesheet.clone();
    let netman = NetManager::new(variant, netmaninit, audio);
    required(netman.start_inner(player_path, Some(kind)));
}

/// Bind to the provided `bind_addr` with `args` with CLI output only.
///
/// The `bind_addr` is either `Some` address/port pair to bind to, or `None` to use Steam networking.
pub fn host_cli(bind_addr: Option<SocketAddr>, args: Args) {
    let (state, netmaninit, kind, audio, lobbytype, mut game_settings) = cli_setup(args);
    crate::net::prepare_host_run_seed(&mut game_settings, &netmaninit.save_state);
    let variant = if let Some(bind_addr) = bind_addr {
        let peer = required(Peer::host(bind_addr, crate::net::omni::direct_settings()));
        PeerVariant::Tangled(peer)
    } else if let Some(state) = state {
        let peer = steam_networking::SteamPeer::new_host(
            lobbytype,
            state.client,
            250,
            LobbyExtraData {
                name: "no name specified".to_string(),
                game_mode: None,
            },
        );
        PeerVariant::Steam(peer)
    } else {
        println!("no steam");
        exit(1)
    };
    let player_path = netmaninit.paths.noita_quantew_player_spritesheet.clone();
    let netman = NetManager::new(variant, netmaninit, audio);
    *netman.pending_settings.lock().unwrap() = game_settings.clone();
    *netman.settings.lock().unwrap() = game_settings;
    required(netman.start_inner(player_path, Some(kind)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use paths::{NOITA_QUANTEW_INSTALL, Paths, QUANTEW_PLAYER_SPRITESHEET};

    #[test]
    fn explicit_executable_overrides_saved_path_and_skips_steam_detection() {
        let mut paths = Paths {
            noita_exe: Some(PathBuf::from("saved/noita.exe")),
            noita_install: Some(PathBuf::from("saved")),
            ..Default::default()
        };
        let install = PathBuf::from("custom copy/Noita");
        let exe = install.join("noita.exe");

        setup_game_paths(&mut paths, Some(exe.clone()), |_| {
            panic!("Steam detection must not run when --exe-path is provided");
        });

        assert_eq!(paths.noita_exe(), &exe);
        assert_eq!(paths.noita_install(), &install);
        assert_eq!(
            paths.noita_quantew_install(),
            &install.join(NOITA_QUANTEW_INSTALL)
        );
        assert_eq!(
            paths.noita_quantew_player_spritesheet(),
            &install
                .join(NOITA_QUANTEW_INSTALL)
                .join(QUANTEW_PLAYER_SPRITESHEET)
        );
    }

    #[test]
    fn missing_executable_uses_steam_detection() {
        let mut paths = Paths::default();
        let exe = PathBuf::from("steam/Noita/noita.exe");

        setup_game_paths(&mut paths, None, |paths| {
            paths.noita_exe = Some(exe.clone());
        });

        assert_eq!(paths.noita_exe(), &exe);
        assert_eq!(paths.noita_install(), exe.parent().unwrap());
    }
}
