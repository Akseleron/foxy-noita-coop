//! SHA-256 integrity of the shipped mod payload. A peer report is an
//! advisory self-check, not an anti-cheat or trusted remote attestation.
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path},
};
pub const MANIFEST: &str = "FOXY-INTEGRITY.sha256";
// Retain the v1 proof tag used in the original golden vectors.
const PROOF_FORMAT_TAG: &str = "4.15";
const MAX_MANIFEST: u64 = 128 * 1024;
const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_TOTAL: u64 = 64 * 1024 * 1024;
// The header and proof prefix identify the old format, not a network release.
const BUNDLED: &[u8] = include_bytes!("../../../Noita/mods/quant.ew/FOXY-INTEGRITY.sha256");

pub fn sha256(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = String::with_capacity(64);
    for b in digest.as_ref() {
        write!(out, "{b:02x}").expect("formatting to a string cannot fail");
    }
    out
}

/// Reject directory links and Windows junctions as well as symlinked files.
pub(crate) fn is_link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if m.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}

/// A second self-consistent manifest from a different fork is not a match.
pub fn matching_bundle(root: &Path) -> bool {
    if let Some(known) = &crate::release_manifest::current().mod_sha {
        verify_inner(root, None).is_ok_and(|hash| &hash == known)
    } else {
        verify_inner(root, Some(BUNDLED)).is_ok()
    }
}
fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn file_bytes(p: &Path, max: u64) -> Result<Vec<u8>, ()> {
    let m = fs::symlink_metadata(p).map_err(|_| ())?;
    if !m.is_file() || is_link(&m) || m.len() > max {
        return Err(());
    }
    let b = fs::read(p).map_err(|_| ())?;
    if b.len() as u64 > max {
        return Err(());
    }
    Ok(b)
}
fn verify_inner(root: &Path, expected: Option<&[u8]>) -> Result<String, ()> {
    let m = fs::symlink_metadata(root).map_err(|_| ())?;
    if !m.is_dir() || is_link(&m) {
        return Err(());
    }
    let raw = file_bytes(&root.join(MANIFEST), MAX_MANIFEST)?;
    if expected.is_some_and(|expected| raw != expected) {
        return Err(());
    }
    let text = std::str::from_utf8(&raw).map_err(|_| ())?;
    let mut lines = text.lines();
    if lines.next() != Some("FOXY-EW-INTEGRITY-v1 4.15") {
        return Err(());
    }
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for line in lines {
        let (digest, name) = line.split_once("  ").ok_or(())?;
        if !hex(digest)
            || name.is_empty()
            || name.len() > 240
            || name.contains('\\')
            || name.contains(':')
            || name == MANIFEST
            || name
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == "..")
        {
            return Err(());
        }
        let p = Path::new(name);
        if p.components().any(|c| !matches!(c, Component::Normal(_))) || !seen.insert(name) {
            return Err(());
        }
        let mut path = root.to_path_buf();
        for c in p.components() {
            path.push(c);
            let m = fs::symlink_metadata(&path).map_err(|_| ())?;
            if is_link(&m) {
                return Err(());
            }
        }
        let bytes = file_bytes(&path, MAX_FILE)?;
        total = total.checked_add(bytes.len() as u64).ok_or(())?;
        if total > MAX_TOTAL || sha256(&bytes) != digest {
            return Err(());
        }
    }
    // Required executable/script inputs, not merely a self-described empty manifest.
    if seen.len() < 250
        || ![
            "init.lua",
            "mod.xml",
            "ewext.dll",
            "NoitaPatcher/noitapatcher.dll",
            "files/system/foxy_version/foxy_version.lua",
        ]
        .iter()
        .all(|p| seen.contains(p))
    {
        return Err(());
    }
    Ok(sha256(&raw))
}
pub fn verify(root: &Path) -> String {
    if !root.join(MANIFEST).exists() {
        return format!("{PROOF_FORMAT_TAG}:missing");
    }
    match verify_inner(root, None) {
        Ok(d) => format!("{PROOF_FORMAT_TAG}:ok:{d}"),
        Err(_) => format!("{PROOF_FORMAT_TAG}:bad"),
    }
}
pub(crate) fn matches_embedded_proof(report: &str) -> bool {
    let expected = crate::release_manifest::current().mod_sha.as_deref();
    report
        == format!(
            "{PROOF_FORMAT_TAG}:ok:{}",
            expected
                .map(str::to_owned)
                .unwrap_or_else(|| sha256(BUNDLED))
        )
}

pub fn valid_proof(s: &str) -> bool {
    if s.len() > 100 {
        return false;
    }
    let Some((v, s)) = s.split_once(':') else {
        return false;
    };
    if v.is_empty()
        || v.len() > 12
        || !v.starts_with(|c: char| c.is_ascii_digit())
        || !v.ends_with(|c: char| c.is_ascii_digit())
        || !v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return false;
    }
    s == "bad" || s == "missing" || s.strip_prefix("ok:").is_some_and(hex)
}
pub fn classify(local: &str, other: Option<&str>) -> &'static str {
    let Some(other) = other else {
        return "unverified";
    };
    if !valid_proof(other) {
        return "unverified";
    }
    if other.ends_with(":bad") {
        return "mismatch";
    }
    if other.ends_with(":missing") {
        return "unverified";
    }
    if !local.contains(":ok:") {
        return "unverified";
    }
    if local == other {
        "verified"
    } else {
        "mismatch"
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vectors() {
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }
    #[test]
    fn manifest_and_peer() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let mut manifest = String::from("FOXY-EW-INTEGRITY-v1 4.15\n");
        for name in [
            "init.lua",
            "mod.xml",
            "ewext.dll",
            "NoitaPatcher/noitapatcher.dll",
            "files/system/foxy_version/foxy_version.lua",
        ]
        .into_iter()
        .map(str::to_owned)
        .chain((0..250).map(|i| format!("fixture/{i}.lua")))
        {
            let p = root.join(&name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"x").unwrap();
            manifest.push_str(&format!("{}  {}\n", sha256(b"x"), name));
        }
        fs::write(root.join(MANIFEST), &manifest).unwrap();
        assert!(!matching_bundle(&root));
        let valid = verify(&root);
        assert!(valid.contains(":ok:"));
        assert_eq!(classify(&valid, Some(&valid)), "verified");
        fs::write(root.join("init.lua"), b"y").unwrap();
        assert!(verify(&root).ends_with(":bad"));
        assert_eq!(classify(&valid, Some(&verify(&root))), "mismatch");
        assert_eq!(classify(&valid, None), "unverified");
        fs::write(
            root.join(MANIFEST),
            &format!("{manifest}{}  ../escape\n", sha256(b"x")),
        )
        .unwrap();
        assert!(verify(&root).ends_with(":bad"));
    }
}
