//! Authenticated byte cache. Never append through a link. A partial response
//! is reusable only with a strong ETag and an exact Content-Range. SHA-256
//! over the entire asset remains mandatory even when the server supports Range.
use super::{
    fetch::Progress,
    github::Client,
    index::{Asset, hash},
};
use crate::release_manifest::{Release, available, directory, plain};
use eyre::{Result, ensure, eyre};
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

fn strong(tag: &str) -> bool {
    (3..=256).contains(&tag.len())
        && tag.starts_with('"')
        && tag.ends_with('"')
        && tag[1..tag.len() - 1]
            .bytes()
            .all(|c| c.is_ascii_graphic() && c != b'"')
}

fn regular(path: &Path) -> Result<Option<u64>> {
    if !available(path)? {
        return Ok(None);
    }
    let m = fs::symlink_metadata(path)?;
    ensure!(m.is_file() && plain(&m), "Invalid download cache entry");
    Ok(Some(m.len()))
}
fn discard(path: &Path) -> Result<()> {
    if regular(path)?.is_some() {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub(super) struct Cache {
    data: PathBuf,
    stamp: PathBuf,
    pub asset: Asset,
    resume: Option<(u64, String)>,
    pub left: u64,
}

impl Cache {
    pub fn inspect(root: &Path, asset: Asset) -> Result<Self> {
        directory(root)?;
        let data = root.join(format!("{}.part", asset.sha));
        let stamp = root.join(format!("{}.etag", asset.sha));
        let mut left = asset.size;
        let mut resume = None;
        if let Some(len) = regular(&data)? {
            if len == asset.size && hash(File::open(&data)?)? == asset.sha {
                left = 0;
            } else if len > 0 && len < asset.size && regular(&stamp)?.is_some_and(|s| s <= 256) {
                let mut raw = Vec::new();
                File::open(&stamp)?.take(257).read_to_end(&mut raw)?;
                // A stale or corrupted validator costs only this part. Never
                // require the user to clear the entire download directory.
                if let Ok(tag) = String::from_utf8(raw)
                    && strong(&tag)
                {
                    left -= len;
                    resume = Some((len, tag));
                }
            }
        }
        Ok(Self {
            data,
            stamp,
            asset,
            resume,
            left,
        })
    }

    fn remove(&self) -> Result<()> {
        discard(&self.data)?;
        discard(&self.stamp)
    }

    pub fn cleanup(&self) {
        if let Err(e) = self.remove() {
            tracing::warn!("Could not clear previous download: {e}");
        }
    }

    fn matching(&self, r: &ureq::Response, offset: u64, tag: &str) -> bool {
        r.status() == 206
            && r.all("ETag") == [tag]
            && r.all("Content-Range")
                == [format!(
                    "bytes {offset}-{}/{}",
                    self.asset.size - 1,
                    self.asset.size
                )]
    }

    pub fn fetch(&self, client: &Client, release: &Release, progress: &Progress) -> Result<File> {
        progress.idle()?;
        let mut attempt = self.resume.as_ref();
        while self.left != 0 {
            let at = attempt.map_or(0, |(offset, _)| *offset);
            let r = client.asset(
                &release.tag(),
                &self.asset.name,
                attempt.map(|(at, s)| (*at, s.as_str())),
                progress,
            )?;
            let mut used = at;
            if let Some((_, tag)) = attempt {
                if !self.matching(&r, at, tag) {
                    // Range ignored, ETag changed, or stale cursor. Only restart this file.
                    progress.total.fetch_add(at, Relaxed);
                    self.remove()?;
                    attempt = None;
                    if r.status() == 206 || r.status() == 416 {
                        continue;
                    }
                    used = 0;
                }
            }
            ensure!(
                (used == 0 && r.status() == 200 && r.header("Content-Range").is_none())
                    || (used != 0 && r.status() == 206),
                "Unexpected component response"
            );
            let mut lengths = r.all("Content-Length").into_iter();
            if let Some(raw) = lengths.next() {
                ensure!(
                    raw.parse::<u64>()? == self.asset.size - used && lengths.next().is_none(),
                    "Wrong component length"
                );
            }
            let root = self.data.parent().unwrap();
            let mut fresh = tempfile::NamedTempFile::new_in(root)?;
            if used != 0 {
                let mut source = File::open(&self.data)?.take(used + 1);
                ensure!(
                    std::io::copy(&mut source, &mut fresh)? == used,
                    "Changed partial download"
                );
            }
            // Invalidate the ETag first. A crash here must never associate a new
            // ETag with an old partial. Do not truncate or append to old inodes.
            discard(&self.stamp)?;
            let mut out = fresh.persist(&self.data).map_err(|e| e.error)?;
            if let [tag] = r.all("ETag").as_slice()
                && strong(tag)
            {
                let mut tmp = tempfile::NamedTempFile::new_in(root)?;
                tmp.write_all(tag.as_bytes())?;
                tmp.persist(&self.stamp).map_err(|e| e.error)?;
            }
            let mut input = progress.reader(r.into_reader());
            let mut buf = [0; 65536];
            let mut written = used;
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                progress.done.fetch_add(n as u64, Relaxed);
                written += n as u64;
                if written > self.asset.size {
                    drop(out);
                    self.remove()?;
                    return Err(eyre!("Oversized download"));
                }
                out.write_all(&buf[..n])?;
            }
            out.sync_all()?;
            drop(out);
            ensure!(written == self.asset.size, "Short download");
            if hash(BufReader::new(File::open(&self.data)?))? == self.asset.sha {
                break;
            }
            self.remove()?;
            if used == 0 {
                return Err(eyre!("Component SHA-256 mismatch"));
            }
            // A corrupted local prefix must not make every retry fail.
            progress.total.fetch_add(self.asset.size, Relaxed);
            attempt = None;
        }
        progress.idle()?;
        ensure!(
            regular(&self.data)? == Some(self.asset.size),
            "Cached file changed"
        );
        let mut file = File::open(&self.data)?;
        // Recheck the exact handle subsequently used by the decoder.
        ensure!(
            hash(&mut file)? == self.asset.sha,
            "Cache integrity failure"
        );
        std::io::Seek::rewind(&mut file)?;
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_strong_single_header_may_validate_a_prefix() {
        assert!(strong("\"r1\""));
        for bad in [
            "W/\"r1\"",
            "\"a\" \"b\"",
            "\"a\r\nb\"",
            "\"\"",
            "\"a b\"",
            "unquoted",
        ] {
            assert!(!strong(bad));
        }
    }

    #[test]
    fn damaged_etag_starts_only_this_component_over() {
        let dir = tempfile::tempdir().unwrap();
        let asset = Asset::new("x.zip".into(), 4, &hash(&b"good"[..]).unwrap()).unwrap();
        fs::write(dir.path().join(format!("{}.part", asset.sha)), b"go").unwrap();
        let tag = dir.path().join(format!("{}.etag", asset.sha));
        for invalid in [vec![255], vec![65; 257], b"W/\"weak\"".to_vec()] {
            fs::write(&tag, invalid).unwrap();
            let check = Cache::inspect(dir.path(), asset.clone()).unwrap();
            assert!(check.resume.is_none());
            assert_eq!(check.left, 4);
        }
        fs::write(tag, b"\"v1\"").unwrap();
        assert_eq!(Cache::inspect(dir.path(), asset).unwrap().left, 2);
    }

    #[test]
    fn damaged_complete_cache_requires_a_clean_component() {
        let dir = tempfile::tempdir().unwrap();
        let asset = Asset::new("x.zip".into(), 4, &hash(&b"good"[..]).unwrap()).unwrap();
        let path = dir.path().join(format!("{}.part", asset.sha));
        fs::write(&path, b"evil").unwrap();
        assert_eq!(Cache::inspect(dir.path(), asset.clone()).unwrap().left, 4);
        fs::write(&path, b"good").unwrap();
        assert_eq!(Cache::inspect(dir.path(), asset).unwrap().left, 0);
    }
}
