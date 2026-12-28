//! Only the download thread does filesystem and HTTP work. Activation happens
//! on a later startup, after both Noita and the previous proxy have exited.
use super::{
    github::{Client, bounded},
    index::Index,
    stage::Plan,
};
use crate::release_manifest::{ARCH, ROOT, Release, available, directory, publish_pointer};
use eyre::{Result, ensure, eyre};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Progress {
    pub cancel: AtomicBool,
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub components: AtomicU64,
    pub metadata: AtomicU64,
    pub planned: AtomicBool,
    #[cfg(test)]
    pub isolated: bool,
}

impl Progress {
    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancel.load(Relaxed), "Download cancelled");
        Ok(())
    }
    pub fn idle(&self) -> Result<()> {
        self.check()?;
        #[cfg(test)]
        if self.isolated {
            return Ok(());
        }
        let names = crate::processes::processes()?;
        ensure!(
            !names.iter().any(|name| crate::processes::game(name)),
            "Noita is running"
        );
        Ok(())
    }
    pub fn reader<R: Read>(&self, inner: R) -> impl Read + '_
    where
        R: 'static,
    {
        IdleReader {
            inner,
            progress: self,
            checked: Instant::now(),
        }
    }
}

struct IdleReader<'a, R> {
    inner: R,
    progress: &'a Progress,
    checked: Instant,
}
impl<R: Read> Read for IdleReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.checked.elapsed() >= Duration::from_secs(1) {
            self.progress
                .idle()
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            self.checked = Instant::now();
        }
        self.progress
            .check()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        self.inner.read(buf)
    }
}

pub(super) fn latest(preview: bool, progress: &Progress) -> Result<Option<Release>> {
    Client::new().latest(preview, progress)
}

pub(super) fn download(
    home: &Path,
    release: &Release,
    progress: &Progress,
    full: bool,
) -> Result<()> {
    ensure!(
        Release::parse(&release.signed)? == *release && release.newer(),
        "Invalid or old offer"
    );
    transfer(&Client::new(), home, release, progress, full)
}

fn subfolder(path: &Path) -> Result<()> {
    if !available(path)? {
        fs::create_dir(path)?;
    }
    directory(path)
}

pub(super) fn transfer(
    client: &Client,
    home: &Path,
    release: &Release,
    progress: &Progress,
    full: bool,
) -> Result<()> {
    progress.idle()?;
    ensure!(
        home.is_absolute() && home.ends_with(ROOT),
        "Invalid updates folder"
    );
    let bootstrap = home
        .parent()
        .ok_or_else(|| eyre!("Missing launcher folder"))?;
    directory(bootstrap)?;
    subfolder(home)?;
    // No two retries may race, even if a dialog closed before HTTP stopped.
    let lock = home.join("download.lock");
    if available(&lock)? {
        ensure!(fs::symlink_metadata(&lock)?.is_file(), "Unsafe lock");
    }
    let lock = File::options()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock)?;
    lock.try_lock()
        .map_err(|_| eyre!("Another download is in progress"))?;
    let (active, pending) = (
        Release::read(&home.join("active"))?,
        Release::read(&home.join("pending"))?,
    );
    if let Some(selected) = &active {
        ensure!(
            release.order() > selected.order(),
            "Active release is newer"
        );
    }
    if let Some(selected) = &pending {
        ensure!(
            release.order() > selected.order(),
            "Prepared release is newer"
        );
    }
    let base = active.map_or_else(|| bootstrap.to_owned(), |r| home.join(r.folder()));
    directory(&base)?;
    let cache = home.join("downloads");
    subfolder(&cache)?;
    let plan = if full {
        Plan::all(&cache, release)?
    } else {
        let response =
            client.asset(&release.tag(), &format!("index-{ARCH}.txt"), None, progress)?;
        let bytes = bounded(response, release.index_size, progress)?;
        let index = Index::parse(&bytes, release)?;
        Plan::compare(&base, &cache, index, progress)?
    };
    let staging = tempfile::Builder::new()
        .prefix("staging-")
        .tempdir_in(home)?;
    plan.run(client, release, &base, staging.path(), progress)?;
    progress.idle()?;
    let dest = home.join(release.folder());
    if available(&dest)? {
        directory(&dest)?;
        for name in ["active", "pending", "previous"] {
            if let Some(r) = Release::read(&home.join(name))? {
                ensure!(r.folder() != release.folder(), "Version already selected");
            }
        }
        // A cancelled or rolled back install can have an inactive copy here.
        // Quarantine it, even if it is corrupt. Never delete untracked files.
        let prior = tempfile::Builder::new()
            .prefix("inactive-")
            .tempdir_in(home)?
            .keep();
        let old = prior.join(release.folder());
        fs::rename(&dest, &old)?;
        if let Err(e) = fs::rename(staging.path(), &dest) {
            fs::rename(old, &dest)?;
            return Err(e.into());
        }
    } else {
        fs::rename(staging.path(), &dest)?;
    }
    progress.idle()?;
    publish_pointer(home, "pending", &release.signed)?;
    plan.clean();
    Ok(())
}
