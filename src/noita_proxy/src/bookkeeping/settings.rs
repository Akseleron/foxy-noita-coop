use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{
    app::AppSavedState, audio_settings::AudioSettings, paths::Paths,
    player_settings::PlayerAppearance,
};

#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    pub color: PlayerAppearance,
    pub app: AppSavedState,
    pub audio: AudioSettings,
    pub paths: Paths,
}

const MAX_SETTINGS: u64 = 4 * 1024 * 1024;

impl Settings {
    pub fn load(path: &Path) -> io::Result<Settings> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file()
            || crate::integrity::is_link(&metadata)
            || metadata.len() > MAX_SETTINGS
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unsupported or oversized settings file",
            ));
        }
        let mut s = String::new();
        File::open(path)?
            .take(MAX_SETTINGS + 1)
            .read_to_string(&mut s)?;
        if s.len() as u64 > MAX_SETTINGS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Settings grew while reading",
            ));
        }
        ron::from_str(&s).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        // A failed load is not permission to truncate a damaged or unrelated file.
        match Self::load(path) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let data = ron::to_string(self).map_err(io::Error::other)?;
        if data.len() as u64 > MAX_SETTINGS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Settings too large",
            ));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(data.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookkeeping::save_paths::SavePaths;
    #[test]
    fn portable_profiles_preserve_colors_and_invalid_files() -> io::Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("отдельный профиль");
        let p = root.join("proxy.ron");
        let paths = SavePaths::new_with_maybe_override(Some(p.clone()), None);
        assert_eq!(paths.save_state_path, root.join("save_state"));
        let mut settings = Settings::default();
        assert_eq!(settings.app.motion_rate, crate::net::MotionRate::Auto);
        settings.app.motion_rate = crate::net::MotionRate::Hz10;
        settings.app.nickname = Some("Лиса".into());
        settings.audio.global_output_volume = 0.25;
        settings.color.invert_border = true;
        settings.save(&p)?;
        let mut loaded = Settings::load(&p)?;
        assert_eq!(loaded.app.motion_rate, crate::net::MotionRate::Hz10);
        assert_eq!(loaded.app.nickname.as_deref(), Some("Лиса"));
        assert!(loaded.color.invert_border);
        assert_eq!(loaded.audio.global_output_volume, 0.25);
        loaded.app.times_started = 101;
        loaded.save(&p)?;
        assert_eq!(Settings::load(&p)?.app.times_started, 101);
        fs::write(&p, b"(truncated")?;
        assert!(Settings::load(&p).is_err());
        assert!(loaded.save(&p).is_err());
        assert_eq!(fs::read(&p)?, b"(truncated");
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn refuse_profile_symlinks() -> io::Result<()> {
        let d = tempfile::tempdir()?;
        let target = d.path().join("keep");
        fs::write(&target, b"unrelated")?;
        let link = d.path().join("proxy.ron");
        std::os::unix::fs::symlink(&target, &link)?;
        assert!(Settings::default().save(&link).is_err());
        assert_eq!(fs::read(&target)?, b"unrelated");
        Ok(())
    }
}
