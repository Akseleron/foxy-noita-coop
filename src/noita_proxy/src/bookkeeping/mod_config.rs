//! Optional game configuration after an explicit click. Preserve unrelated XML
//! (including unknown mod settings) and recheck both inputs before replacing.
use crate::integrity::is_link;
use eyre::{Result, WrapErr, bail, ensure, eyre};
use quick_xml::{
    Reader, Writer,
    events::{BytesStart, Event},
};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tempfile::{Builder, NamedTempFile};

const MODS: &str = "save00/mod_config.xml";
const CONFIG: &str = "save_shared/config.xml";
const LIMIT: u64 = 4 * 1024 * 1024;
const ENTRY: &[u8] =
    br#"<Mod enabled="1" name="quant.ew" settings_fold_open="0" workshop_item_id="0" />"#;

fn checked_dir(dir: &Path) -> Result<()> {
    let m = fs::symlink_metadata(dir)?;
    ensure!(
        m.is_dir() && !is_link(&m),
        "Expected a real directory at {}",
        dir.display()
    );
    Ok(())
}

pub(super) fn read_mods(root: &Path) -> Result<Vec<u8>> {
    read(root, MODS)
}

fn read(root: &Path, file: &str) -> Result<Vec<u8>> {
    checked_dir(root)?;
    let path = root.join(file);
    checked_dir(path.parent().ok_or_else(|| eyre!("Missing parent"))?)?;
    let m = fs::symlink_metadata(&path)?;
    ensure!(
        m.is_file() && !is_link(&m) && m.len() <= LIMIT,
        "Invalid XML file at {}",
        path.display()
    );
    let mut bytes = Vec::new();
    fs::File::open(&path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Oversized XML");
    Ok(bytes)
}

// Edit only a start tag whose attributes must change. Decoding before
// encoding avoids interpreting a quoted value as an attribute boundary.
fn edit(
    tag: &BytesStart<'_>,
    empty: bool,
    raw: &[u8],
    keys: &[&str],
    value: &str,
) -> Result<Vec<u8>> {
    let mut pending = keys.to_vec();
    let mut changed = false;
    let mut out = BytesStart::new(std::str::from_utf8(tag.name().as_ref())?.to_owned());
    for attr in tag.attributes() {
        let attr = attr?;
        let key = std::str::from_utf8(attr.key.as_ref())?;
        let old = attr.unescape_value()?;
        if let Some(i) = pending.iter().position(|k| *k == key) {
            ensure!(old == "1" || old == "0", "Unexpected value of {key}");
            pending.remove(i);
            out.push_attribute((key, value));
            changed |= old != value;
        } else {
            out.push_attribute((key, old.as_ref()));
        }
    }
    if !changed && pending.is_empty() {
        return Ok(raw.to_vec());
    }
    for key in pending {
        out.push_attribute((key, value));
    }
    let mut writer = Writer::new(Vec::new());
    writer.write_event(if empty {
        Event::Empty(out)
    } else {
        Event::Start(out)
    })?;
    Ok(writer.into_inner())
}

fn patch(bytes: &[u8], mods: bool) -> Result<Vec<u8>> {
    std::str::from_utf8(bytes)?;
    let mut reader = Reader::from_reader(bytes);
    let mut depth = 0u32;
    let mut root_end = None;
    let mut first_mod = None;
    let mut found = None;
    let mut pending_entry = None;
    let mut output = None;
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event()?;
        let end = reader.buffer_position() as usize;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                ensure!(depth < 64, "XML nested too deeply");
                // Validate attribute syntax and duplicate keys even on the
                // elements we will not change.
                for attr in tag.attributes() {
                    attr?;
                }
                if depth == 0 {
                    ensure!(root_end.is_none(), "Multiple XML roots");
                    ensure!(
                        tag.name().as_ref()
                            == if mods {
                                b"Mods".as_slice()
                            } else {
                                b"Config".as_slice()
                            },
                        "Unexpected configuration root"
                    );
                    root_end = Some(end);
                    if !mods {
                        let head = edit(
                            &tag,
                            empty,
                            &bytes[start..end],
                            &["mods_sandbox_enabled", "single_threaded_loading"],
                            "0",
                        )?;
                        output = Some([&bytes[..start], &head, &bytes[end..]].concat());
                    } else if empty {
                        let head = &bytes[start..end - 2];
                        output = Some(
                            [
                                &bytes[..start],
                                head,
                                b">",
                                ENTRY,
                                b"</Mods>",
                                &bytes[end..],
                            ]
                            .concat(),
                        );
                    }
                } else if mods && depth == 1 && tag.name().as_ref() == b"Mod" {
                    first_mod.get_or_insert(start);
                    let attr = tag
                        .try_get_attribute("name")?
                        .ok_or_else(|| eyre!("Unnamed Mod"))?;
                    if attr.unescape_value()? == "quant.ew" {
                        ensure!(found.is_none(), "Duplicate quant.ew configuration");
                        let head = edit(&tag, empty, &bytes[start..end], &["enabled"], "1")?;
                        if empty {
                            found = Some((start, end, head));
                        } else {
                            pending_entry = Some((start, end, head));
                        }
                    }
                }
                if !empty {
                    depth += 1;
                }
            }
            Event::End(_) => {
                ensure!(depth > 0, "Unmatched XML end");
                if depth == 2
                    && let Some((from, after_start, mut head)) = pending_entry.take()
                {
                    head.extend_from_slice(&bytes[after_start..end]);
                    found = Some((from, end, head));
                }
                depth -= 1;
            }
            Event::Text(text) if depth == 0 => {
                ensure!(text.iter().all(u8::is_ascii_whitespace), "Text outside XML")
            }
            Event::CData(_) if depth == 0 => {
                bail!("CDATA outside XML");
            }
            Event::DocType(_) => {
                bail!("No DOCTYPE allowed in game settings");
            }
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(depth == 0, "Truncated XML");
    let root_end = root_end.ok_or_else(|| eyre!("Missing XML root"))?;
    if let Some(bytes) = output {
        return Ok(bytes);
    }
    let at = first_mod.unwrap_or(root_end);
    let (from, to, entry) = found.unwrap_or((at, at, ENTRY.to_vec()));
    Ok([&bytes[..at], &entry, &bytes[at..from], &bytes[to..]].concat())
}

struct Change {
    name: &'static str,
    original: Vec<u8>,
    new: Vec<u8>,
}

impl Change {
    fn new(root: &Path, name: &'static str) -> Result<Self> {
        let original = read(root, name)?;
        let new = patch(&original, name == MODS)?;
        ensure!(
            patch(&new, name == MODS)? == new,
            "Non-idempotent configuration change"
        );
        Ok(Self {
            name,
            original,
            new,
        })
    }
}

pub(super) struct Plan {
    root: PathBuf,
    changes: [Change; 2],
}

impl Plan {
    pub(super) fn load(root: &Path) -> Result<Option<Self>> {
        let changes = [Change::new(root, MODS)?, Change::new(root, CONFIG)?];
        if changes.iter().all(|c| c.new == c.original) {
            return Ok(None);
        }
        Ok(Some(Self {
            root: root.into(),
            changes,
        }))
    }
    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn apply(&self, backup_parent: &Path) -> Result<PathBuf> {
        self.apply_with(backup_parent, || Ok(()))
    }

    fn apply_with(
        &self,
        backup_parent: &Path,
        between: impl FnOnce() -> Result<()>,
    ) -> Result<PathBuf> {
        for change in &self.changes {
            ensure!(
                read(&self.root, change.name)? == change.original,
                "Game settings changed. Close Noita and check again."
            );
        }
        fs::create_dir_all(backup_parent)?;
        checked_dir(backup_parent)?;
        let backup = Builder::new()
            .prefix("settings-")
            .tempdir_in(backup_parent)?;
        for change in &self.changes {
            let path = backup.path().join(change.name);
            fs::create_dir(path.parent().unwrap())?;
            let mut file = fs::File::create_new(&path)?;
            file.write_all(&change.original)?;
            file.sync_all()?;
            ensure!(
                read(backup.path(), change.name)? == change.original,
                "Backup verification failed"
            );
        }
        let backup = backup.keep();
        self.replace(between)
            .wrap_err_with(|| format!("Backup: {}", backup.display()))?;
        Ok(backup)
    }

    fn replace(&self, between: impl FnOnce() -> Result<()>) -> Result<()> {
        let [mods, cfg] = &self.changes;
        let first = staged(&self.root, mods, &mods.new)?;
        let second = staged(&self.root, cfg, &cfg.new)?;
        let rollback = staged(&self.root, mods, &mods.original)?;
        let commit = |temp: NamedTempFile, change: &Change| -> Result<()> {
            ensure!(
                read(&self.root, change.name)? == change.original,
                "Concurrent configuration edit"
            );
            if change.original != change.new {
                temp.persist(self.root.join(change.name))?;
            }
            Ok(())
        };
        // Change the per-save mod list first. Enabling unrestricted mods
        // is the last step. Never overwrite another writer during rollback.
        commit(first, mods)?;
        if let Err(e) = between().and_then(|_| commit(second, cfg)) {
            if mods.new != mods.original {
                ensure!(
                    read(&self.root, mods.name)? == mods.new,
                    "Concurrent edit during rollback. Check backup."
                );
                rollback.persist(self.root.join(mods.name))?;
            }
            return Err(e);
        }
        Ok(())
    }
}

fn staged(root: &Path, change: &Change, bytes: &[u8]) -> Result<NamedTempFile> {
    let dst = root.join(change.name);
    let mut tmp = NamedTempFile::new_in(dst.parent().unwrap())?;
    let permissions = fs::symlink_metadata(&dst)?.permissions();
    ensure!(!permissions.readonly(), "Read-only configuration");
    tmp.write_all(bytes)?;
    tmp.as_file().set_permissions(permissions)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;
    const GAME:&[u8]=br#"<?xml version="1.0"?><Config mods_sandbox_enabled='1' single_threaded_loading="1" note='a &amp; "b"' setting="other"><Other mods_sandbox_enabled="1" /></Config>"#;
    const LIST:&[u8]=br#"<Mods><!-- keep --><Mod enabled="1" name="other" odd="42"/><Mod name="quant.ew" enabled='0' foo="2"><unknown/></Mod><Last/></Mods>"#;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (file, bytes) in [(MODS, LIST), (CONFIG, GAME)] {
            let path = dir.path().join(file);
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        dir
    }

    #[test]
    fn preview_writes_nothing_and_commit_backs_up_unknown_fields() -> Result<()> {
        let d = fixture();
        let root = d.path();
        let bak = root.join("backups");
        let plan = Plan::load(root)?.unwrap();
        assert_eq!(read(root, MODS)?, LIST);
        assert_eq!(read(root, CONFIG)?, GAME);
        assert!(!bak.exists());
        let saved = plan.apply(&bak)?;
        assert_eq!(read(&saved, MODS)?, LIST);
        assert_eq!(read(&saved, CONFIG)?, GAME);
        assert!(Plan::load(root)?.is_none());
        let mods = fs::read_to_string(root.join(MODS))?;
        assert!(mods.contains(r#"<Mods><!-- keep --><Mod name="quant.ew" enabled="1" foo="2"><unknown/></Mod><Mod enabled="1" name="other" odd="42"/><Last/></Mods>"#));
        let cfg = fs::read_to_string(root.join(CONFIG))?;
        assert!(cfg.contains(r#"mods_sandbox_enabled="0" single_threaded_loading="0""#));
        assert!(cfg.contains(
            r#"note="a &amp; &quot;b&quot;" setting="other"><Other mods_sandbox_enabled="1" />"#
        ));
        assert!(plan.apply(&bak).is_err());
        assert_eq!(fs::read_dir(bak)?.count(), 1);
        Ok(())
    }

    #[test]
    fn insert_missing_and_reject_malformed_inputs() -> Result<()> {
        for raw in [
            b"<Mods/>".as_slice(),
            b"<Mods attr='keep' />",
            b"<Mods>\r\n<Mod name='other' enabled='1' />\r\n</Mods>",
        ] {
            let output = patch(raw, true)?;
            assert_eq!(patch(&output, true)?, output);
            assert!(String::from_utf8(output)?.contains(std::str::from_utf8(ENTRY)?));
        }
        for raw in [
            b"".as_slice(),
            b"<Config/>",
            b"<Mods><Mod",
            b"<Mods></Other>",
            b"<Mods/>trailing",
            b"<Mods/><Mods/>",
            br#"<Mods><Mod name="quant.ew"/><Mod name="quant.ew"/></Mods>"#,
            b"<!DOCTYPE Mods><Mods/>",
            br#"<Mods><Mod name="quant.ew" enabled="2"/></Mods>"#,
        ] {
            assert!(patch(raw, true).is_err(), "{raw:?}");
        }
        Ok(())
    }

    #[test]
    fn rollback_restores_first_file_and_never_clobbers_a_concurrent_change() -> Result<()> {
        let d = fixture();
        let root = d.path();
        let bak = root.join("backups");
        let plan = Plan::load(root)?.unwrap();
        assert!(
            plan.apply_with(&bak, || Err(eyre!("write interrupted")))
                .is_err()
        );
        assert_eq!(read(root, MODS)?, LIST);
        assert_eq!(read(root, CONFIG)?, GAME);
        assert!(
            plan.apply_with(&bak, || {
                fs::write(root.join(CONFIG), b"<Config/>")?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(read(root, MODS)?, LIST);
        assert_eq!(read(root, CONFIG)?, b"<Config/>");
        assert_eq!(fs::read_dir(bak)?.count(), 2);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn no_follow_in_settings_or_backup() -> Result<()> {
        use std::os::unix::fs::symlink;
        let d = fixture();
        let root = d.path();
        let link = root.join("redirect");
        symlink(root.join("save00"), &link)?;
        assert!(Plan::load(root)?.unwrap().apply(&link).is_err());
        fs::rename(root.join(CONFIG), root.join("target"))?;
        symlink(root.join("target"), root.join(CONFIG))?;
        assert!(Plan::load(root).is_err());
        assert_eq!(fs::read(root.join("target"))?, GAME);
        Ok(())
    }
}
