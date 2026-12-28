//! Build a fresh immutable version. Never patch the running proxy or the game
//! directory. Reusing an old file means a verified copy, never a hard link.
use super::cache::Cache;
use super::fetch::Progress;
use super::github::Client;
use super::index::{self, Asset, FileInfo, Files, Index, MAX_FILES, MAX_TOTAL, Pack, hash};
use crate::release_manifest::{ARCH, Release, ZIP_LIMIT, available, directory, plain, valid_hash};
use eyre::{Result, ensure, eyre};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

fn regular(root: &Path, rel: &str) -> Result<Option<(PathBuf, u64)>> {
    ensure!(index::canonical(rel), "Unexpected local path");
    directory(root)?;
    let mut path = root.to_path_buf();
    let mut components = rel.split('/').peekable();
    while let Some(c) = components.next() {
        path.push(c);
        if !available(&path)? {
            return Ok(None);
        }
        let m = fs::symlink_metadata(&path)?;
        if components.peek().is_none() {
            ensure!(m.is_file() && plain(&m), "Not a regular managed file");
            return Ok(Some((path, m.len())));
        }
        directory(&path)?;
    }
    return Err(eyre!("Empty local path"));
}

fn verified(root: &Path, rel: &str, target: &FileInfo) -> Result<Option<File>> {
    let Some((path, length)) = regular(root, rel)? else {
        return Ok(None);
    };
    if length != target.size {
        return Ok(None);
    }
    let mut input = File::open(path)?;
    if hash(input.by_ref().take(target.size + 1))? != target.sha {
        return Ok(None);
    }
    input.rewind()?;
    Ok(Some(input))
}

fn at_destination(root: &Path, rel: &str, mut input: impl Read, target: &FileInfo) -> Result<()> {
    ensure!(
        index::canonical(rel) && target.size <= ZIP_LIMIT,
        "Unsafe destination"
    );
    let path = root.join(rel);
    let mut dir = root.to_path_buf();
    for parent in Path::new(rel).parent().unwrap().iter() {
        dir.push(parent);
        if !available(&dir)? {
            fs::create_dir(&dir)?;
        }
        directory(&dir)?;
    }
    let mut out = File::create_new(&path)?;
    let n = std::io::copy(&mut input.by_ref().take(target.size + 1), &mut out)?;
    ensure!(n == target.size, "Unexpected extracted size");
    #[cfg(unix)]
    if matches!(
        rel,
        "START-LINUX.sh"
            | "START-LINUX.desktop"
            | "Linux-x86_64/foxy-start"
            | "Linux-x86_64/noita_proxy.x86_64"
            | "Linux-x86_64/launch-noita.sh"
    ) {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    out.sync_all()?;
    drop(out);
    ensure!(
        verified(root, rel, target)?.is_some(),
        "Extracted file failed SHA-256"
    );
    Ok(())
}

pub(super) fn zip_prefix(release: &Release) -> String {
    let os = ARCH.split('-').next().unwrap();
    format!(
        "{os}-Foxy-Noita-Coop-{}{}",
        release.version,
        if release.test { "-test" } else { "" }
    )
}

fn extract(
    file: File,
    root: &Path,
    prefix: &str,
    expected: &Files,
    progress: &Progress,
) -> Result<()> {
    let mut z = zip::ZipArchive::new(BufReader::new(file))?;
    ensure!(
        z.len() == expected.len()
            && z.len() <= MAX_FILES + 1
            && z.offset() == 0
            && z.comment().is_empty(),
        "Unexpected ZIP inventory"
    );
    let mut seen = BTreeSet::new();
    let mut total = 0;
    for i in 0..z.len() {
        progress.check()?;
        let mut entry = z.by_index(i)?;
        let name = std::str::from_utf8(entry.name_raw())?
            .strip_prefix(prefix)
            .ok_or_else(|| eyre!("Wrong ZIP root"))?
            .to_owned();
        ensure!(
            index::canonical(&name)
                && entry.name() == format!("{prefix}{name}")
                && entry.is_file()
                && !entry.is_symlink()
                && !entry.encrypted()
                && entry
                    .unix_mode()
                    .is_some_and(|mode| mode & 0o170000 == 0o100000)
                && matches!(
                    entry.compression(),
                    zip::CompressionMethod::Deflated | zip::CompressionMethod::Stored
                )
                && seen.insert(name.to_ascii_lowercase()),
            "Unsafe ZIP entry"
        );
        let target = expected
            .get(&name)
            .ok_or_else(|| eyre!("Unknown ZIP entry"))?;
        ensure!(
            entry.size() == target.size && target.size <= ZIP_LIMIT,
            "ZIP entry size mismatch"
        );
        total += target.size;
        ensure!(total <= MAX_TOTAL, "ZIP unpacked size limit");
        at_destination(root, &name, &mut entry, target)?;
    }
    Ok(())
}

// The recovery ZIP also works without a component index. Authenticate the
// inner checksum file before using any entry names from it.
fn full_inventory(file: &mut File, release: &Release, prefix: &str) -> Result<Files> {
    let mut z = zip::ZipArchive::new(BufReader::new(&mut *file))?;
    ensure!(z.len() <= MAX_FILES + 1, "Too many ZIP members");
    let mut raw = Vec::new();
    z.by_name(&format!("{prefix}SHA256SUMS"))?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut raw)?;
    ensure!(
        raw.len() <= 1024 * 1024 && hash(&raw[..])? == release.manifest_sha,
        "Bad full manifest"
    );
    let mut files = Files::new();
    for row in std::str::from_utf8(&raw)?.split_terminator('\n') {
        let (sha, name) = row
            .split_once("  ")
            .ok_or_else(|| eyre!("Bad file record"))?;
        ensure!(
            index::canonical(name) && valid_hash(sha),
            "Unexpected full manifest record"
        );
        let size = z.by_name(&format!("{prefix}{name}"))?.size();
        ensure!(
            files
                .insert(
                    name.into(),
                    FileInfo {
                        sha: sha.into(),
                        size
                    }
                )
                .is_none(),
            "Duplicate ZIP file"
        );
    }
    ensure!(
        index::check_inventory(&files, release)? == raw,
        "Manifest order mismatch"
    );
    files.insert(
        "SHA256SUMS".into(),
        FileInfo {
            size: raw.len() as u64,
            sha: release.manifest_sha.clone(),
        },
    );
    drop(z);
    file.rewind()?;
    Ok(files)
}

pub(super) struct Plan {
    inputs: Vec<Input>,
    sums: Option<Vec<u8>>,
}

enum Input {
    Raw(Cache),
    Reuse(Files),
    Patch(Cache, String, FileInfo, FileInfo),
    Zip(Cache, Files),
}

impl Input {
    fn cached(&self) -> Option<&Cache> {
        match self {
            Self::Raw(c) | Self::Patch(c, ..) | Self::Zip(c, _) => Some(c),
            Self::Reuse(_) => None,
        }
    }
}

fn choose(base: &Path, cache: &Path, pack: Pack, progress: &Progress) -> Result<Input> {
    let mut changed = false;
    for (name, file) in &pack.files {
        progress.check()?;
        if verified(base, name, file)?.is_none() {
            changed = true;
            break;
        }
    }
    if !changed {
        return Ok(Input::Reuse(pack.files));
    }
    let zip = Cache::inspect(cache, pack.asset)?;
    if let Some((old, asset)) = pack.patch {
        let (path, new) = pack.files.first_key_value().unwrap();
        if verified(base, path, &old)?.is_some() {
            let patch = Cache::inspect(cache, asset)?;
            if patch.left < zip.left {
                return Ok(Input::Patch(patch, path.clone(), old, new.clone()));
            }
        }
    }
    Ok(Input::Zip(zip, pack.files))
}

impl Plan {
    pub fn all(cache: &Path, release: &Release) -> Result<Self> {
        let name = zip_prefix(release) + ".zip";
        let full = Cache::inspect(cache, Asset::new(name, release.size, &release.sha)?)?;
        Ok(Self {
            inputs: vec![Input::Raw(full)],
            sums: None,
        })
    }

    pub fn compare(base: &Path, cache: &Path, index: Index, progress: &Progress) -> Result<Self> {
        let inputs = index
            .packs
            .into_values()
            .map(|p| choose(base, cache, p, progress))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            inputs,
            sums: Some(index.sums),
        })
    }

    pub fn run(
        &self,
        client: &Client,
        release: &Release,
        base: &Path,
        root: &Path,
        progress: &Progress,
    ) -> Result<()> {
        progress.total.store(
            self.inputs
                .iter()
                .filter_map(Input::cached)
                .map(|c| c.left)
                .sum(),
            Relaxed,
        );
        progress.components.store(
            self.inputs.iter().filter_map(Input::cached).count() as u64,
            Relaxed,
        );
        progress.planned.store(true, Relaxed);
        for input in &self.inputs {
            progress.idle()?;
            match input {
                Input::Raw(cache) => {
                    let mut file = cache.fetch(client, release, progress)?;
                    let prefix = zip_prefix(release) + "/";
                    let expected = full_inventory(&mut file, release, &prefix)?;
                    extract(file, root, &prefix, &expected, progress)?;
                }
                Input::Reuse(files) => {
                    for (name, target) in files {
                        progress.check()?;
                        let input = verified(base, name, target)?
                            .ok_or_else(|| eyre!("Local file changed"))?;
                        at_destination(root, name, input, target)?;
                    }
                }
                Input::Patch(cache, path, old, new) => {
                    let mut bytes = Vec::new();
                    cache
                        .fetch(client, release, progress)?
                        .take(cache.asset.size + 1)
                        .read_to_end(&mut bytes)?;
                    let mut original = Vec::new();
                    verified(base, path, old)?
                        .ok_or_else(|| eyre!("Patch base changed"))?
                        .take(old.size + 1)
                        .read_to_end(&mut original)?;
                    ensure!(
                        hash(&original[..])? == old.sha && hash(&bytes[..])? == cache.asset.sha,
                        "Patch input changed"
                    );
                    let decoded = super::delta::decode(&original, &bytes, new.size as usize)?;
                    drop((original, bytes));
                    at_destination(root, path, &decoded[..], new)?;
                }
                Input::Zip(cache, files) => {
                    extract(
                        cache.fetch(client, release, progress)?,
                        root,
                        "",
                        files,
                        progress,
                    )?;
                }
            }
        }
        if let Some(sums) = &self.sums {
            at_destination(
                root,
                "SHA256SUMS",
                &sums[..],
                &FileInfo {
                    size: sums.len() as u64,
                    sha: release.manifest_sha.clone(),
                },
            )?;
        }
        progress.idle()
    }

    pub fn clean(&self) {
        for cache in self.inputs.iter().filter_map(Input::cached) {
            cache.cleanup();
        }
    }
}
