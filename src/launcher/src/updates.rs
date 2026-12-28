//! The first shortcut remains immutable. It verifies and delegates to a
//! versioned starter. The new starter rechecks the same signed selection.
//! No running EXE is overwritten and the portable profile stays at the root.
use crate::{
    bundle::{Bundle, directory, regular},
    release_manifest::{ROOT, Release, Version, available, current, publish_pointer},
};
use eyre::{Result, eyre};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

#[cfg(windows)]
pub const START: &str = "START-WINDOWS.exe";
#[cfg(not(windows))]
pub const START: &str = "Linux-x86_64/foxy-start";

pub fn bootstrap(dir: &Path) -> Result<(&Path, bool)> {
    directory(dir)?;
    if let Some(home) = dir.parent()
        && home.ends_with(ROOT)
    {
        directory(home)?;
        let base = home.parent().ok_or_else(|| eyre!("Missing bootstrap"))?;
        directory(base)?;
        return Ok((base, true));
    }
    Ok((dir, false))
}

pub fn lock(home: &Path) -> Result<Option<File>> {
    if !available(home)? {
        return Ok(None);
    }
    directory(home)?;
    let path = home.join("download.lock");
    if available(&path)? {
        regular(&path)?;
    }
    let file = File::options()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .map_err(|_| eyre!("An update is still running"))?;
    Ok(Some(file))
}

pub struct Selection {
    pub bundle: Option<Bundle>,
    pub release: Option<Release>,
    pub recovered: bool,
    home: PathBuf,
    promote: bool,
    prior: Option<Release>,
    clear: bool,
}

fn remove(p: &Path) -> Result<()> {
    if available(p)? {
        regular(p)?;
        fs::remove_file(p)?;
    }
    Ok(())
}

fn read(home: &Path, name: &str, recovered: &mut bool) -> Result<Option<Release>> {
    let path = home.join(name);
    if !available(&path)? {
        return Ok(None);
    }
    regular(&path)?;
    match Release::read(&path) {
        Ok(r) => Ok(r),
        Err(_) => {
            *recovered = true;
            eprintln!("Ignoring invalid signed {name} record");
            Ok(None)
        }
    }
}

impl Selection {
    pub fn choose(root: &Path, rollback: bool, child: bool) -> Result<Self> {
        let home = root.join(ROOT);
        let mut s = Self {
            bundle: None,
            release: None,
            recovered: false,
            home,
            promote: false,
            prior: None,
            clear: false,
        };
        if !available(&s.home)? {
            return Ok(s);
        }
        directory(&s.home)?;
        let active_path = s.home.join("active");
        let had_active = available(&active_path)?;
        let live = read(&s.home, "active", &mut s.recovered)?;
        let had_pending = available(&s.home.join("pending"))?;
        let next = read(&s.home, "pending", &mut s.recovered)?.filter(|r| child || r.newer());
        // A delegated starter's own BASE is normally the *target*. Only
        // the immutable first stage compares against its installation floor.
        let floor = if child && current().mod_sha.is_none() {
            (Version([5, 4, 0]), false)
        } else {
            current().order()
        };
        let current = live.as_ref().map_or(floor, |r| r.order().max(floor));
        s.clear = had_pending;
        let cancelling = next.as_ref().is_some_and(|n| n.order() > current);
        if !rollback && let Some(n) = next.filter(|n| n.order() > current) {
            if s.select(n) {
                s.prior = live.filter(|r| r.order() > floor);
                s.promote = true;
                return Ok(s);
            }
        }
        // --rollback cancels unactivated work first. Once activated, choose
        // the last verified version, falling back to the original if absent.
        if (!rollback || cancelling)
            && let Some(r) = live.filter(|r| r.order() > floor)
            && s.select(r)
        {
            return Ok(s);
        }
        if had_active {
            s.promote = true;
            if let Some(r) = read(&s.home, "previous", &mut s.recovered)?
                && r.order() > floor
                && (r.order() < current || current == floor && s.recovered)
            {
                s.select(r);
            }
        }
        Ok(s)
    }

    fn select(&mut self, r: Release) -> bool {
        let path = self.home.join(r.folder());
        match Bundle::checked(path, Some(&r)) {
            Ok(bundle) => {
                self.bundle = Some(bundle);
                self.release = Some(r);
                true
            }
            Err(_) => {
                self.recovered = true;
                eprintln!("Discarding damaged update {}", r.tag());
                false
            }
        }
    }

    pub fn commit(&self) -> Result<()> {
        // Called inside install's rollback boundary, after rechecking the
        // destination. No fallible step follows a successful active switch.
        if self.promote {
            if let Some(previous) = &self.prior {
                publish_pointer(&self.home, "previous", &previous.signed)?;
            } else {
                remove(&self.home.join("previous"))?;
            }
            if let Some(r) = &self.release {
                publish_pointer(&self.home, "active", &r.signed)?;
            } else {
                remove(&self.home.join("active"))?;
            }
        }
        if self.clear {
            // If cleanup fails, the stale equal/lower rank will be ignored
            // on the next launch. The active pointer is already committed.
            if let Err(e) = remove(&self.home.join("pending")) {
                eprintln!("Could not retire the pending marker: {e}");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_pending_keeps_offline_base_without_activating_anything() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join(ROOT);
        fs::create_dir(&dir).unwrap();
        for bad in [
            &b"truncated"[..],
            &include_bytes!("../../update/example.txt")[..],
        ] {
            fs::write(dir.join("pending"), bad).unwrap();
            let select = Selection::choose(base.path(), false, false).unwrap();
            assert!(select.recovered && select.bundle.is_none());
            assert!(dir.join("pending").exists());
            select.commit().unwrap();
            assert!(!dir.join("pending").exists() && !dir.join("active").exists());
        }
        assert_eq!(
            crate::release_manifest::BASE.to_string(),
            env!("CARGO_PKG_VERSION")
        );
    }

    #[test]
    fn starter_in_version_tree_always_returns_to_original_profile() {
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join(ROOT).join("v5.5.0-example");
        fs::create_dir_all(&child).unwrap();
        assert_eq!(bootstrap(&child).unwrap(), (root.path(), true));
        assert_eq!(bootstrap(root.path()).unwrap(), (root.path(), false));
    }

    #[test]
    fn never_install_while_a_download_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let first = lock(dir.path()).unwrap();
        assert!(first.is_some() && lock(dir.path()).is_err());
        drop(first);
        assert!(lock(dir.path()).is_ok());
    }
}
