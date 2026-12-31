//! Manual recovery only. Neither the lobby nor restore() enumerates history.
//! Every published file is independent, so a torn swap or an in-place edit
//! to the active checkpoint cannot also damage the fallback.
use super::*;
use ring::digest::Context;
use std::io::{Seek, SeekFrom};

const PREVIOUS: &str = "foxy_prev_v1.bin";
const RETIRED: &str = "foxy_retired_v1.bin";
const OLDER: &str = "foxy_retired_old_v1.bin";

#[derive(PartialEq)]
struct Record {
    identity: Header,
    sections: [[u8; DIGEST]; 3],
}

// Only skip hashing for our own freshly encoded, still private staging file.
// Never decode the world to rotate it. Semantic validation remains in restore.
fn record(f: &mut File, staged: bool) -> io::Result<Record> {
    f.rewind()?;
    let identity = Header::read(f)?;
    if identity.kind != Kind::Full || identity.seed == 0 || identity.seed > u32::MAX as u64 {
        return Err(invalid("Expected a Full checkpoint in host history"));
    }
    let mut sections = [[0; DIGEST]; 3];
    let mut buf = [0; 32 * 1024];
    for (sum, cap) in sections.iter_mut().zip([FLAG_CAP, ENTITY_CAP, WORLD_CAP]) {
        let mut prefix = [0; 4];
        f.read_exact(&mut prefix)?;
        let len = check_length(u32::from_le_bytes(prefix) as u64, cap)?;
        f.read_exact(&mut prefix)?;
        if len < 5 || u32::from_le_bytes(prefix) as usize > cap {
            return Err(invalid("Host history record exceeds decoded limit"));
        }
        let mut rest = len - 4;
        if staged {
            f.seek(SeekFrom::Current(rest as i64))?;
            f.read_exact(sum)?;
        } else {
            let mut sha = Context::new(&SHA256);
            sha.update(&prefix);
            while rest != 0 {
                let size = rest.min(buf.len());
                f.read_exact(&mut buf[..size])?;
                sha.update(&buf[..size]);
                rest -= size;
            }
            f.read_exact(sum)?;
            if sha.finish().as_ref() != sum.as_slice() {
                return Err(invalid("Damaged checkpoint cannot replace host history"));
            }
        }
    }
    eof(f)?;
    Ok(Record { identity, sections })
}

fn archive(root: &Path, name: &str, source: &mut File, expected: &Record) -> io::Result<()> {
    let path = root.join(name);
    if let Some(mut previous) = open(&path)? {
        let old = record(&mut previous, false)?;
        if old == *expected {
            return Ok(()); // retry after a crash before CURRENT was replaced
        }
        if name == RETIRED {
            archive(root, OLDER, &mut previous, &old)?;
        }
    }
    let size = source.stream_position()?;
    source.rewind()?;
    let mut tmp = NamedTempFile::new_in(root)?;
    let out = tmp.as_file_mut();
    if io::copy(&mut source.take(size), out)? != size || record(out, false)? != *expected {
        return Err(invalid("Host checkpoint changed during archival"));
    }
    out.sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}

pub(super) fn retain(root: &Path, current: &mut File, next: &mut File) -> io::Result<()> {
    let prior = record(current, false)?;
    next.rewind()?;
    let same_world = Header::read(next)? == prior.identity;
    if same_world && record(next, true)? == prior {
        return Ok(()); // common disconnect followed by proxy drop
    }
    let slot = if same_world { PREVIOUS } else { RETIRED };
    archive(root, slot, current, &prior)
}
