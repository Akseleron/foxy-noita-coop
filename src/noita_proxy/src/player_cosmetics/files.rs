//! Only manage exact output names owned by EW. Temp directories can also
//! contain other mods' files. Do not follow links or remove directories.
use crate::integrity::is_link;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const PLAYER: &str = "files/system/player";
const TMP: &str = "files/system/player/tmp";
const UV: &str = "data/generated/sprite_uv_maps";
const UV_PREFIX: &str = "mods.quant.ew.files.system.player.tmp.";
const MARKERS: [&str; 3] = ["no_crown", "no_amulet", "no_amulet_gem"];
pub(super) const PARTS: [&str; 8] = [
    "head.png",
    "left_hand.png",
    "left_arm.png",
    "left_thigh.png",
    "right_hand.png",
    "right_arm.png",
    "right_thigh.png",
    "torso.png",
];

fn skin_file(name: &str) -> bool {
    let Some(s) = name.strip_prefix("foxy_skin_") else {
        return false;
    };
    let Some((id, s)) = s.split_once('_') else {
        return false;
    };
    let Some(s) = s
        .strip_suffix("_hot.png")
        .or_else(|| s.strip_suffix(".png"))
        .or_else(|| s.strip_suffix(".xml"))
    else {
        return false;
    };
    let Some((epoch, asset)) = s.rsplit_once('_') else {
        return false;
    };
    hexadecimal(id)
        && (1..=40).contains(&epoch.len())
        && epoch.bytes().all(|b| b == b'_' || b.is_ascii_digit())
        && asset
            .parse::<u8>()
            .is_ok_and(|n| (1..=48).contains(&n) && n.to_string() == asset)
}

fn hexadecimal(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn output_name(name: &str, uv: bool) -> bool {
    if uv {
        return name
            .strip_prefix(UV_PREFIX)
            .and_then(|s| s.strip_suffix(".png"))
            .is_some_and(hexadecimal);
    }
    if MARKERS.contains(&name) || skin_file(name) {
        return true;
    }
    let Some((peer, suffix)) = name.split_at_checked(16) else {
        return false;
    };
    hexadecimal(peer)
        && (matches!(
            suffix,
            ".png"
                | ".xml"
                | "_arm.png"
                | "_arm.xml"
                | "_arrow.png"
                | "_base.xml"
                | "_cape.xml"
                | "_cursor.png"
                | "_dc.png"
                | "_dc.xml"
                | "_icon.png"
                | "_knee.png"
                | "_limb_a.png"
                | "_limb_b.png"
                | "_lukki.png"
                | "_lukki.xml"
                | "_map.png"
                | "_ping.png"
                | "_ragdoll.txt"
        ) || suffix
            .strip_prefix("_ragdoll_")
            .is_some_and(|p| PARTS.contains(&p)))
}

fn invalid(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("Invalid EW cache path {}", path.display()),
    )
}

fn check_dir(path: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() || is_link(&m) {
        return Err(invalid(path));
    }
    Ok(())
}

pub(super) fn check_dirs(root: &Path) -> io::Result<()> {
    check_dir(root)?;
    for directory in [
        "files",
        "files/system",
        PLAYER,
        "data",
        "data/generated",
        UV,
        TMP,
    ] {
        check_dir(&root.join(directory))?;
    }
    Ok(())
}

pub(crate) fn prepare(root: &Path, sheet: &Path, cosmetics: [bool; 3]) -> io::Result<fs::File> {
    if root.join(PLAYER).join("unmodified.png") != sheet {
        return Err(invalid(sheet));
    }
    check_dir(root)?;
    for directory in ["files", "files/system", PLAYER] {
        check_dir(&root.join(directory))?;
    }
    let tmp = root.join(TMP);
    match fs::create_dir(&tmp) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    check_dirs(root)?;
    let lock = tmp.join(".foxy-cache.lock");
    match fs::symlink_metadata(&lock) {
        Ok(m) if is_link(&m) || !m.is_file() => return Err(invalid(&lock)),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => (),
    }
    let lease = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .read(true)
        .truncate(false)
        .open(lock)?;
    lease.try_lock().map_err(|e| {
        io::Error::other(format!(
            "Cannot lock player cache. Another proxy may be using this mod folder. {e}"
        ))
    })?;
    // Preflight both destinations before removing a single stale output.
    let mut stale = vec![];
    for (folder, uv) in [(&tmp, false), (&root.join(UV), true)] {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !output_name(&name, uv) {
                continue;
            }
            let path = entry.path();
            let m = fs::symlink_metadata(&path)?;
            if is_link(&m) || !m.is_file() {
                return Err(invalid(&path));
            }
            stale.push(path);
        }
    }
    for f in stale {
        fs::remove_file(f)?;
    }
    set_markers(root, cosmetics)?;
    Ok(lease)
}

pub(crate) fn set_markers(root: &Path, cosmetics: [bool; 3]) -> io::Result<()> {
    check_dirs(root)?;
    for (marker, on) in MARKERS.into_iter().zip(cosmetics) {
        let path = root.join(TMP).join(marker);
        match fs::symlink_metadata(&path) {
            Ok(m) if is_link(&m) || !m.is_file() => return Err(invalid(&path)),
            Ok(_) if on => fs::remove_file(path)?,
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            Err(_) if !on => {
                fs::File::create_new(path)?;
            }
            _ => (),
        }
    }
    Ok(())
}

/// Stage all outputs next to their targets. A full disk while staging leaves
/// the previous appearance intact. Each rename publishes one complete file.
pub(super) struct Batch<'a> {
    root: &'a Path,
    id: &'a str,
    files: Vec<(NamedTempFile, PathBuf)>,
}

impl<'a> Batch<'a> {
    pub(super) fn new(root: &'a Path, id: &'a str) -> io::Result<Self> {
        check_dirs(root)?;
        if !hexadecimal(id) {
            return Err(invalid(root));
        }
        Ok(Self {
            root,
            id,
            files: Vec::with_capacity(28),
        })
    }

    pub(super) fn write(&mut self, suffix: &str, bytes: impl AsRef<[u8]>) -> io::Result<()> {
        self.add(TMP, format!("{}{suffix}", self.id), bytes.as_ref())
    }

    pub(super) fn uv(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.add(UV, format!("{UV_PREFIX}{}.png", self.id), bytes)
    }

    fn add(&mut self, folder: &str, name: String, bytes: &[u8]) -> io::Result<()> {
        if !output_name(&name, folder == UV) {
            return Err(invalid(Path::new(&name)));
        }
        let dir = self.root.join(folder);
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(m) if is_link(&m) || !m.is_file() => return Err(invalid(&path)),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => (),
        }
        let mut f = NamedTempFile::new_in(&dir)?;
        f.write_all(bytes)?;
        self.files.push((f, path));
        Ok(())
    }

    pub(super) fn publish(self) -> io::Result<()> {
        for (f, path) in self.files {
            f.persist(&path).map_err(|e| e.error)?;
        }
        Ok(())
    }
}
