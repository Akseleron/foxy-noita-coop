//! Import separately licensed runtime material from an existing, legitimately
//! obtained local copy. No paths from the network and no downloads here.
//! The installed mod and Steam loader must match the pinned byte digests.
use crate::bundle::{Bundle, PLATFORM, digest, directory, regular};
use eyre::{Result, ensure, eyre};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const TABLE: &str = include_str!("../../update/dependencies.sha256");
const MOD: &str = "Noita/mods/quant.ew/";
#[cfg(windows)]
pub const LIB: &str = "steam_api64.dll";
#[cfg(not(windows))]
pub const LIB: &str = "libsteam_api.so";

pub fn dependencies() -> BTreeMap<&'static str, &'static str> {
    TABLE
        .lines()
        .filter_map(|line| {
            let (hash, path) = line.split_once("  ")?;
            Some((path.strip_prefix(MOD)?, hash))
        })
        .collect()
}

pub fn library() -> (&'static str, &'static str) {
    TABLE
        .lines()
        .filter_map(|r| r.split_once("  "))
        .find(|(_, name)| name.split_once('/') == Some((PLATFORM, LIB)))
        .expect("missing runtime pin")
}

// Stop at symlinks, NTFS junctions, malformed paths or a non-regular file.
// A mismatched local version is not a suitable source. Never execute it.
fn locate(dir: &Path, rel: &Path, want: &str) -> Option<PathBuf> {
    directory(dir).ok()?;
    let mut path = dir.to_owned();
    for step in rel.parent()?.components() {
        let std::path::Component::Normal(step) = step else {
            return None;
        };
        path.push(step);
        directory(&path).ok()?;
    }
    path.push(rel.file_name()?);
    if digest(&path).ok()? == want {
        Some(path)
    } else {
        None
    }
}

fn candidates(base: &Path, game: &Path, other: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = vec![base.to_owned(), base.join("Dependencies"), game.to_owned()];
    if let Some(other) = other {
        roots.push(other.to_owned());
    }
    if let Some(parent) = base.parent() {
        let start = if cfg!(windows) {
            "Windows-Foxy"
        } else {
            "Linux-Foxy"
        };
        if let Ok(files) = fs::read_dir(parent) {
            for file in files.flatten().take(1024) {
                let name = file.file_name();
                if name.to_str().is_some_and(|s| {
                    s.starts_with(start)
                        || matches!(
                            s,
                            "noita_entangled_worlds-1.6.8"
                                | "noita_entangled_worlds-eca9772708d3986f044be5640dc1d6adef4fa8cb"
                        )
                }) && file.file_type().is_ok_and(|t| t.is_dir())
                    && roots.len() < 36
                {
                    roots.push(file.path());
                }
            }
        }
    }
    roots
}

fn find(
    roots: &[PathBuf],
    target: &Bundle,
    mod_roots: &[PathBuf],
) -> Result<(PathBuf, BTreeMap<String, PathBuf>)> {
    let (want, path) = library();
    let dll = std::iter::once(&target.root)
        .chain(roots.iter())
        .find_map(|dir| {
            [path, LIB, &format!("redist/{LIB}")]
                .into_iter()
                .find_map(|r| locate(dir, Path::new(r), want))
        })
        .ok_or_else(|| {
            eyre!(
                "{} {LIB}",
                crate::message(
                    "Не найдена подходящая библиотека",
                    "Missing compatible library"
                )
            )
        })?;
    let mut imports = BTreeMap::new();
    for (rel, want) in dependencies() {
        let file = mod_roots
            .iter()
            .find_map(|d| locate(d, Path::new(rel), want))
            .ok_or_else(|| {
                eyre!(
                    "{} ({rel})",
                    crate::message(
                        "Не найден исходный файл EW 1.6.8 или отличается SHA-256",
                        "Missing EW 1.6.8 file or SHA-256 mismatch"
                    )
                )
            })?;
        imports.insert(rel.to_owned(), file);
    }
    ensure!(imports.len() == 167, "Incomplete dependency table");
    Ok((dll, imports))
}

fn resolve(
    base: &Path,
    target: &Bundle,
    game: &Path,
    other: Option<&Path>,
) -> Result<(PathBuf, BTreeMap<String, PathBuf>)> {
    let roots = candidates(base, game, other);
    let mut mods = Vec::new();
    for root in &roots {
        if directory(root).is_err() {
            continue;
        }
        for rel in ["Noita/mods/quant.ew", "mods/quant.ew", "quant.ew", ""] {
            let mut d = root.clone();
            if Path::new(rel).iter().all(|c| {
                d.push(c);
                directory(&d).is_ok()
            }) {
                mods.push(d);
            }
        }
    }
    find(&roots, target, &mods)
}

pub fn prepare(
    bundle: &mut Bundle,
    base: &Path,
    game: &Path,
    other: Option<&Path>,
    gui: bool,
) -> Result<PathBuf> {
    let source = resolve(base, bundle, game, other);
    let (lib, imports) = match source {
        Ok(result) => result,
        Err(_) if gui && other.is_none() => {
            let Some(chosen) = crate::platform::dependencies()? else {
                eyre::bail!(
                    "{}",
                    crate::message(
                        "Установка отменена. Старая версия сохранена.",
                        "Installation cancelled. Your previous installation is safe."
                    )
                );
            };
            let root = if chosen.is_file() {
                chosen.parent().ok_or_else(|| eyre!("Missing parent"))?
            } else {
                &chosen
            };
            let root = if root
                .file_name()
                .is_some_and(|v| v == PLATFORM || v == "redist")
            {
                root.parent().ok_or_else(|| eyre!("Missing root"))?
            } else {
                root
            };
            resolve(base, bundle, game, Some(root))?
        }
        Err(e) => return Err(e),
    };
    bundle.imports = imports;
    Ok(lib)
}

pub fn import_library(bundle: &Bundle, lib: PathBuf) -> Result<()> {
    let (expected, rel) = library();
    let dst = bundle.root.join(rel);
    directory(&bundle.platform_dir())?;
    if dst != lib {
        ensure!(
            matches!(fs::symlink_metadata(&dst),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
            "Неподходящая библиотека {LIB} в папке прокси. Распакуйте версию в новую папку."
        );
        regular(&lib)?;
        let mut tmp = tempfile::NamedTempFile::new_in(bundle.platform_dir())?;
        let source = fs::File::open(&lib)?;
        std::io::copy(&mut std::io::Read::take(source, 16 * 1024 * 1024), &mut tmp)?;
        tmp.as_file().sync_all()?;
        ensure!(digest(tmp.path())? == expected, "Неверная копия {LIB}");
        tmp.persist_noclobber(&dst).map_err(|e| e.error)?;
    }
    check_library(bundle)?;
    Ok(())
}

pub fn check_library(bundle: &Bundle) -> Result<()> {
    let (expected, rel) = library();
    directory(&bundle.platform_dir())?;
    ensure!(
        digest(&bundle.root.join(rel))? == expected,
        "Изменена библиотека {LIB}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognise_only_known_sibling_source_distributions() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("Foxy");
        let known = dir.path().join("noita_entangled_worlds-1.6.8");
        let other = dir.path().join("noita_entangled_worlds-master");
        for d in [&base, &known, &other] {
            fs::create_dir(d).unwrap();
        }
        let found = candidates(&base, &dir.path().join("game"), None);
        assert!(found.contains(&known) && !found.contains(&other));
    }

    #[test]
    fn pinned_prerequisites_are_a_closed_set() {
        let all = TABLE.lines().count();
        let data = dependencies();
        assert_eq!(all, 169);
        assert_eq!(data.len(), 167);
        assert!(data.contains_key("NoitaPatcher/noitapatcher.dll"));
        assert!(!data.contains_key("NoitaPatcher/noitapatcher.pdb"));
        assert!(!data.contains_key("ewext.dll"));
        for row in TABLE.lines() {
            let (h, p) = row.split_once("  ").unwrap();
            assert!(
                h.len() == 64
                    && h.bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            );
            assert!(
                !p.starts_with('/')
                    && !p.contains(['\\', ':'])
                    && p.split('/').all(|c| !matches!(c, "" | "." | ".."))
            );
        }
        let (sha, name) = library();
        assert_eq!(sha.len(), 64);
        assert_eq!(name, format!("{PLATFORM}/{LIB}"));
    }
    #[test]
    fn imports_require_identical_files_without_links() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("mod")).unwrap();
        let p = Path::new("mod/runtime");
        fs::write(root.join(p), b"trusted").unwrap();
        let hash = digest(&root.join(p)).unwrap();
        assert_eq!(locate(root, p, &hash), Some(root.join(p)));
        fs::write(root.join(p), b"changed").unwrap();
        assert!(locate(root, p, &hash).is_none());
        assert!(locate(root, Path::new("mod/../mod/runtime"), &hash).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("mod"), root.join("link")).unwrap();
            assert!(
                locate(
                    root,
                    Path::new("link/runtime"),
                    &digest(&root.join(p)).unwrap()
                )
                .is_none()
            );
        }
    }
}
