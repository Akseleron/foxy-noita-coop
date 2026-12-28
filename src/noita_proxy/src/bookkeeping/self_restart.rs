use std::{
    convert::Infallible,
    io,
    process::{Command, exit},
};

use crate::lobby_code::{LobbyCode, LobbyKind};

pub struct SelfRestarter {
    command: Command,
}

impl SelfRestarter {
    pub fn new(args: &crate::Args, paths: &crate::paths::Paths) -> io::Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        // Keep only GUI context. Never pass a stale lobby ID or a second
        // override to the new process. Pass native arguments, not a command line.
        for (flag, value) in [
            ("--exe-path", &paths.noita_exe),
            ("--settings-path", &paths.proxy_settings),
            ("--save-state-path", &paths.proxy_save_state),
        ] {
            if let Some(value) = value {
                command.arg(flag).arg(value);
            }
        }
        if let Some(value) = &args.launch_cmd {
            command.arg("--launch-cmd").arg(value);
        }
        if let Some(value) = &args.language {
            command.arg("--language").arg(value);
        }
        if let Some(value) = args.ui_zoom_factor {
            command.arg("--ui-zoom-factor").arg(value.to_string());
        }
        Ok(Self { command })
    }

    pub fn override_lobby_kind(&mut self, lobby_mode: LobbyKind) -> &mut Self {
        self.command.arg("--override-lobby-kind");
        self.command.arg(format!("{lobby_mode:?}"));
        self
    }

    pub fn connect_to(&mut self, lobby: LobbyCode) -> &mut Self {
        self.command.arg("--auto-connect-to");
        self.command.arg(lobby.serialize());
        self
    }

    pub fn restart(&mut self) -> io::Result<Infallible> {
        self.command.spawn()?;
        exit(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Args, paths::Paths};
    use argh::FromArgs;
    #[test]
    fn switch_keeps_verified_paths_and_replaces_the_old_lobby() {
        let args = Args::from_args(
            &["proxy"],
            &[
                "--launch-cmd",
                "'two words/proton'",
                "--language",
                "ru-RU",
                "--ui-zoom-factor",
                "1.25",
                "--auto-connect-to",
                "e0s64w",
                "--override-lobby-kind",
                "Steam",
            ],
        )
        .unwrap();
        let paths = Paths {
            noita_exe: Some("игра с пробелами/noita.exe".into()),
            proxy_settings: Some("профиль/proxy.ron".into()),
            proxy_save_state: Some("профиль/save_state".into()),
            ..Default::default()
        };
        let code = LobbyCode::parse("e0g12w").unwrap();
        let mut restarter = SelfRestarter::new(&args, &paths).unwrap();
        restarter.override_lobby_kind(code.kind).connect_to(code);
        let raw: Vec<_> = restarter
            .command
            .get_args()
            .map(|s| s.to_str().unwrap())
            .collect();
        let next = Args::from_args(&["proxy"], &raw).unwrap();
        assert_eq!(next.launch_cmd, args.launch_cmd);
        assert_eq!(next.exe_path, paths.noita_exe);
        assert_eq!(next.settings_path, paths.proxy_settings);
        assert_eq!(next.save_state_path, paths.proxy_save_state);
        assert_eq!(next.language, args.language);
        assert_eq!(next.ui_zoom_factor, args.ui_zoom_factor);
        assert_eq!(next.auto_connect_to, Some(code));
        assert_eq!(next.override_lobby_kind, Some(code.kind));
    }
}
