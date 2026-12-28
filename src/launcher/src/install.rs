//! Install only quant.ew. The previous directory is renamed whole and kept
//! outside Noita's mod search path. All renames stay on the game volume.
use crate::bundle::{Bundle, directory, regular};
use eyre::{Result, WrapErr, ensure};
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use tempfile::Builder;

pub const BACKUPS: &str = ".foxy-ew-backups";

pub fn make_directory(dir: &Path) -> Result<()> {
    match fs::create_dir(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    directory(dir)
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn validate(game: &Path) -> Result<()> {
    directory(game)?;
    regular(&game.join("noita.exe"))?;
    directory(&game.join("data"))?;
    regular(&game.join("data/data.wak"))?;
    let mods = game.join("mods");
    if exists(&mods)? {
        directory(&mods)?;
    }
    if exists(&mods.join("quant.ew"))? {
        directory(&mods.join("quant.ew"))?;
    }
    Ok(())
}

pub fn lock(game: &Path) -> Result<File> {
    validate(game)?;
    let backups = game.join(BACKUPS);
    make_directory(&backups)?;
    let path = backups.join("installer.lock");
    if exists(&path)? {
        regular(&path)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .wrap_err("Another Foxy Noita Co-op launcher is running")?;
    Ok(file)
}

#[derive(Debug)]
pub enum Outcome {
    Unchanged,
    Installed(Option<PathBuf>),
}

#[cfg(test)]
pub fn apply(bundle: &Bundle, game: &Path, closed: impl Fn() -> Result<()>) -> Result<Outcome> {
    apply_checked(bundle, game, closed, |_| Ok(()))
}

#[cfg(test)]
fn apply_checked(
    bundle: &Bundle,
    game: &Path,
    closed: impl Fn() -> Result<()>,
    after_move: impl FnOnce(&Path) -> Result<()>,
) -> Result<Outcome> {
    transact(bundle, game, closed, after_move, || Ok(()))
}

pub fn activate(
    bundle: &Bundle,
    game: &Path,
    closed: impl Fn() -> Result<()>,
    commit: impl FnOnce() -> Result<()>,
) -> Result<Outcome> {
    transact(bundle, game, closed, |_| Ok(()), commit)
}

fn transact(
    bundle: &Bundle,
    game: &Path,
    closed: impl Fn() -> Result<()>,
    after_move: impl FnOnce(&Path) -> Result<()>,
    commit: impl FnOnce() -> Result<()>,
) -> Result<Outcome> {
    validate(game)?;
    let mods = game.join("mods");
    let dest = mods.join("quant.ew");
    let base = game.join(BACKUPS);
    directory(&base)?;
    let root = bundle.root.canonicalize()?;
    let actual = game.canonicalize()?;
    ensure!(
        !actual.starts_with(&root) && !root.starts_with(&actual),
        "Unpack Foxy Noita Co-op in a separate folder outside Noita"
    );
    closed()?;
    if bundle.check_mod(&dest).is_ok() {
        closed()?;
        commit()?;
        return Ok(Outcome::Unchanged);
    }
    let stage = Builder::new().prefix(".foxy-ew-stage-").tempdir_in(game)?;
    let payload = stage.path().join("quant.ew");
    fs::create_dir(&payload)?;
    for rel in bundle.files.keys() {
        let path = payload.join(rel);
        fs::create_dir_all(path.parent().unwrap())?;
        let source = bundle
            .imports
            .get(rel)
            .cloned()
            .unwrap_or_else(|| bundle.source.join(rel));
        regular(&source)?;
        fs::copy(&source, &path).wrap_err_with(|| format!("Could not stage {rel}"))?;
    }
    bundle
        .check_mod(&payload)
        .wrap_err("Staged copy failed verification")?;
    closed()?;
    validate(game)?;
    make_directory(&mods)?;
    directory(&base)?;
    let old = if exists(&dest)? {
        directory(&dest)?;
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        let backup = Builder::new()
            .prefix(&format!("{time}-"))
            .tempdir_in(&base)?;
        // Persist the backup parent *before* moving any user's files into it.
        let prior = backup.keep().join("quant.ew");
        fs::rename(&dest, &prior).wrap_err("Could not move the old mod to the backup")?;
        Some(prior)
    } else {
        None
    };

    let mut moved = false;
    let try_install = (|| -> Result<()> {
        ensure!(
            !exists(&dest)?,
            "A different installer created the mod directory"
        );
        fs::rename(&payload, &dest)?;
        moved = true;
        after_move(&dest)?;
        bundle
            .check_mod(&dest)
            .wrap_err("Installed copy failed verification")?;
        closed()?;
        commit()
    })();
    if let Err(failure) = try_install {
        let recover = (|| -> Result<()> {
            if moved {
                // Quarantine an incomplete copy outside the mod search path.
                // This copy may include concurrent changes; never remove it.
                let saved = Builder::new().prefix("failed-").tempdir_in(&base)?.keep();
                fs::rename(&dest, saved.join("quant.ew"))?;
            }
            if let Some(prior) = old.as_ref() {
                ensure!(!exists(&dest)?, "A different writer owns the destination");
                fs::rename(prior, &dest)?;
            }
            Ok(())
        })();
        recover.wrap_err_with(|| {
            format!(
                "{failure:#}. Restore the backup manually from {}",
                base.display()
            )
        })?;
        return Err(failure.wrap_err("Installation rolled back"));
    }
    Ok(Outcome::Installed(old))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle::digest;
    use eyre::eyre;
    fn setup() -> Result<(tempfile::TempDir, Bundle, PathBuf)> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("archive");
        let game = dir.path().join("игра с пробелами");
        let source = root.join("Noita/mods/quant.ew");
        fs::create_dir_all(&source)?;
        fs::write(source.join("init.lua"), b"new")?;
        let files = [("init.lua".to_owned(), digest(&source.join("init.lua"))?)].into();
        fs::create_dir_all(game.join("data"))?;
        fs::create_dir_all(game.join("mods/quant.ew"))?;
        fs::write(game.join("noita.exe"), b"fixture")?;
        fs::write(game.join("data/data.wak"), b"fixture")?;
        fs::write(game.join("mods/quant.ew/init.lua"), b"old")?;
        fs::write(game.join("mods/other"), b"remain")?;
        Ok((
            dir,
            Bundle {
                root,
                source,
                files,
                imports: Default::default(),
            },
            game,
        ))
    }
    #[test]
    fn backup_and_repeat_keep_all_user_files() -> Result<()> {
        let (_d, bundle, game) = setup()?;
        let _lock = lock(&game)?;
        assert!(lock(&game).is_err());
        let Outcome::Installed(Some(old)) = apply(&bundle, &game, || Ok(()))? else {
            panic!("no backup")
        };
        assert_eq!(fs::read(old.join("init.lua"))?, b"old");
        assert_eq!(fs::read(game.join("mods/quant.ew/init.lua"))?, b"new");
        fs::write(game.join("mods/quant.ew/extra"), b"keep")?;
        assert!(matches!(
            apply(&bundle, &game, || Ok(()))?,
            Outcome::Unchanged
        ));
        assert_eq!(fs::read(game.join("mods/quant.ew/extra"))?, b"keep");
        assert_eq!(fs::read(game.join("mods/other"))?, b"remain");
        Ok(())
    }
    #[test]
    fn update_and_rollback_preserve_skin_mod_and_profile_without_importing_cache() -> Result<()> {
        let (temp, mut bundle, game) = setup()?;
        let _lock = lock(&game)?;
        let active = game.join("mods/quant.ew");
        let profile = bundle.platform_dir().join("profile");
        let save = temp.path().join("Nolla_Games_Noita");
        let personal = [
            game.join("mods/my_skin/files/player.png"),
            game.join("mods/my_skin/files/player.xml"),
            profile.join("proxy.ron"),
            profile.join("save_state/foxy_host_v1.bin"),
            save.join("save00/mod_config.xml"),
            save.join("save_shared/config.xml"),
        ];
        let prior = [
            "files/system/player/tmp/foxy_skin_0000000000000001_1_1.png",
            "data/generated/sprite_uv_maps/mods.quant.ew.files.system.player.tmp.0000000000000001.png",
            "personal.skin",
            "extra.dll",
        ];
        for (i, path) in personal.iter().enumerate() {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, format!("personal {i}"))?;
        }
        for rel in prior {
            let path = active.join(rel);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, rel)?;
        }
        // settings.lua is the mod's code, not the player's saved preferences.
        fs::write(active.join("settings.lua"), b"old script")?;
        fs::write(bundle.source.join("settings.lua"), b"new script")?;
        bundle.files.insert(
            "settings.lua".into(),
            digest(&bundle.source.join("settings.lua"))?,
        );
        // Only a declared, verified dependency may come from the old installation.
        let sprite = "files/system/player/unmodified.png";
        fs::write(active.join(sprite), b"base")?;
        bundle
            .files
            .insert(sprite.into(), digest(&active.join(sprite))?);
        bundle.imports.insert(sprite.into(), active.join(sprite));
        let failure =
            apply_checked(&bundle, &game, || Ok(()), |_| Err(eyre!("abort"))).unwrap_err();
        assert!(failure.to_string().contains("rolled back"));
        for rel in prior {
            assert_eq!(fs::read_to_string(active.join(rel))?, rel);
        }
        let Outcome::Installed(Some(old)) = apply(&bundle, &game, || Ok(()))? else {
            panic!("missing whole-directory backup");
        };
        assert_eq!(fs::read(active.join(sprite))?, b"base");
        assert_eq!(fs::read(old.join("settings.lua"))?, b"old script");
        assert_eq!(fs::read(active.join("settings.lua"))?, b"new script");
        for rel in prior {
            assert_eq!(fs::read_to_string(old.join(rel))?, rel);
            assert!(!active.join(rel).exists());
        }
        for (i, path) in personal.iter().enumerate() {
            assert_eq!(fs::read_to_string(path)?, format!("personal {i}"));
        }
        Ok(())
    }

    #[test]
    fn pointer_failure_rolls_the_entire_mod_back() -> Result<()> {
        let (_temp, bundle, game) = setup()?;
        let _lock = lock(&game)?;
        let old = game.join("mods/quant.ew/init.lua");
        let before = fs::read(&old)?;
        let result = activate(
            &bundle,
            &game,
            || Ok(()),
            || {
                assert_eq!(fs::read(&old)?, b"new");
                Err(eyre!("injected pointer failure"))
            },
        );
        assert!(result.unwrap_err().to_string().contains("rolled back"));
        assert_eq!(fs::read(old)?, before);
        Ok(())
    }

    #[test]
    fn fail_before_or_after_switch_and_restore_exactly() -> Result<()> {
        let (_d, bundle, game) = setup()?;
        let _lock = lock(&game)?;
        let init = game.join("mods/quant.ew/init.lua");
        let times = std::cell::Cell::new(0);
        assert!(
            apply(&bundle, &game, || {
                times.set(times.get() + 1);
                if times.get() == 2 {
                    return Err(eyre!("game opened during staging"));
                }
                Ok(())
            })
            .is_err()
        );
        assert_eq!(times.get(), 2);
        assert_eq!(fs::read(&init)?, b"old");
        assert!(
            apply_checked(
                &bundle,
                &game,
                || Ok(()),
                |dest| {
                    fs::write(dest.join("init.lua"), b"corrupt")?;
                    Ok(())
                }
            )
            .unwrap_err()
            .to_string()
            .contains("rolled back")
        );
        assert_eq!(fs::read(&init)?, b"old");
        fs::write(bundle.source.join("init.lua"), b"corrupted package")?;
        assert!(apply(&bundle, &game, || Ok(())).is_err());
        assert_eq!(fs::read(init)?, b"old");
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn refuse_links_before_any_move() -> Result<()> {
        use std::os::unix::fs::symlink;
        let (_d, bundle, game) = setup()?;
        let dir = game.join("mods/quant.ew");
        fs::rename(&dir, game.join("original"))?;
        symlink(game.join("original"), &dir)?;
        assert!(lock(&game).is_err());
        assert!(!game.join(BACKUPS).exists());
        fs::remove_file(dir)?;
        symlink(&bundle.root, game.join(BACKUPS))?;
        assert!(lock(&game).is_err());
        assert!(!bundle.root.join("installer.lock").exists());
        Ok(())
    }
}
