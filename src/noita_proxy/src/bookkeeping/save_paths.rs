use std::fs;
use std::path::PathBuf;

use tracing::{error, info, warn};

use crate::{bookkeeping::settings::Settings, paths};

/// Paths that are saved and loaded by the proxy
pub(crate) struct SavePaths {
    pub settings_path: PathBuf,
    pub save_state_path: PathBuf,
}

impl SavePaths {
    pub fn new(settings_path: PathBuf, save_state_path: PathBuf) -> Self {
        SavePaths {
            settings_path,
            save_state_path,
        }
    }

    pub fn new_with_maybe_override(
        settings_path: Option<PathBuf>,
        save_state_path: Option<PathBuf>,
    ) -> SavePaths {
        use Prefer::*;
        enum Prefer {
            Custom,
            NextToExe,
            ProjectDirs,
        }

        let project_dirs = paths::project_dirs();
        let proxy_exe_dir = paths::proxy_exe_dir();
        let settings_next_to_exe_path = proxy_exe_dir.join(paths::DEFAULT_PROXY_SETTINGS_NAME);

        let settings_prefer: Prefer;
        let settings_path = if let Some(settings_path) = settings_path {
            settings_prefer = Custom;
            settings_path
        } else if settings_next_to_exe_path.exists() {
            settings_prefer = NextToExe;
            settings_next_to_exe_path
        } else if let Some(project_dirs) = &project_dirs {
            settings_prefer = ProjectDirs;
            project_dirs
                .config_dir()
                .join(paths::DEFAULT_PROXY_SETTINGS_NAME)
        } else {
            warn!(
                "There is no path override and failed to get project dirs. Falling back to 'next to exe' to store settings and save states."
            );
            settings_prefer = NextToExe;
            settings_next_to_exe_path
        };

        let save_state_path = if let Some(save_state_path) = save_state_path {
            save_state_path
        } else {
            let get_project_dirs_path = || {
                project_dirs
                    .as_ref()
                    .expect("project_dirs is already checked to be some")
                    .data_dir()
                    .join(paths::DEFAULT_PROXY_SAVE_STATE_NAME)
            };
            match settings_prefer {
                Custom => settings_path
                    .parent()
                    .unwrap_or(&proxy_exe_dir)
                    .join(paths::DEFAULT_PROXY_SAVE_STATE_NAME),
                ProjectDirs => get_project_dirs_path(),
                NextToExe => proxy_exe_dir.join(paths::DEFAULT_PROXY_SAVE_STATE_NAME),
            }
        };

        if matches!(settings_prefer, ProjectDirs) {
            let _ = fs::create_dir_all(
                project_dirs
                    .expect("project_dirs is already checked to be some")
                    .config_dir(),
            );
        }
        // A custom settings path belongs to its own profile. Never silently
        // combine that profile with the user's old EW checkpoints.
        for path in [&settings_path, &save_state_path] {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                let _ = fs::create_dir_all(parent);
            }
        }

        info!("Settings path: {}", settings_path.display());
        info!("Save state path: {}", save_state_path.display());

        Self::new(settings_path, save_state_path)
    }

    pub fn load_settings(&self) -> Settings {
        self.load_checked().0
    }

    pub fn load_checked(&self) -> (Settings, Option<String>) {
        match Settings::load(&self.settings_path) {
            Ok(settings) => (settings, None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Settings::default(), None),
            Err(e) => {
                warn!("Preserving unreadable settings file: {e}");
                (
                    Settings::default(),
                    Some(format!("{} ({e})", self.settings_path.display())),
                )
            }
        }
    }

    #[expect(unused, reason = "Saving is done through Settings directly for now")]
    pub fn save_settings(&self, settings: Settings) {
        match settings.save(&self.settings_path) {
            Ok(()) => (),
            Err(e) => error!("Failed to save settings: {e}"),
        }
    }
}
