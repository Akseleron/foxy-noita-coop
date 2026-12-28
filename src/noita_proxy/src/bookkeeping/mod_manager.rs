use eframe::egui::{Context, Ui};
use poll_promise::Promise;
use serde::Deserialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};
use steamworks::AppId;
use tracing::{info, warn};

use super::mod_config::Plan;
use crate::{
    cli::Args,
    integrity,
    lang::tr,
    paths::{self, Paths},
    releases::Version,
    steam_helper::SteamState,
};

#[derive(Default)]
enum State {
    #[default]
    JustStarted,
    IsAutomaticPathOk,
    PreSelectPath,
    SelectPath(Promise<Option<PathBuf>>),
    PreCheckMod,
    InvalidPath,
    CheckMod(Promise<bool>),
    WrongBundle,
    Configure(Box<Plan>),
    ConfigError(String),
    Configured(PathBuf),
    Done,
}

#[derive(Default)]
pub struct Modmanager {
    state: State,
}

impl Modmanager {
    pub fn update(
        &mut self,
        ctx: &Context,
        ui: &mut Ui,
        paths: &mut Paths,
        steam_state: Option<&mut SteamState>,
        args: &Args,
    ) {
        if let State::JustStarted = self.state {
            if let Some(path) = &args.exe_path {
                if check_noita_exe_path_valid(path) {
                    paths.noita_exe = Some(path.to_path_buf());
                    paths::realize_noita_paths_from_noita_exe(paths);
                    info!("Path from command line is valid, checking mod now");
                    self.state = State::PreCheckMod;
                } else {
                    warn!("Invalid Noita path {}", path.display());
                    self.state = State::InvalidPath;
                }
            } else if let Some(noita_exe) = &paths.noita_exe
                && check_noita_exe_path_valid(noita_exe)
            {
                info!("Path is valid, checking mod now");
                paths::realize_noita_paths_from_noita_exe(paths);
                self.state = State::PreCheckMod;
            } else {
                try_find_game_path(paths, steam_state.as_deref());
                if let Some(noita_exe) = &paths.noita_exe
                    && check_noita_exe_path_valid(noita_exe)
                {
                    paths::realize_noita_paths_from_noita_exe(paths);
                    self.state = State::IsAutomaticPathOk;
                } else {
                    self.select_noita_file();
                }
            }
        }

        match &self.state {
            State::JustStarted => unreachable!(),
            State::IsAutomaticPathOk => {
                ui.heading(tr("modman_found_automatically"));
                ui.label(paths.noita_exe().display().to_string());
                if ui.button(tr("modman_use_this")).clicked() {
                    self.state = State::PreCheckMod;
                    ctx.request_repaint();
                }
                if ui.button(tr("modman_select_manually")).clicked() {
                    self.state = State::PreSelectPath;
                }
            }

            State::PreSelectPath => {
                self.select_noita_file();
            }
            State::SelectPath(promise) => {
                match promise.ready() {
                    Some(Some(path)) => {
                        if !check_noita_exe_path_valid(path) {
                            self.state = State::InvalidPath;
                        } else {
                            paths.noita_exe = Some(path.to_path_buf());
                            paths::realize_noita_paths_from_noita_exe(paths);
                            self.state = State::PreCheckMod;
                        }
                    }
                    Some(None) => {
                        self.state = State::InvalidPath;
                    }
                    None => {}
                }
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            }
            State::InvalidPath => {
                ui.label(tr("modman_invalid_path"));
                if ui.button(tr("button_select_again")).clicked() {
                    self.select_noita_file();
                }
            }
            State::PreCheckMod => {
                let root = paths.noita_quantew_install().clone();
                self.state = State::CheckMod(Promise::spawn_thread("verify-bundle", move || {
                    is_mod_ok(&root)
                }));
                ctx.request_repaint();
            }
            State::CheckMod(promise) => {
                ui.label(tr("foxy_verify_mod"));
                ui.spinner();
                if let Some(ok) = promise.ready() {
                    self.state = if !ok {
                        State::WrongBundle
                    } else {
                        try_find_save_path(paths);
                        Self::offer_settings(paths.noita_save.as_deref())
                    };
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            }
            State::WrongBundle => {
                ui.heading(tr("foxy_install_required"));
                ui.label(paths.noita_quantew_install().display().to_string());
                ui.label(tr("foxy_bundle_instructions"));
                if ui.button(tr("button_retry")).clicked() {
                    self.state = State::PreCheckMod;
                }
                if ui.button(tr("modman_another_path")).clicked() {
                    self.select_noita_file();
                }
            }
            State::Configure(plan) => {
                ui.label(tr("foxy_enable_offer"));
                ui.label(plan.root().display().to_string());
                if ui.button(tr("foxy_enable_backup")).clicked() {
                    let parent = paths
                        .proxy_settings
                        .as_deref()
                        .and_then(Path::parent)
                        .unwrap_or(Path::new("."))
                        .join("foxy-ew-backups");
                    self.state = if !is_mod_ok(paths.noita_quantew_install()) {
                        State::WrongBundle
                    } else {
                        match plan.apply(&parent) {
                            Ok(backup) => State::Configured(backup),
                            Err(err) => State::ConfigError(format!("{err:#}")),
                        }
                    };
                } else if ui.button(tr("foxy_enable_skip")).clicked() {
                    self.state = State::Done;
                }
            }
            State::ConfigError(error) => {
                ui.label(tr("foxy_config_error"));
                ui.label(error);
                if ui.button(tr("button_retry")).clicked() {
                    self.state = State::PreCheckMod;
                }
                if ui.button(tr("foxy_enable_skip")).clicked() {
                    self.state = State::Done;
                }
            }
            State::Configured(backup) => {
                ui.label(tr("foxy_backup_location"));
                ui.label(backup.display().to_string());
                if ui.button(tr("button_continue")).clicked() {
                    self.state = State::Done;
                }
            }
            State::Done => {}
        }
    }

    fn offer_settings(path: Option<&Path>) -> State {
        let Some(path) = path else { return State::Done };
        match Plan::load(path) {
            Ok(None) => State::Done,
            Ok(Some(plan)) => State::Configure(Box::new(plan)),
            Err(e) => State::ConfigError(format!("{e:#}")),
        }
    }

    fn select_noita_file(&mut self) {
        let promise = Promise::spawn_thread("select-path", move || {
            rfd::FileDialog::new()
                .add_filter("executable", &["exe"])
                .set_title(tr("modman_path_to_exe"))
                .pick_file()
        });
        self.state = State::SelectPath(promise);
    }

    pub fn is_done(&self) -> bool {
        matches!(self.state, State::Done)
    }
}

pub fn try_find_game_path(paths: &mut Paths, steam_state: Option<&SteamState>) {
    info!("Trying to find game path");
    if let Some(state) = steam_state {
        let apps = state.client.apps();
        let app_id = AppId::from(881100);
        if apps.is_app_installed(app_id) {
            let app_install_dir = apps.app_install_dir(app_id);
            paths.noita_install = Some(app_install_dir.into());
            let noita_install = paths.noita_install();
            paths.noita_exe = Some(PathBuf::from(noita_install).join("noita.exe"));
            info!(
                "Found game path with steam: {}",
                paths.noita_exe().display()
            )
        } else {
            info!("App not installed");
        }
    }
}

pub fn try_find_save_path(paths: &mut Paths) {
    // Never use a stale profile after the user selects another library.
    paths.noita_save = None;
    if cfg!(target_os = "windows") {
        // Noita uses AppData folder instead of %AppData%
        let Some(home) = env::var_os("USERPROFILE") else {
            return;
        };
        let appdata_path = PathBuf::from(home).join("AppData");
        info!("Appdata path: {}", appdata_path.display());
        let save_path = appdata_path.join("LocalLow/Nolla_Games_Noita/");
        info!("Trying save path: {}", save_path.display());
        if save_path.exists() {
            info!("Save path exists");
            paths.noita_save = Some(save_path);
        } else {
            info!("Save path does not exist");
        }
    }
    if cfg!(target_os = "linux") {
        let Some(game) = paths.noita_install.as_deref() else {
            return;
        };
        let explicit = env::var_os("FOXY_EW_COMPAT_DIR");
        paths.noita_save = paths::proton_prefix(game, explicit.as_deref())
            .map(|p| p.join(paths::PROTON_SAVE))
            .filter(|p| p.is_dir());
    }

    match &paths.noita_save {
        Some(path) => info!("Found game save path: {}", path.display()),
        None => warn!("Could not find game save path"),
    }
}

pub fn get_progress(noita_save: Option<&Path>) -> Option<Vec<String>> {
    let flags_path = noita_save?.join("save00/persistent/flags/");
    Some(
        fs::read_dir(&flags_path)
            .inspect_err(|e| warn!("Could not read progress: read_dir failed: {e}"))
            .ok()?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().into_string().ok())
            // This entitlement belongs to the local player, never the lobby.
            .filter(|flag| !flag.starts_with("ew_foxy_personal_orb_pending_v5_"))
            .collect(),
    )
    .inspect(|progress: &Vec<String>| info!("Found {} progress entries", progress.len()))
}

pub fn is_mod_ok(root: &Path) -> bool {
    if !integrity::matching_bundle(root) {
        return false;
    }
    fs::read_to_string(root.join("files/version.lua"))
        .ok()
        .and_then(|v| Version::parse_from_mod(&v))
        == Some(Version::current())
}

pub(crate) fn check_noita_exe_path_valid(game_path: &Path) -> bool {
    game_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("noita.exe"))
        && game_path.is_file()
}

#[derive(Deserialize)]
struct ModEntry {
    #[serde(rename = "@enabled")]
    enabled: u8,
    #[serde(rename = "@name")]
    name: String,
}

#[derive(Deserialize)]
struct Mods {
    #[serde(rename = "Mod", default)]
    mod_entries: Vec<ModEntry>,
}

pub fn get_mods(saves_path: &Path) -> eyre::Result<Vec<String>> {
    let xml = super::mod_config::read_mods(saves_path)?;
    let data: Mods = quick_xml::de::from_reader(xml.as_slice())?;
    let mut res = Vec::new();
    for m in data.mod_entries {
        if m.enabled == 1 {
            res.push(m.name)
        }
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn personal_orb_receipts_are_never_advertised_as_host_progress() {
        let dir = tempfile::tempdir().unwrap();
        let flags = dir.path().join("save00/persistent/flags");
        fs::create_dir_all(&flags).unwrap();
        fs::write(flags.join("ew_foxy_personal_orb_pending_v5_00"), b"").unwrap();
        fs::write(flags.join("progress_orb_pickup_01"), b"").unwrap();
        assert_eq!(
            get_progress(Some(dir.path())).unwrap(),
            ["progress_orb_pickup_01"]
        );
    }

    #[test]
    fn version_marker_alone_is_not_an_installation() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("quant.ew");
        fs::create_dir_all(root.join("files")).unwrap();
        let marker = root.join("files/version.lua");
        fs::write(&marker, br#"return "1.6.8""#).unwrap();
        assert!(!is_mod_ok(&root));
        assert!(marker.exists());
        fs::create_dir(tmp.path().join("noita.exe")).unwrap();
        assert!(!check_noita_exe_path_valid(&tmp.path().join("noita.exe")));
    }
    #[test]
    fn offer_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(matches!(Modmanager::offer_settings(None), State::Done));
        assert!(matches!(
            Modmanager::offer_settings(Some(root)),
            State::ConfigError(_)
        ));
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
        fs::create_dir(root.join("save_shared")).unwrap();
        fs::create_dir(root.join("save00")).unwrap();
        fs::write(root.join("save_shared/config.xml"), b"<Config/>").unwrap();
        fs::write(root.join("save00/mod_config.xml"), b"<Mods/>").unwrap();
        assert!(matches!(
            Modmanager::offer_settings(Some(root)),
            State::Configure(_)
        ));
        assert_eq!(
            fs::read(root.join("save_shared/config.xml")).unwrap(),
            b"<Config/>"
        );
        assert!(get_mods(root).unwrap().is_empty());
    }
}
