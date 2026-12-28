use std::{
    ffi::OsString,
    fs::File,
    io::{self, BufRead, BufReader},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command},
};

use steamworks::AppId;
use tracing::{info, warn};

use crate::{paths::Paths, steam_helper::SteamState};

struct NoitaStartCmd {
    executable: OsString,
    args: Vec<OsString>,
    steam_install: Option<PathBuf>,
    noita_compat_data: Option<PathBuf>,
}

impl NoitaStartCmd {
    fn from_full_args(args: &[OsString]) -> Option<Self> {
        let (executable, args) = args.split_first()?;
        if executable.is_empty() {
            return None;
        }
        Some(Self {
            executable: executable.to_owned(),
            args: args.to_vec(),
            steam_install: None,
            noita_compat_data: None,
        })
    }
}

pub enum LaunchTokenResult<'a> {
    Ok(LaunchToken<'a>),
    AlreadyStarted,
    CantStart,
}

pub struct LaunchToken<'a>(&'a mut NoitaLauncher);

pub struct NoitaLauncher {
    noita_install: PathBuf,
    start_args: Option<NoitaStartCmd>,
    noita_process: Option<Child>,
    pub last_error: Option<String>,
}

impl NoitaLauncher {
    pub fn new(
        paths: &Paths,
        start_args: Option<&str>,
        steam_state: Option<&mut SteamState>,
    ) -> Self {
        let noita_install = paths.noita_install();

        let default_start_args = || {
            if cfg!(target_os = "windows") {
                Some(NoitaStartCmd {
                    executable: paths.noita_exe().as_os_str().to_owned(),
                    args: Vec::new(),
                    steam_install: None,
                    noita_compat_data: None,
                })
            } else {
                linux_try_get_noita_start_cmd(paths, steam_state)
            }
        };

        let start_args = match start_args {
            Some(raw) => shlex::split(raw)
                .map(|v| v.into_iter().map(OsString::from).collect::<Vec<_>>())
                .and_then(|args| NoitaStartCmd::from_full_args(&args)),
            None => default_start_args(),
        };

        Self {
            noita_install: noita_install.to_path_buf(),
            start_args,
            noita_process: None,
            last_error: None,
        }
    }

    pub(crate) fn check_if_noita_running(&mut self) -> bool {
        match self.noita_process.as_mut().map(Child::try_wait) {
            Some(Ok(Some(status))) => {
                self.noita_process = None;
                if !status.success() {
                    self.last_error = Some(status.to_string());
                }
                false
            }
            Some(Ok(None)) => true,
            Some(Err(e)) => {
                // Don't start a second game while the first process is unaccounted for.
                self.last_error = Some(e.to_string());
                true
            }
            None => false,
        }
    }

    fn command(&self, endpoint: Option<SocketAddr>) -> io::Result<Command> {
        let Some(address) = endpoint.filter(|a| a.ip().is_loopback() && a.port() != 0) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "No local game port",
            ));
        };
        let cmd = self
            .start_args
            .as_ref()
            .ok_or_else(|| io::Error::other("No valid launch command"))?;
        let mut child = Command::new(&cmd.executable);
        if let (Some(steam), Some(compat)) = (&cmd.steam_install, &cmd.noita_compat_data) {
            child
                .env("STEAM_COMPAT_CLIENT_INSTALL_PATH", steam)
                .env("STEAM_COMPAT_DATA_PATH", compat);
        }
        child
            .env("NP_NOITA_ADDR", address.to_string())
            .env("SteamAppId", "881100")
            .env("SteamGameId", "881100")
            .current_dir(&self.noita_install)
            .args(&cmd.args);
        Ok(child)
    }

    pub fn launch_token(&mut self) -> LaunchTokenResult<'_> {
        if self.check_if_noita_running() {
            return LaunchTokenResult::AlreadyStarted;
        }

        if self.start_args.is_some() {
            LaunchTokenResult::Ok(LaunchToken(self))
        } else {
            LaunchTokenResult::CantStart
        }
    }
}

fn linux_try_get_noita_start_cmd(
    paths: &Paths,
    steam_state: Option<&mut SteamState>,
) -> Option<NoitaStartCmd> {
    let steam_install = paths.steam_install.as_ref()?.to_owned();
    let library = paths
        .noita_install()
        .parent()
        .filter(|dir| dir.ends_with("common"))
        .and_then(Path::parent)
        .map(Path::to_owned)
        .unwrap_or_else(|| steam_install.join("steamapps"));
    let explicit = std::env::var_os("FOXY_EW_COMPAT_DIR");
    let noita_compatdata_path =
        crate::paths::proton_prefix(paths.noita_install(), explicit.as_deref())?;
    let config_info_path = noita_compatdata_path.join("config_info");
    let config_info_file = File::open(config_info_path)
        .inspect_err(|err| warn!("Couldn't open config_info : {}", err))
        .ok()?;
    let proton_fonts = BufReader::new(config_info_file)
        .lines()
        .nth(1)?
        .inspect_err(|err| warn!("Couldn't find proton fonts paths: {}", err))
        .ok()?;
    let proton_fonts = Path::new(&proton_fonts);
    let proton_install = proton_path_from_fonts(proton_fonts)?;
    let binary = proton_install.join("proton");
    if !binary.is_absolute() || !binary.is_file() {
        return None;
    }
    let proton_binary = binary.into_os_string();
    let tool_manifest = File::open(proton_install.join("toolmanifest.vdf"))
        .inspect_err(|err| warn!("Couldn't open toolmanifest.vdf file: {}", err))
        .ok()?;
    let mut runtime = None;
    for line in BufReader::new(tool_manifest).lines() {
        let line = line.ok()?;
        if line.trim_start().starts_with("\"require_tool_appid\"") {
            if runtime.is_some() {
                return None;
            }
            runtime = Some(line.split('"').nth(3)?.parse::<u32>().ok()?);
        }
    }
    let noita_exe = paths.noita_exe().as_os_str().to_owned();
    let (executable, args) = if let Some(id) = runtime.filter(|n| *n != 0) {
        let mut options = Vec::new();
        if let Some(state) = steam_state {
            let path = PathBuf::from(state.client.apps().app_install_dir(AppId::from(id)));
            if path.is_absolute() {
                options.push(path);
            }
        }
        if id == 1628350 {
            options.push(proton_install.parent()?.join("SteamLinuxRuntime_sniper"));
            options.push(library.join("common/SteamLinuxRuntime_sniper"));
            options.push(steam_install.join("steamapps/common/SteamLinuxRuntime_sniper"));
        }
        let entry = options
            .into_iter()
            .map(|dir| dir.join("_v2-entry-point"))
            .find(|p| p.is_file())?;
        (
            entry.into_os_string(),
            vec!["--verb=run".into(), proton_binary, "run".into(), noita_exe],
        )
    } else {
        (proton_binary, vec!["run".into(), noita_exe])
    };
    Some(NoitaStartCmd {
        executable,
        args,
        steam_install: Some(steam_install),
        noita_compat_data: Some(noita_compatdata_path),
    })
}

fn proton_path_from_fonts(proton_path_fonts: &Path) -> Option<PathBuf> {
    Some(proton_path_fonts.parent()?.parent()?.parent()?.into())
}

impl LaunchToken<'_> {
    pub fn start_game(&mut self, endpoint: Option<SocketAddr>, verified: bool) {
        if !verified {
            self.0.last_error = Some(crate::lang::tr("foxy_install_required"));
            return;
        }
        let result = self.0.command(endpoint).and_then(|mut cmd| cmd.spawn());
        match result {
            Ok(child) => {
                info!("Started Noita child {}", child.id());
                self.0.noita_process = Some(child);
                self.0.last_error = None;
            }
            Err(error) => {
                warn!("Noita launch failed: {error}");
                self.0.last_error = Some(error.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::realize_noita_paths_from_noita_exe;
    use std::{ffi::OsStr, fs};
    fn paths(tmp: &Path) -> Paths {
        let mut paths = Paths {
            noita_exe: Some(tmp.join("Library 2/steamapps/common/Noita/noita.exe")),
            steam_install: Some(tmp.join("Steam")),
            ..Default::default()
        };
        realize_noita_paths_from_noita_exe(&mut paths);
        paths
    }

    #[test]
    fn missing_or_broken_overrides_do_not_launch_a_different_game() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let p = paths(tmp.path());
        for raw in ["", "'unterminated", "''"] {
            let mut launcher = NoitaLauncher::new(&p, Some(raw), None);
            assert!(matches!(
                launcher.launch_token(),
                LaunchTokenResult::CantStart
            ));
        }
        let mut launcher = NoitaLauncher::new(&p, Some("'not a game' 'two words'"), None);
        assert!(launcher.command(None).is_err());
        for invalid in ["127.0.0.1:0", "0.0.0.0:24567", "192.0.2.1:24567"] {
            assert!(launcher.command(Some(invalid.parse().unwrap())).is_err());
        }
        for alternate in ["[::1]:23456", "127.0.0.2:23456"] {
            let cmd = launcher.command(Some(alternate.parse().unwrap()))?;
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == "NP_NOITA_ADDR" && v == Some(OsStr::new(alternate)))
            );
        }
        let address = Some("127.0.0.1:24567".parse().unwrap());
        let before = std::env::current_dir()?;
        let cmd = launcher.command(address)?;
        assert_eq!(cmd.get_current_dir(), Some(p.noita_install().as_path()));
        assert_eq!(cmd.get_program(), "not a game");
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [OsStr::new("two words")]
        );
        assert!(
            cmd.get_envs()
                .any(|(k, v)| k == "NP_NOITA_ADDR" && v == Some(OsStr::new("127.0.0.1:24567")))
        );
        let LaunchTokenResult::Ok(mut token) = launcher.launch_token() else {
            panic!()
        };
        token.start_game(address, false);
        assert!(launcher.last_error.is_some() && launcher.noita_process.is_none());
        assert_eq!(std::env::current_dir()?, before);
        Ok(())
    }

    #[test]
    fn selected_library_prefix_and_checked_runtime() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let p = paths(tmp.path());
        let compat = tmp.path().join("Library 2/steamapps/compatdata/881100");
        let proton = tmp.path().join("Steam/steamapps/common/Proton тест");
        let runtime = proton
            .parent()
            .unwrap()
            .join("SteamLinuxRuntime_sniper/_v2-entry-point");
        fs::create_dir_all(compat.join("pfx"))?;
        fs::create_dir_all(&proton)?;
        fs::create_dir_all(runtime.parent().unwrap())?;
        fs::write(
            compat.join("config_info"),
            format!("version\n{}/files/share/fonts\n", proton.display()),
        )?;
        fs::write(proton.join("proton"), b"")?;
        fs::write(
            proton.join("toolmanifest.vdf"),
            br#""require_tool_appid" "1628350""#,
        )?;
        assert!(linux_try_get_noita_start_cmd(&p, None).is_none());
        fs::write(&runtime, b"")?;
        let cmd = linux_try_get_noita_start_cmd(&p, None).unwrap();
        assert_eq!(cmd.noita_compat_data, Some(compat.canonicalize()?));
        assert_eq!(cmd.executable, runtime);
        assert_eq!(cmd.args[0], "--verb=run");
        assert_eq!(cmd.args[1], proton.join("proton"));
        assert_eq!(cmd.args[3], p.noita_exe().as_os_str());
        fs::write(proton.join("toolmanifest.vdf"), b"\xff\x01")?;
        assert!(linux_try_get_noita_start_cmd(&p, None).is_none());
        Ok(())
    }
}
