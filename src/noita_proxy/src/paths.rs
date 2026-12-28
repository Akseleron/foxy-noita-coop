//! Paths that the proxy will uses

use std::path::PathBuf;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

pub const DEFAULT_PROXY_LOG_NAME: &str = "ew_log.txt";
pub const DEFAULT_PROXY_LOG_OLD_NAME: &str = "ew_log_old.txt";
pub const DEFAULT_PROXY_SETTINGS_NAME: &str = "proxy.ron";
pub const DEFAULT_PROXY_SAVE_STATE_NAME: &str = "save_state"; // this is a dir

pub const NOITA_QUANTEW_INSTALL: &str = "mods/quant.ew";
pub const QUANTEW_PLAYER_SPRITESHEET: &str = "files/system/player/unmodified.png";

pub const PROJECT_DIRS_ORGANIZATION: &str = "Foxy";
pub const PROJECT_DIRS_APPLICATION: &str = "foxyew5";

// Linux only paths
pub const PROTON_SAVE: &str = "pfx/drive_c/users/steamuser/AppData/LocalLow/Nolla_Games_Noita";

/// A configured prefix is authoritative, even if it is missing. In that case
/// never offer XML edits in a different profile by silently falling back.
pub(crate) fn proton_prefix(
    game: &std::path::Path,
    explicit: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    let compat = match explicit.filter(|v| !v.is_empty()) {
        Some(value) => {
            let path = PathBuf::from(value);
            if !path.is_absolute() {
                return None;
            }
            path
        }
        None => {
            let real = game.canonicalize().unwrap_or_else(|_| game.to_owned());
            real.parent()?.ends_with("common").then_some(())?;
            real.parent()?.parent()?.join("compatdata/881100")
        }
    };
    (compat.join("pfx").is_dir() && compat.join("config_info").is_file())
        .then(|| compat.canonicalize().ok())
        .flatten()
}

#[cfg(test)]
mod prefix_tests {
    use super::*;
    use std::{ffi::OsStr, fs};

    #[test]
    fn select_only_the_same_prefix_as_the_game_command() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let game = root.join("steamapps/common/Noita");
        let primary = root.join("steamapps/compatdata/881100");
        let alternate = root.join("Новый профиль");
        fs::create_dir_all(&game)?;
        for path in [&primary, &alternate] {
            fs::create_dir_all(path.join(PROTON_SAVE))?;
            fs::write(path.join("config_info"), b"test")?;
        }
        for default in [None, Some(OsStr::new(""))] {
            assert_eq!(proton_prefix(&game, default), Some(primary.canonicalize()?));
        }
        assert_eq!(
            proton_prefix(&game, Some(alternate.as_os_str())),
            Some(alternate.canonicalize()?)
        );
        fs::remove_file(alternate.join("config_info"))?;
        assert!(proton_prefix(&game, Some(alternate.as_os_str())).is_none());
        assert!(proton_prefix(&game, Some(OsStr::new("other"))).is_none());
        assert!(proton_prefix(&primary, None).is_none());
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Paths {
    /// Usually
    /// - Windows: `C:\Program Files (x86)\Steam\steamapps\common\Noita`
    /// - Linux: `$XDG_DATA_HOME/Steam/steamapps/common/Noita`
    ///
    /// This is not serialized because it's currently always realized from [`Self::noita_exe`].
    #[serde(skip)]
    pub noita_install: Option<PathBuf>,

    /// Usually
    /// - Windows: `C:\Program Files (x86)\Steam\steamapps\common\Noita\noita.exe`
    /// - Linux: `$XDG_DATA_HOME/Steam/steamapps/common/Noita/noita.exe`
    pub noita_exe: Option<PathBuf>,

    /// Usually
    /// - Windows: `C:\Program Files (x86)\Steam\steamapps\common\Noita\mods\quant.ew`
    /// - Linux: `$XDG_DATA_HOME/Steam/steamapps/common/Noita/mods/quant.ew`
    ///
    /// This is not serialized because it's currently always realized from [`Self::noita_exe`].
    #[serde(skip)]
    pub noita_quantew_install: Option<PathBuf>,

    /// Usually
    /// - Windows: `C:\Program Files (x86)\Steam\steamapps\common\Noita\mods\quant.ew\files\system\player\unmodified.png`
    /// - Linux: `$XDG_DATA_HOME/Steam/steamapps/common/Noita/mods/quant.ew/files/system/player/unmodified.png`
    ///
    /// This is not serialized because it's currently always realized from [`Self::noita_exe`].
    #[serde(skip)]
    pub noita_quantew_player_spritesheet: Option<PathBuf>,

    /// Usually
    /// - Windows: `%USERPROFILE%\AppData\LocalLow\Nolla_Games_Noita\`
    /// - Linux: `$XDG_DATA_HOME/Steam/steamapps/compatdata/881100/pfx/drive_c/users/steamuser/AppData/LocalLow/Nolla_Games_Noita/`
    pub noita_save: Option<PathBuf>,

    /// Usually
    /// - Linux: `$XDG_DATA_HOME/Steam`
    ///
    /// Not used in Windows at the momment. Only used by noita_launcher.rs
    ///
    /// This is not serialized because they're always defaulted to the xdg.
    pub steam_install: Option<PathBuf>,

    /// Usually
    /// - Windows: `%APPDATA%\Foxy\foxyew5\proxy.ron`
    /// - Linux: `$XDG_CONFIG_HOME/foxyew5/proxy.ron`
    ///
    /// This is not serialized because this path is always either taken from CLI args or searched.
    #[serde(skip)]
    pub proxy_settings: Option<PathBuf>,

    /// Usually
    /// - Windows: `%APPDATA%\Foxy\foxyew5\save_state\`
    /// - Linux: `$XDG_DATA_HOME/foxyew5/save_state/`
    ///
    /// This is not serialized because this path is always either taken from CLI args or searched.
    #[serde(skip)]
    pub proxy_save_state: Option<PathBuf>,
}

#[rustfmt::skip]
impl Paths {
    pub fn noita_install(&self) -> &PathBuf {
        self.noita_install.as_ref().expect("noita_install path is Some")
    }
    pub fn noita_exe(&self) -> &PathBuf {
        self.noita_exe.as_ref().expect("noita_exe path is Some")
    }
    pub fn noita_quantew_install(&self) -> &PathBuf {
        self.noita_quantew_install.as_ref().expect("noita_quantew_install path is Some")
    }
    pub fn noita_quantew_player_spritesheet(&self) -> &PathBuf {
        self.noita_quantew_player_spritesheet.as_ref().expect("noita_quantew_player_spritesheet path is Some")
    }
    pub fn noita_save(&self) -> &PathBuf {
        self.noita_save.as_ref().expect("noita_save path is Some")
    }
    pub fn steam_install(&self) -> &PathBuf {
        self.steam_install.as_ref().expect("steam_install path is Some")
    }
    pub fn proxy_settings(&self) -> &PathBuf {
        self.proxy_settings.as_ref().expect("proxy_settings path is Some")
    }
    pub fn proxy_save_state(&self) -> &PathBuf {
        self.proxy_save_state.as_ref().expect("save_state path is Some")
    }
}

pub fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("", PROJECT_DIRS_ORGANIZATION, PROJECT_DIRS_APPLICATION)
}

pub fn proxy_exe_dir() -> PathBuf {
    std::env::current_exe()
        .map(|p| p.parent().unwrap().to_path_buf())
        .unwrap_or(".".into())
}

/// Set `noita_install` from `noita_exe`
/// Set `noita_quantew_install` from `noita_install`
/// Set `noita_quantew_player_spritesheet` from `noita_quantew_install`
pub fn realize_noita_paths_from_noita_exe(paths: &mut Paths) {
    let noita_exe = paths.noita_exe();
    paths.noita_install = Some(
        noita_exe
            .parent()
            .expect("noita_exe is valid")
            .to_path_buf(),
    );
    paths.noita_quantew_install = Some(paths.noita_install().join(NOITA_QUANTEW_INSTALL));
    paths.noita_quantew_player_spritesheet = Some(
        paths
            .noita_quantew_install()
            .join(QUANTEW_PLAYER_SPRITESHEET),
    );
}

pub fn get_steam_install() -> Option<PathBuf> {
    if let Ok(data_home) = std::env::var("XDG_DATA_HOME") {
        Some(PathBuf::from(data_home).join("Steam"))
    } else if let Ok(home) = std::env::var("HOME") {
        Some(PathBuf::from(home).join(".local/share/Steam"))
    } else {
        None
    }
}
