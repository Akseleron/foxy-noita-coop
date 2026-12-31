//! Atomic v5 host checkpoint. The three stores are serialized sequentially
//! into one file. No successful load may expose a partially written group.
use super::save_state::SaveStateEntry;
use crate::integrity::is_link;
use ring::digest::{SHA256, digest};
use std::fs::{File, symlink_metadata};
use std::io::{self, Read, Write};
use std::path::Path;
use tempfile::NamedTempFile;

#[path = "full_history.rs"]
mod full_history;

pub(super) const CURRENT: &str = "foxy_host_v1.bin";
const MAGIC: &[u8; 8] = b"FEWSAVE1";
const BIOME_MAGIC: &[u8; 8] = b"FEWSAVE2";
const HEADER: usize = 19;
const DIGEST: usize = 32;
pub(super) const FLAG_CAP: usize = 16 << 20;
pub(super) const ENTITY_CAP: usize = 192 << 20;
pub(super) const WORLD_CAP: usize = 512 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Empty = 0,
    Seed = 1,
    Full = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub kind: Kind,
    pub seed: u64,
    pub run: u16,
    pub generation: u16,
}

pub(super) fn invalid(problem: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, problem)
}

pub(super) fn directory(root: &Path) -> io::Result<()> {
    let m = symlink_metadata(root)?;
    if !m.is_dir() || is_link(&m) {
        return Err(invalid("Expected an unlinked proxy save directory"));
    }
    Ok(())
}

pub(super) fn open(path: &Path) -> io::Result<Option<File>> {
    match symlink_metadata(path) {
        Ok(m) if m.is_file() && !is_link(&m) => File::open(path).map(Some),
        Ok(_) => Err(invalid("Unsupported save path or linked checkpoint")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_digest(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    let mut sha = [0; DIGEST];
    file.read_exact(&mut sha)?;
    if digest(&SHA256, bytes).as_ref() != sha {
        return Err(invalid("Damaged host checkpoint"));
    }
    Ok(())
}

fn write_record(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    file.write_all(digest(&SHA256, bytes).as_ref())
}

pub(super) fn eof(file: &mut File) -> io::Result<()> {
    if file.read(&mut [0])? != 0 {
        return Err(invalid("Extra checkpoint bytes"));
    }
    Ok(())
}

impl Header {
    pub fn write(self, file: &mut File) -> io::Result<()> {
        let mut bytes = [0; HEADER + 2];
        bytes[8] = self.kind as u8;
        bytes[9..17].copy_from_slice(&self.seed.to_le_bytes());
        bytes[17..HEADER].copy_from_slice(&self.run.to_le_bytes());
        if self.generation == 0 {
            bytes[..8].copy_from_slice(MAGIC);
            return write_record(file, &bytes[..HEADER]);
        }
        if self.kind != Kind::Full {
            return Err(invalid("Incomplete NG+ checkpoint"));
        }
        bytes[..8].copy_from_slice(BIOME_MAGIC);
        bytes[HEADER..].copy_from_slice(&self.generation.to_le_bytes());
        write_record(file, &bytes)
    }

    pub fn read(file: &mut File) -> io::Result<Self> {
        let mut bytes = [0; HEADER + 2];
        file.read_exact(&mut bytes[..HEADER])?;
        let generation = if &bytes[..8] == MAGIC {
            read_digest(file, &bytes[..HEADER])?;
            0
        } else if &bytes[..8] == BIOME_MAGIC {
            file.read_exact(&mut bytes[HEADER..])?;
            read_digest(file, &bytes)?;
            let n = u16::from_le_bytes(bytes[HEADER..].try_into().unwrap());
            if n == 0 || bytes[8] != Kind::Full as u8 {
                return Err(invalid("Invalid NG+ checkpoint identity"));
            }
            n
        } else {
            return Err(invalid("Unknown host checkpoint version"));
        };
        let kind = match bytes[8] {
            0 => Kind::Empty,
            1 => Kind::Seed,
            2 => Kind::Full,
            _ => return Err(invalid("Unknown checkpoint type")),
        };
        let seed = u64::from_le_bytes(bytes[9..17].try_into().unwrap());
        let run = u16::from_le_bytes(bytes[17..HEADER].try_into().unwrap());
        if kind != Kind::Full {
            eof(file)?;
        }
        Ok(Self {
            kind,
            seed,
            run,
            generation,
        })
    }
}

pub(super) fn write_section<T: SaveStateEntry>(
    file: &mut File,
    data: &T,
    cap: usize,
) -> io::Result<()> {
    let raw = bitcode::encode(data);
    if raw.len() > cap {
        return Err(invalid("Host state too large to save safely"));
    }
    let bytes = lz4_flex::compress_prepend_size(&raw);
    file.write_all(&(bytes.len() as u32).to_le_bytes())?;
    write_record(file, &bytes)
}

fn check_length(len: u64, cap: usize) -> io::Result<usize> {
    if len < 4 || len > lz4_flex::block::get_maximum_output_size(cap) as u64 + 4 {
        return Err(invalid("Invalid compressed checkpoint length"));
    }
    Ok(len as usize)
}

fn decode<T: SaveStateEntry>(bytes: &[u8], cap: usize) -> io::Result<T> {
    let expected = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    if expected > cap {
        return Err(invalid("Host checkpoint decoded length exceeds limit"));
    }
    let raw = lz4_flex::decompress_size_prepended(bytes)
        .map_err(|_| invalid("Bad checkpoint compression"))?;
    if raw.len() != expected {
        return Err(invalid("Truncated checkpoint content"));
    }
    bitcode::decode(&raw).map_err(|_| invalid("Unsupported or malformed checkpoint record"))
}

pub(super) fn read_section<T: SaveStateEntry>(file: &mut File, cap: usize) -> io::Result<T> {
    let mut prefix = [0; 4];
    file.read_exact(&mut prefix)?;
    let len = check_length(u32::from_le_bytes(prefix) as u64, cap)?;
    // Read only what exists even if the advertised compressed size is huge.
    let mut bytes = Vec::new();
    file.take(len as u64).read_to_end(&mut bytes)?;
    if bytes.len() != len {
        return Err(invalid("Truncated checkpoint section"));
    }
    read_digest(file, &bytes)?;
    decode(&bytes, cap)
}

pub(super) fn legacy<T: SaveStateEntry>(root: &Path, cap: usize) -> io::Result<Option<T>> {
    directory(root)?;
    let Some(file) = open(&root.join(format!("{}.bit", T::FILENAME)))? else {
        return Ok(None);
    };
    let len = check_length(file.metadata()?.len(), cap)?;
    let mut bytes = Vec::new();
    file.take(len as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() != len {
        return Err(invalid("Legacy checkpoint changed while reading"));
    }
    decode(&bytes, cap).map(Some)
}

pub(super) fn commit(
    root: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    directory(root)?;
    let dst = root.join(CURRENT);
    // Refuse to replace an unexpected file or follow a reparse point.
    let mut prior = open(&dst)?;
    let previous = prior.as_mut().map(Header::read).transpose()?;
    let mut temp = NamedTempFile::new_in(root)?;
    write(temp.as_file_mut())?;
    temp.as_file_mut().sync_all()?;
    if let (
        Some(Header {
            kind: Kind::Full, ..
        }),
        Some(file),
    ) = (previous, prior.as_mut())
    {
        full_history::retain(root, file, temp.as_file_mut())?;
    }
    drop(prior);
    temp.persist(&dst).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}
