//! Signed release catalogue. The same compact message travels over HTTPS and
//! as a host proposal. It contains no executable paths, redirects or URLs.
use eyre::{Result, ensure, eyre};
use ring::signature::{ED25519, UnparsedPublicKey};
use std::io::{Read, Write};
use std::path::Path;
use std::{fmt, fs};

pub const LIMIT: usize = 1024;
pub const INDEX_LIMIT: u64 = 512 * 1024;
pub const ZIP_LIMIT: u64 = 128 * 1024 * 1024;
pub const ROOT: &str = ".foxy-updates";
pub const BASE: Version = Version([5, 4, 0]);
// Unsigned development proxies must advertise the game they actually ship.
// The first supported starter and the signed upgrade floor stay at 5.4.0.
const BASE_GAME: Version = Version([5, 4, 3]);
pub const BASE_TEST: bool = true;
const PUBLISHER: &[u8; 32] = include_bytes!("publisher.pub");

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub const ARCH: &str = "Windows-x64";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub const ARCH: &str = "Linux-x86_64";
#[cfg(not(all(
    any(target_os = "windows", target_os = "linux"),
    target_arch = "x86_64"
)))]
pub const ARCH: &str = "unsupported";

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub [u16; 3]);

impl fmt::Display for Version {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.0;
        write!(out, "{a}.{b}.{c}")
    }
}

impl std::str::FromStr for Version {
    type Err = eyre::Report;
    fn from_str(value: &str) -> Result<Self> {
        ensure!(value.len() <= 17, "Bad version");
        let nums = value
            .split('.')
            .map(str::parse::<u16>)
            .collect::<Result<Vec<_>, _>>()?;
        let version = Version(nums.try_into().map_err(|_| eyre!("Bad version"))?);
        ensure!(version.to_string() == value, "Ambiguous version");
        Ok(version)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub test: bool,
    pub size: u64,
    pub sha: String,
    pub manifest_sha: String,
    pub index_size: u64,
    pub index_sha: String,
    pub signed: Vec<u8>,
}

pub fn valid_hash(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn signature(text: &str) -> Result<[u8; 64]> {
    ensure!(
        text.len() == 128 && text.is_ascii() && valid_hash(&text[..64]) && valid_hash(&text[64..]),
        "Bad signature encoding"
    );
    let mut result = [0; 64];
    for (i, b) in result.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)?;
    }
    Ok(result)
}

pub fn number(raw: &str, max: u64) -> Result<u64> {
    let n = raw.parse::<u64>()?;
    ensure!(n <= max && n.to_string() == raw, "Invalid release size");
    Ok(n)
}

pub fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes junctions and other reparse points, not just symlinks.
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.is_symlink()
}

pub fn directory(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(plain(&m) && m.is_dir(), "Unsafe update directory");
    Ok(())
}

pub fn available(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(plain(&m), "Updates cannot follow links");
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// The archive and its executable components have independent versions.
/// A signed stamp binds an exact game manifest to a reusable proxy and
/// starter. Its signature covers the ordered SHA256SUMS except the stamp's
/// own row. The outer GitHub catalogue covers the complete inventory.
pub const STAMP: &str = "FOXY-BUILD.txt";
const GAME_MANIFEST: &str = "Noita/mods/quant.ew/FOXY-INTEGRITY.sha256";
const FIRST: Version = Version([5, 4, 0]);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub version: Version,
    pub test: bool,
    pub game: Version,
    pub launcher: Version,
    pub mod_sha: Option<String>,
}

static CURRENT: std::sync::OnceLock<Identity> = std::sync::OnceLock::new();
const DEFAULT: Identity = Identity {
    version: BASE,
    test: BASE_TEST,
    game: BASE_GAME,
    launcher: BASE,
    mod_sha: None,
};

pub fn current() -> &'static Identity {
    CURRENT.get().unwrap_or(&DEFAULT)
}

fn sha(raw: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(64);
    for b in ring::digest::digest(&ring::digest::SHA256, raw).as_ref() {
        write!(text, "{b:02x}").expect("writing to a string");
    }
    text
}

fn small(path: &Path, max: u64) -> Result<Vec<u8>> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_file() && plain(&m) && m.len() <= max,
        "Invalid release file"
    );
    let mut data = Vec::new();
    fs::File::open(path)?.take(max + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "Release file too large");
    Ok(data)
}

impl Identity {
    pub fn order(&self) -> (Version, bool) {
        (self.version, !self.test)
    }

    pub fn read(root: &Path) -> Result<Option<Self>> {
        let path = root.join(STAMP);
        if !available(&path)? {
            return Ok(None);
        }
        directory(root)?;
        let raw = small(&path, LIMIT as u64)?;
        let inventory = small(&root.join("SHA256SUMS"), 1024 * 1024)?;
        Self::verify(&raw, &inventory, PUBLISHER).map(Some)
    }

    fn verify(raw: &[u8], inventory: &[u8], key: &[u8; 32]) -> Result<Self> {
        ensure!(
            raw.len() <= LIMIT && raw.is_ascii() && raw.ends_with(b"\n"),
            "Bad build record"
        );
        let text = std::str::from_utf8(raw)?;
        let (header, tail) = text
            .split_once('\n')
            .ok_or_else(|| eyre!("Incomplete build record"))?;
        let sig = signature(
            tail.strip_suffix('\n')
                .ok_or_else(|| eyre!("Missing build signature"))?,
        )?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&raw[..header.len() + 1], &sig)
            .map_err(|_| eyre!("Build signature failed"))?;
        let fields: Vec<_> = header.split(' ').collect();
        let ["FOXY-BUILD-1", arch, v, channel, game, launcher, digest] = fields.as_slice() else {
            return Err(eyre!("Unknown build record"));
        };
        ensure!(
            *arch == ARCH && valid_hash(digest),
            "Build for a different platform"
        );
        let version = v.parse::<Version>()?;
        let game = game.parse::<Version>()?;
        let launcher = launcher.parse::<Version>()?;
        ensure!(
            (FIRST..=version).contains(&game) && (FIRST..=version).contains(&launcher),
            "Inconsistent component versions"
        );
        let test = match *channel {
            "test" => true,
            "stable" => false,
            _ => return Err(eyre!("Unexpected build channel")),
        };
        ensure!(
            inventory.is_ascii() && inventory.ends_with(b"\n") && !inventory.contains(&b'\r'),
            "Bad build inventory"
        );
        let mut signed = Vec::with_capacity(inventory.len());
        let mut last = "";
        let mut mod_sha = None;
        let mut found = false;
        for row in std::str::from_utf8(inventory)?.split_terminator('\n') {
            let (hash, path) = row
                .split_once("  ")
                .ok_or_else(|| eyre!("Bad inventory row"))?;
            ensure!(
                valid_hash(hash) && last < path,
                "Unexpected order or duplicate build file"
            );
            last = path;
            if path == STAMP {
                ensure!(hash == sha(raw), "Wrong build record digest");
                found = true;
            } else {
                if path == GAME_MANIFEST {
                    mod_sha = Some(hash.to_owned());
                }
                signed.extend_from_slice(row.as_bytes());
                signed.push(b'\n');
            }
        }
        ensure!(
            found && mod_sha.is_some() && sha(&signed) == *digest,
            "Build inventory signature differs"
        );
        Ok(Self {
            version,
            test,
            game,
            launcher,
            mod_sha,
        })
    }
}

/// Read the signed version once from the running executable's own bundle.
/// Developer builds without a signed bundle retain the compiled-in identity.
pub fn set_current(root: &Path) -> Result<()> {
    if let Some(selected) = Identity::read(root)? {
        CURRENT
            .set(selected)
            .map_err(|_| eyre!("Build was already selected"))?;
    }
    Ok(())
}

#[cfg(test)]
mod build_tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    #[test]
    fn separate_release_game_and_starter_versions_are_authenticated() {
        let key = Ed25519KeyPair::from_seed_unchecked(&[23; 32]).unwrap();
        let public = key.public_key().as_ref().try_into().unwrap();
        let source = format!("{}  {GAME_MANIFEST}\n", sha(b"payload"));
        let signed = |arch: &str, v: &str, game: &str, launcher: &str| {
            let header = format!(
                "FOXY-BUILD-1 {arch} {v} test {game} {launcher} {}\n",
                sha(source.as_bytes())
            );
            let signature = key
                .sign(header.as_bytes())
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            let raw = format!("{header}{signature}\n");
            let index = format!("{}  {STAMP}\n{source}", sha(raw.as_bytes()));
            (raw, index)
        };
        let (stamp, index) = signed(ARCH, "5.4.2", "5.4.1", "5.4.0");
        let check =
            |stamp: &str, index: &str| Identity::verify(stamp.as_bytes(), index.as_bytes(), public);
        let id = check(&stamp, &index).unwrap();
        assert_eq!(id.version, Version([5, 4, 2]));
        assert_eq!(id.game, Version([5, 4, 1]));
        assert_eq!(id.launcher, Version([5, 4, 0]));
        assert_eq!(id.mod_sha, Some(sha(b"payload")));
        assert!(check(&stamp.replace("5.4.2", "5.4.3"), &index).is_err());
        assert!(check(&stamp, &index.replace(&sha(b"payload"), &sha(b"other"))).is_err());
        assert!(check(&stamp, &source).is_err());
        assert!(check(&stamp, &format!("{index}{source}")).is_err());
        for (arch, game, launch) in [
            ("Arm", "5.4.0", "5.4.0"),
            (ARCH, "5.4.2", "5.4.0"),
            (ARCH, "5.4.0", "5.4.2"),
            (ARCH, "5.4.0", "05.4.0"),
        ] {
            let (s, i) = signed(arch, "5.4.1", game, launch);
            assert!(check(&s, &i).is_err());
        }
    }
}

impl Release {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        Self::verify(raw, PUBLISHER)
    }

    #[cfg(test)]
    pub(crate) fn sample(raw: &[u8]) -> Result<Self> {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        Self::verify(raw, key.public_key().as_ref().try_into().unwrap())
    }

    fn verify(raw: &[u8], key: &[u8; 32]) -> Result<Self> {
        ensure!(
            raw.len() <= LIMIT && raw.is_ascii() && raw.ends_with(b"\n"),
            "Invalid release catalogue"
        );
        let rows: Vec<_> = std::str::from_utf8(raw)?.split_terminator('\n').collect();
        ensure!(rows.len() == 4, "Incomplete release catalogue");
        let sig = signature(rows[3])?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&raw[..raw.len() - 129], &sig)
            .map_err(|_| eyre!("Release signature failed"))?;
        let fields: Vec<_> = rows[0].split(' ').collect();
        let ["FOXY-GITHUB-2", v, channel] = fields.as_slice() else {
            return Err(eyre!("Invalid release type"));
        };
        let version = v.parse::<Version>()?;
        let test = match *channel {
            "test" => true,
            "stable" => false,
            _ => return Err(eyre!("Unknown release channel")),
        };
        let mut selected = None;
        for (row, platform) in [(rows[1], "Windows-x64"), (rows[2], "Linux-x86_64")] {
            let parts: Vec<_> = row.split(' ').collect();
            ensure!(
                parts.len() == 6 && parts[0] == platform,
                "Unexpected OS or architecture"
            );
            let size = number(parts[1], ZIP_LIMIT)?;
            let index_size = number(parts[4], INDEX_LIMIT)?;
            ensure!(
                size > 0
                    && index_size > 0
                    && [parts[2], parts[3], parts[5]].iter().all(|s| valid_hash(s)),
                "Invalid release record"
            );
            if platform == ARCH {
                selected = Some(Self {
                    version,
                    test,
                    size,
                    sha: parts[2].into(),
                    manifest_sha: parts[3].into(),
                    index_size,
                    index_sha: parts[5].into(),
                    signed: raw.to_vec(),
                });
            }
        }
        selected.ok_or_else(|| eyre!("Unsupported platform"))
    }

    pub fn order(&self) -> (Version, bool) {
        (self.version, !self.test)
    }
    pub fn newer(&self) -> bool {
        self.order() > current().order()
    }
    pub fn channel(&self) -> &'static str {
        if self.test { "test" } else { "stable" }
    }
    pub fn tag(&self) -> String {
        format!("v{}{}", self.version, if self.test { "-test" } else { "" })
    }
    pub fn folder(&self) -> String {
        format!("v{}-{}", self.version, &self.sha[..16])
    }

    pub fn read(path: &Path) -> Result<Option<Self>> {
        if !available(path)? {
            return Ok(None);
        }
        let m = fs::symlink_metadata(path)?;
        ensure!(
            m.is_file() && m.len() <= LIMIT as u64,
            "Invalid release record"
        );
        let mut raw = Vec::new();
        fs::File::open(path)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut raw)?;
        Self::parse(&raw).map(Some)
    }
}

pub fn publish_pointer(dir: &Path, file: &str, data: &[u8]) -> Result<()> {
    directory(dir)?;
    ensure!(
        matches!(file, "active" | "pending" | "previous"),
        "Unexpected pointer"
    );
    let target = dir.join(file);
    if available(&target)? {
        ensure!(fs::symlink_metadata(&target)?.is_file(), "Unsafe pointer");
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(target).map_err(|e| e.error)?;
    #[cfg(unix)]
    if let Ok(folder) = fs::File::open(dir) {
        let _ = folder.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::Ed25519KeyPair;
    #[test]
    fn signatures_cover_both_platforms_all_fields_and_no_tail() {
        let data = include_bytes!("example.txt");
        let rel = Release::sample(data).unwrap();
        assert_eq!(rel.version, Version([5, 0, 0]));
        assert!(rel.test && !rel.newer());
        assert_eq!(rel.tag(), "v5.0.0-test");
        assert_eq!(rel.channel(), "test");
        assert!(rel.size > 10_000_000);
        assert_eq!(rel.folder().len(), 23);
        assert_eq!(rel.index_size, 4096);
        assert_eq!(rel.signed, data);
        // Even an otherwise valid development fixture must fail the real parser.
        assert!(Release::parse(data).is_err());
        for n in 0..data.len() {
            let mut changed = *data;
            changed[n] ^= 1;
            assert!(Release::sample(&changed).is_err());
        }
        let mut extra = data.to_vec();
        extra.push(b'\n');
        assert!(Release::sample(&extra).is_err());
    }

    #[test]
    fn reject_invalid_records_even_with_a_valid_signature() {
        let k = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let raw = include_str!("example.txt");
        let original = &raw[..raw.len() - 129];
        let sign = |text: String| {
            let mut message = text.clone();
            for byte in k.sign(text.as_bytes()).as_ref() {
                message.push_str(&format!("{byte:02x}"));
            }
            message.push('\n');
            Release::sample(message.as_bytes())
        };
        for v in [
            "05.2.0",
            "5/2.0",
            "5.2",
            "5.2.0.0",
            "65536.0.0",
            "-1.0.0",
            "+5.1.1",
            "5.2.0 ",
        ] {
            assert!(sign(original.replace("5.0.0", v)).is_err());
        }
        for (from, to) in [
            ("Windows-x64", "Windows-arm64"),
            ("Linux-x86_64", "Windows-x64"),
            (" test", " unknown"),
            (" 4096 ", " 0004096 "),
            (" 4096 ", " 0 "),
            (" 4096 ", " 524289 "),
            (" 16777216 ", " 134217729 "),
            (" 16777216 ", " 0 "),
            ("FOXY-GITHUB-2", "FOXY-RELEASE-1"),
        ] {
            assert!(sign(original.replace(from, to)).is_err());
        }
        let latest = sign(
            original
                .replace("5.0.0", &BASE.to_string())
                .replace(" test", " stable"),
        )
        .unwrap();
        assert_eq!(latest.newer(), BASE_TEST);
        assert!(!latest.test);
        assert_eq!(latest.tag(), format!("v{BASE}"));
    }
}
