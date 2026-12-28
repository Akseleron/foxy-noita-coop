//! Validate an unpacked, single-platform distribution before looking for a game.
//! SHA256SUMS detects damaged archives. It is not a signature from a publisher.
use eyre::{Result, WrapErr, ensure, eyre};
use ring::digest::{Context, SHA256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

const MOD: &str = "Noita/mods/quant.ew/";
const EMBEDDED: &str = include_str!("../../../Noita/mods/quant.ew/FOXY-INTEGRITY.sha256");
const MANIFEST: &str = "FOXY-INTEGRITY.sha256";
const MAX_FILE: u64 = 128 * 1024 * 1024;
type Entries = BTreeMap<String, String>;

#[cfg(windows)]
pub const PLATFORM: &str = "Windows-x64";
#[cfg(not(windows))]
pub const PLATFORM: &str = "Linux-x86_64";
#[cfg(windows)]
pub const PROXY: &str = "noita_proxy.exe";
#[cfg(not(windows))]
pub const PROXY: &str = "noita_proxy.x86_64";

#[cfg(windows)]
const REQUIRED: &[&str] = &[
    "START-WINDOWS.exe",
    "Windows-x64/noita_proxy.exe",
    "DEPENDENCIES.sha256",
];
#[cfg(not(windows))]
const REQUIRED: &[&str] = &[
    "START-LINUX.sh",
    "START-LINUX.desktop",
    "Linux-x86_64/foxy-start",
    "Linux-x86_64/noita_proxy.x86_64",
    "Linux-x86_64/launch-noita.sh",
    "DEPENDENCIES.sha256",
];

pub fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}

pub fn directory(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)
        .wrap_err_with(|| format!("Missing folder {}", path.display()))?;
    ensure!(
        m.is_dir() && !linked(&m),
        "Not a plain folder: {}",
        path.display()
    );
    Ok(())
}

pub fn regular(path: &Path) -> Result<()> {
    let m =
        fs::symlink_metadata(path).wrap_err_with(|| format!("Missing file {}", path.display()))?;
    ensure!(
        m.is_file() && !linked(&m),
        "Not a plain file: {}",
        path.display()
    );
    Ok(())
}

pub fn digest(path: &Path) -> Result<String> {
    regular(path)?;
    let mut ctx = Context::new(&SHA256);
    let mut file = File::open(path)?;
    let mut total = 0;
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= MAX_FILE, "Oversized payload at {}", path.display());
        ctx.update(&buf[..n]);
    }
    Ok(ctx
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn parse<'a>(lines: impl Iterator<Item = &'a str>) -> Result<Entries> {
    let mut seen = HashSet::new();
    let mut entries = Entries::new();
    for line in lines {
        let (sha, name) = line
            .split_once("  ")
            .ok_or_else(|| eyre!("Malformed SHA256SUMS"))?;
        ensure!(
            sha.len() == 64
                && sha
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "Bad digest"
        );
        ensure!(
            !name.is_empty()
                && name.len() <= 360
                && !name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                && !name.chars().any(char::is_control)
                && name
                    .split('/')
                    .all(|c| !c.is_empty() && c.trim() == c && !c.ends_with('.'))
                && Path::new(name)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
                && seen.insert(name.to_lowercase()),
            "Unsafe or duplicate path in manifest: {name}"
        );
        entries.insert(name.to_owned(), sha.to_owned());
        ensure!(entries.len() <= 4096, "Too many files");
    }
    ensure!(!entries.is_empty(), "Empty release manifest");
    Ok(entries)
}

fn check_file(root: &Path, rel: &str, hash: &str) -> Result<()> {
    let mut p = root.to_owned();
    for c in Path::new(rel).parent().unwrap().components() {
        p.push(c);
        directory(&p)?;
    }
    ensure!(digest(&root.join(rel))? == hash, "Checksum mismatch: {rel}");
    Ok(())
}

fn inspect(root: &Path, dir: &Path, known: &Entries, depth: u32) -> Result<()> {
    ensure!(depth <= 32, "Too many subfolders");
    directory(dir)?;
    for item in fs::read_dir(dir)? {
        let path = item?.path();
        let m = fs::symlink_metadata(&path)?;
        ensure!(!linked(&m), "Link in bundle: {}", path.display());
        if m.is_dir() {
            inspect(root, &path, known, depth + 1)?;
        } else {
            let name = path
                .strip_prefix(root)?
                .to_str()
                .ok_or_else(|| eyre!("Non-UTF8 file"))?
                .replace('\\', "/");
            ensure!(
                m.is_file() && known.contains_key(&name),
                "Unexpected file in mod: {name}"
            );
        }
    }
    Ok(())
}

pub struct Bundle {
    pub root: PathBuf,
    pub source: PathBuf,
    pub files: Entries,
    pub imports: BTreeMap<String, PathBuf>,
}
impl Bundle {
    pub fn load(root: PathBuf) -> Result<Self> {
        Self::checked(root, None)
    }

    pub fn checked(
        root: PathBuf,
        signed: Option<&crate::release_manifest::Release>,
    ) -> Result<Self> {
        directory(&root)?;
        let manifest = root.join("SHA256SUMS");
        regular(&manifest)?;
        ensure!(
            manifest.metadata()?.len() < 1024 * 1024,
            "Oversized manifest"
        );
        if let Some(release) = signed {
            ensure!(
                digest(&manifest)? == release.manifest_sha,
                "Signed release manifest differs"
            );
        }
        let text = fs::read_to_string(manifest)?;
        let entries = parse(text.lines())?;
        let identity = crate::release_manifest::Identity::read(&root)?;
        ensure!(
            entries.contains_key(crate::release_manifest::STAMP) == identity.is_some(),
            "Build record missing from inventory"
        );
        if let Some(release) = signed {
            ensure!(
                identity
                    .as_ref()
                    .is_some_and(|id| id.order() == release.order()),
                "Signed build and release catalogue disagree"
            );
        }
        for key in REQUIRED {
            ensure!(entries.contains_key(*key), "Missing required entry: {key}");
        }
        let mut files = Entries::new();
        for (rel, hash) in &entries {
            check_file(&root, rel, hash)?;
            if let Some(name) = rel.strip_prefix(MOD) {
                files.insert(name.into(), hash.clone());
            }
        }
        // This revision uses one immutable externally supplied runtime set.
        // The signed and unsigned routes both check the table against the
        // launcher. No release may send arbitrary local paths to the importer.
        ensure!(
            fs::read(root.join("DEPENDENCIES.sha256"))?
                == include_bytes!("../../update/dependencies.sha256").as_slice(),
            "Unexpected runtime pins"
        );
        let (expected, library) = crate::runtime::library();
        ensure!(
            !entries.contains_key(library),
            "Bundled third-party runtime"
        );
        let lib = root.join(library);
        if fs::symlink_metadata(&lib).is_ok() {
            check_file(&root, library, expected)?;
        }
        let source = root.join("Noita/mods/quant.ew");
        directory(&source)?;
        if signed.is_some() {
            let mut allow = entries.clone();
            for name in ["ew_log.txt", "ew_log_old.txt"] {
                allow.insert(format!("{PLATFORM}/{name}"), String::new());
            }
            allow.insert("SHA256SUMS".to_string(), String::new());
            allow.insert(library.to_string(), expected.to_string());
            inspect(&root, &root, &allow, 0)?;
        }
        let embedded = if identity.is_some() {
            let index = source.join(MANIFEST);
            ensure!(
                fs::metadata(&index)?.len() < 1024 * 1024,
                "Oversized mod index"
            );
            let index = fs::read_to_string(index)?;
            ensure!(
                index.lines().next() == EMBEDDED.lines().next(),
                "Unknown integrity format"
            );
            parse(index.lines().skip(1))?
        } else {
            parse(EMBEDDED.lines().skip(1))?
        };
        inspect(&source, &source, &files, 0)?;
        for (rel, want) in crate::runtime::dependencies() {
            ensure!(
                files.insert(rel.to_owned(), want.to_owned()).is_none(),
                "Unexpected external file in bundle: {rel}"
            );
        }
        ensure!(
            files.len() == embedded.len() + 1
                && files.contains_key(MANIFEST)
                && embedded
                    .iter()
                    .all(|(name, hash)| files.get(name) == Some(hash)),
            "Wrong version of quant.ew"
        );
        ensure!(
            identity.is_some() || fs::read(source.join(MANIFEST))? == EMBEDDED.as_bytes(),
            "Wrong mod manifest"
        );
        Ok(Self {
            root,
            source,
            files,
            imports: BTreeMap::new(),
        })
    }

    pub fn check_mod(&self, dir: &Path) -> Result<()> {
        directory(dir)?;
        for (rel, hash) in &self.files {
            check_file(dir, rel, hash)?;
        }
        Ok(())
    }

    pub fn platform_dir(&self) -> PathBuf {
        self.root.join(PLATFORM)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_names_are_portable_and_relative() {
        let sha = "a".repeat(64);
        for bad in [
            "",
            "../out",
            "../x/../y",
            "a//b",
            "a/./b",
            "/a",
            "\\\\.\\a",
            "f:stream",
            "a\\b",
            "foo/",
            "a. ",
            "a.",
            "x\nb",
            "foo\0x",
            "C:/file",
            "x/ .a",
        ] {
            assert!(
                parse([format!("{sha}  {bad}").as_str()].into_iter()).is_err(),
                "{bad:?}"
            );
        }
        assert!(parse(format!("{sha}  a\n{sha}  A").lines()).is_err());
        assert!(parse(format!("{sha}  папка с пробелами/file.txt").lines()).is_ok());
        assert!(
            parse(EMBEDDED.lines().skip(1))
                .unwrap()
                .contains_key("ewext.dll")
        );
    }
}
