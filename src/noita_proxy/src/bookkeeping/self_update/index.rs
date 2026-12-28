//! A signed catalogue authenticates this per-platform index. Rebuild the
//! inner manifest from the file records before trusting any asset names.
use crate::release_manifest::{ARCH, INDEX_LIMIT, Release, ZIP_LIMIT, number, valid_hash};
use eyre::{Result, ensure, eyre};
use ring::digest::{Context, SHA256};
use std::collections::{BTreeMap, HashSet};
use std::io::Read;

pub(super) const MAX_FILES: usize = 4096;
pub(super) const MAX_TOTAL: u64 = 384 * 1024 * 1024;
pub(super) const MOD: &str = "Noita/mods/quant.ew/";
#[cfg(windows)]
pub(super) const START: &str = "START-WINDOWS.exe";
#[cfg(not(windows))]
pub(super) const START: &str = "Linux-x86_64/foxy-start";
#[cfg(windows)]
pub(super) const PROXY: &str = "Windows-x64/noita_proxy.exe";
#[cfg(not(windows))]
pub(super) const PROXY: &str = "Linux-x86_64/noita_proxy.x86_64";

#[derive(Clone, Debug)]
pub(super) struct Asset {
    pub name: String,
    pub size: u64,
    pub sha: String,
}

impl Asset {
    pub fn new(name: String, size: u64, sha: &str) -> Result<Self> {
        ensure!(
            size > 0 && size <= ZIP_LIMIT && valid_hash(sha),
            "Bad asset metadata"
        );
        Ok(Self {
            name,
            size,
            sha: sha.into(),
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct FileInfo {
    pub size: u64,
    pub sha: String,
}

pub(super) type Files = BTreeMap<String, FileInfo>;
pub(super) struct Pack {
    pub asset: Asset,
    pub files: Files,
    pub patch: Option<(FileInfo, Asset)>,
}

pub(super) struct Index {
    pub packs: BTreeMap<String, Pack>,
    pub sums: Vec<u8>,
}

pub(super) fn hash(mut reader: impl Read) -> Result<String> {
    let mut ctx = Context::new(&SHA256);
    let mut buf = [0; 65536];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for b in ctx.finish().as_ref() {
        write!(&mut result, "{b:02x}")?
    }
    Ok(result)
}

pub(super) fn canonical(name: &str) -> bool {
    name.len() <= 300
        && name.split('/').count() <= 32
        && name.split('/').all(|c| {
            if c.is_empty()
                || c.len() > 120
                || c.starts_with('.')
                || c.ends_with('.')
                || !c
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            {
                return false;
            }
            let base = c.split('.').next().unwrap().to_ascii_uppercase();
            !matches!(base.as_str(), "CON" | "AUX" | "PRN" | "NUL")
                && !(base.len() == 4
                    && (base.starts_with("COM") || base.starts_with("LPT"))
                    && base.as_bytes()[3].is_ascii_digit())
        })
}

pub(super) fn group(name: &str) -> Result<&'static str> {
    ensure!(canonical(name), "Unsafe release path");
    if name == crate::release_manifest::STAMP {
        return Ok("stamp");
    }
    if name == START {
        return Ok("launcher");
    }
    if name == PROXY {
        return Ok("proxy");
    }
    if name == "Noita/mods/quant.ew/ewext.dll" {
        return Ok("native");
    }
    if let Some(inner) = name.strip_prefix(MOD) {
        ensure!(
            !inner
                .split('/')
                .any(|p| p.eq_ignore_ascii_case("tmp") || p.eq_ignore_ascii_case("profile"))
                && (inner == "files/lib/genhex.py"
                    || inner.rsplit_once('.').is_some_and(|(_, ext)| matches!(
                        ext,
                        "lua" | "xml" | "txt" | "csv" | "md" | "sha256" | "png"
                    ))),
            "Unexpected mod file"
        );
        // Release metadata changes every build. Keep it separate from
        // scripts and artwork so a version bump cannot redownload both.
        if matches!(
            inner,
            "init.lua"
                | "mod.xml"
                | "FOXY-INTEGRITY.sha256"
                | "files/system/foxy_version/foxy_version.lua"
                | "files/system/foxy_version/integrity_bridge.lua"
        ) {
            return Ok("version");
        }
        return Ok(if inner.ends_with(".lua") {
            "scripts"
        } else {
            "mod"
        });
    }
    if name == "NOTICE.txt"
        || name.starts_with("Licenses/")
            && (name.ends_with(".txt")
                || name.ends_with("/LICENSE-MIT")
                || name.ends_with("/LICENSE-APACHE"))
    {
        return Ok("notices");
    }
    if name.ends_with(".md") && !name.contains('/') {
        return Ok("docs");
    }
    if name == "DEPENDENCIES.sha256"
        || cfg!(target_os = "linux")
            && matches!(
                name,
                "START-LINUX.sh" | "START-LINUX.desktop" | "Linux-x86_64/launch-noita.sh"
            )
    {
        return Ok("bootstrap");
    }
    return Err(eyre!("Unexpected platform file"));
}

pub(super) fn check_inventory(files: &Files, release: &Release) -> Result<Vec<u8>> {
    ensure!(
        !files.is_empty() && files.len() <= MAX_FILES,
        "Bad entry count"
    );
    for key in [
        START,
        PROXY,
        "Noita/mods/quant.ew/ewext.dll",
        "Noita/mods/quant.ew/FOXY-INTEGRITY.sha256",
        "Noita/mods/quant.ew/mod.xml",
        "Noita/mods/quant.ew/init.lua",
        "NOTICE.txt",
        "Licenses/THIRD-PARTY.txt",
        "DEPENDENCIES.sha256",
        crate::release_manifest::STAMP,
    ] {
        ensure!(files.contains_key(key), "Required file absent");
    }
    let pins = include_str!("../../../../update/dependencies.sha256");
    ensure!(
        hash(pins.as_bytes())? == files["DEPENDENCIES.sha256"].sha,
        "Incompatible external runtime"
    );
    for line in pins.lines() {
        let (_, external) = line
            .split_once("  ")
            .ok_or_else(|| eyre!("Invalid embedded pin"))?;
        ensure!(!files.contains_key(external), "Bundled external runtime");
    }
    let mut out = String::new();
    let mut seen = HashSet::new();
    let mut total = 0;
    for (name, file) in files {
        group(name)?;
        ensure!(
            file.size <= ZIP_LIMIT
                && valid_hash(&file.sha)
                && seen.insert(name.to_ascii_lowercase()),
            "Unsafe or duplicate file"
        );
        total += file.size;
        ensure!(total <= MAX_TOTAL, "Excessive unpacked size");
        use std::fmt::Write;
        writeln!(&mut out, "{}  {name}", file.sha)?;
    }
    ensure!(
        hash(out.as_bytes())? == release.manifest_sha,
        "Unexpected inner manifest"
    );
    Ok(out.into_bytes())
}

impl Index {
    pub(super) fn parse(raw: &[u8], release: &Release) -> Result<Self> {
        ensure!(
            raw.len() as u64 == release.index_size
                && release.index_size <= INDEX_LIMIT
                && raw.is_ascii()
                && raw.ends_with(b"\n")
                && hash(raw)? == release.index_sha,
            "Damaged component index"
        );
        let mut lines = std::str::from_utf8(raw)?.split_terminator('\n');
        let header = format!(
            "FNC-COMPONENTS-1 {ARCH} {} {}",
            release.version,
            release.channel()
        );
        ensure!(
            lines.next() == Some(&header),
            "Wrong component platform, channel or version"
        );
        let mut packs = BTreeMap::new();
        let mut files = Files::new();
        let mut compressed = 0;
        for line in lines {
            let tokens: Vec<_> = line.split(' ').take(7).collect();
            match tokens.as_slice() {
                ["pack", part, size, sha] => {
                    ensure!(
                        matches!(
                            *part,
                            "launcher"
                                | "proxy"
                                | "native"
                                | "version"
                                | "stamp"
                                | "scripts"
                                | "mod"
                                | "docs"
                                | "bootstrap"
                                | "notices"
                        ),
                        "Unknown component"
                    );
                    let asset = Asset::new(
                        format!("part-{ARCH}-{part}.zip"),
                        number(size, ZIP_LIMIT)?,
                        sha,
                    )?;
                    compressed += asset.size;
                    ensure!(
                        compressed <= MAX_TOTAL
                            && packs
                                .insert(
                                    part.to_string(),
                                    Pack {
                                        asset,
                                        files: Files::new(),
                                        patch: None
                                    }
                                )
                                .is_none(),
                        "Duplicate or oversized component"
                    );
                }
                ["file", part, size, sha, path] => {
                    ensure!(
                        group(path)? == *part && valid_hash(sha),
                        "File assigned to wrong package"
                    );
                    let pack = packs
                        .get_mut(*part)
                        .ok_or_else(|| eyre!("Component missing"))?;
                    let record = FileInfo {
                        size: number(size, ZIP_LIMIT)?,
                        sha: sha.to_string(),
                    };
                    ensure!(
                        files.len() < MAX_FILES
                            && files.insert(path.to_string(), record.clone()).is_none(),
                        "Duplicate file"
                    );
                    pack.files.insert(path.to_string(), record);
                }
                ["delta", part, old_len, old_hash, size, sha] => {
                    ensure!(
                        matches!(*part, "launcher" | "proxy" | "native") && valid_hash(old_hash),
                        "Invalid patch"
                    );
                    let pack = packs
                        .get_mut(*part)
                        .ok_or_else(|| eyre!("Missing patch target"))?;
                    let base = FileInfo {
                        size: number(old_len, ZIP_LIMIT)?,
                        sha: old_hash.to_string(),
                    };
                    let delta = Asset::new(
                        format!("part-{ARCH}-{part}.delta"),
                        number(size, ZIP_LIMIT)?,
                        sha,
                    )?;
                    ensure!(
                        pack.patch.is_none()
                            && base.size > 0
                            && pack.files.len() == 1
                            && delta.size < pack.asset.size,
                        "Invalid patch size or target"
                    );
                    pack.patch = Some((base, delta));
                }
                _ => return Err(eyre!("Unrecognised component record")),
            }
        }
        ensure!(
            packs
                .values()
                .all(|p| !p.files.is_empty() && (p.patch.is_none() || p.files.len() == 1)),
            "Empty or ambiguous component"
        );
        Ok(Self {
            sums: check_inventory(&files, release)?,
            packs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_paths_are_portable_not_user_files() {
        for n in [
            "../x",
            "a/../b",
            "./x",
            "a//b",
            "a/b.",
            "a/b ",
            "a/NuL.x",
            "lpt0",
            "aux",
            "COM1.lua",
            "x:stream",
            "c:\\abc",
            "/absolute",
            "a\\b",
            "\u{0}",
            "..",
            "",
        ] {
            assert!(!canonical(n), "{n}");
        }
        for n in [
            "save/profile",
            "settings.ron",
            "profile/proxy.ron",
            "Windows-x64/steam_api64.dll",
            "Linux-x86_64/libsteam_api.so",
            "Noita/mods/quant.ew/files/system/player/tmp/skin.png",
            "Noita/mods/quant.ew/log.txt.exe",
            "Noita/mods/other/init.lua",
            if cfg!(windows) {
                "Linux-x86_64/noita_proxy.x86_64"
            } else {
                "START-WINDOWS.exe"
            },
        ] {
            assert!(group(n).is_err(), "{n}");
        }
        assert_eq!(
            group("Noita/mods/quant.ew/files/core/net.lua").unwrap(),
            "scripts"
        );
        for name in [
            "mod.xml",
            "init.lua",
            "FOXY-INTEGRITY.sha256",
            "files/system/foxy_version/foxy_version.lua",
            "files/system/foxy_version/integrity_bridge.lua",
        ] {
            assert_eq!(group(&format!("{MOD}{name}")).unwrap(), "version");
        }
        assert_eq!(group(PROXY).unwrap(), "proxy");
    }
}
