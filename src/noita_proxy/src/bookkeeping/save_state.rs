//! Host-only recovery. Ignore orphaned legacy stores and never remove the
//! directory supplied as --save-state-path, even when it contains no save.
use super::checkpoint::{self as disk, CURRENT, ENTITY_CAP, FLAG_CAP, Header, Kind, WORLD_CAP};
use crate::net::{RunInfo, RunSequence};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tracing::{error, warn};

pub trait SaveStateEntry: bitcode::Encode + bitcode::DecodeOwned {
    const FILENAME: &'static str;
    fn consistent(&self) -> bool {
        true
    }
}

#[derive(Default)]
struct Writer {
    started: bool,
    active: Option<(u64, u16)>,
    generation: u16,
}

#[derive(Clone)]
pub struct SaveState {
    path: PathBuf,
    writer: Arc<Mutex<Writer>>,
    issue: Arc<Mutex<Option<String>>>,
}

impl SaveState {
    pub(crate) fn new(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_owned();
        if let Err(e) = fs::create_dir_all(&path) {
            warn!("Could not create proxy save directory: {e}");
        }
        Self {
            path,
            writer: Default::default(),
            issue: Default::default(),
        }
    }

    pub(crate) fn report(&self, result: io::Result<()>) {
        if let Err(e) = result {
            error!("Host checkpoint failed: {e}");
            *self.issue.lock().unwrap() = Some(e.to_string());
        }
    }
    pub(crate) fn issue(&self) -> Option<String> {
        self.issue.lock().unwrap().clone()
    }

    fn header(&self) -> io::Result<Option<Header>> {
        disk::directory(&self.path)?;
        disk::open(&self.path.join(CURRENT))?
            .map(|mut file| Header::read(&mut file))
            .transpose()
    }

    fn legacy_identity(&self) -> io::Result<Option<(RunInfo, Option<RunSequence>)>> {
        let Some(info) = disk::legacy::<RunInfo>(&self.path, 1024)? else {
            return Ok(None);
        };
        let seq = disk::legacy::<RunSequence>(&self.path, 1024)?;
        if seq.as_ref().is_some_and(|s| s.seed != info.seed) {
            return Err(disk::invalid("Legacy run and seed checkpoints disagree"));
        }
        Ok(Some((info, seq)))
    }

    fn identity(&self) -> io::Result<Option<(RunInfo, Option<RunSequence>)>> {
        match self.header()? {
            None => self.legacy_identity(),
            Some(Header {
                kind: Kind::Empty, ..
            }) => Ok(None),
            Some(h) => Ok(Some((
                RunInfo { seed: h.seed },
                Some(RunSequence {
                    seed: h.seed,
                    world_num: h.run,
                }),
            ))),
        }
    }

    pub(crate) fn seed_info(&self) -> (Option<RunInfo>, Option<RunSequence>) {
        match self.identity() {
            Ok(Some((r, s))) => (Some(r), s),
            Ok(None) => (None, None),
            Err(e) => {
                // Resume will return the error before accepting any local game.
                error!("Unreadable proxy checkpoint: {e}");
                (None, None)
            }
        }
    }

    pub(crate) fn has_savestate(&self) -> bool {
        !matches!(self.identity(), Ok(None))
    }

    /// The caller loads all three or none, before exposing a TCP endpoint.
    pub(crate) fn restore<A, B, C>(&self, seed: u64, run: u16) -> io::Result<(u16, (A, B, C))>
    where
        A: SaveStateEntry + Default,
        B: SaveStateEntry + Default,
        C: SaveStateEntry + Default,
    {
        let _guard = self.writer.lock().unwrap();
        disk::directory(&self.path)?;
        let mut generation = 0;
        let (a, b, c): (A, B, C) = if let Some(mut file) = disk::open(&self.path.join(CURRENT))? {
            let h = Header::read(&mut file)?;
            if h.kind != Kind::Full || (h.seed, h.run) != (seed, run) {
                return Ok(Default::default());
            }
            generation = h.generation;
            let flags = disk::read_section(&mut file, FLAG_CAP)?;
            let entities = disk::read_section(&mut file, ENTITY_CAP)?;
            let chunks = disk::read_section(&mut file, WORLD_CAP)?;
            disk::eof(&mut file)?;
            (flags, entities, chunks)
        } else {
            let Some((info, seq)) = self.legacy_identity()? else {
                return Ok(Default::default());
            };
            if info.seed != seed || seq.is_some_and(|s| s.world_num != run) {
                return Ok(Default::default());
            }
            // v4.17 wrote three independent files. All absent is a seed-only
            // save. Do not mix a partial set with invented default data.
            match (
                disk::legacy(&self.path, FLAG_CAP)?,
                disk::legacy(&self.path, ENTITY_CAP)?,
                disk::legacy(&self.path, WORLD_CAP)?,
            ) {
                (Some(a), Some(b), Some(c)) => (a, b, c),
                (None, None, None) => return Ok(Default::default()),
                _ => return Err(disk::invalid("Incomplete legacy host checkpoint")),
            }
        };
        if !a.consistent() || !b.consistent() || !c.consistent() {
            return Err(disk::invalid("Invalid host snapshot contents"));
        }
        Ok((generation, (a, b, c)))
    }

    pub(crate) fn mark_game_started(&self) {
        self.writer.lock().unwrap().started = true;
    }

    /// Record the real run identity, preserving a previously completed
    /// checkpoint for an unchanged seed and world. Return true when a migration
    /// or in-place seed correction should include the current stores now.
    pub(crate) fn begin(&self, seed: u64, run: u16) -> io::Result<bool> {
        let mut writer = self.writer.lock().unwrap();
        if !writer.started {
            return Ok(false);
        }
        let last = writer.active.take();
        let prior = self.header()?;
        let migration = prior.is_none()
            && self
                .legacy_identity()?
                .is_some_and(|(r, s)| r.seed == seed && s.is_none_or(|s| s.world_num == run));
        let correction = last.is_some_and(|(old, n)| old != seed && n == run);
        let same = prior.is_some_and(|h| h.kind != Kind::Empty && (h.seed, h.run) == (seed, run));
        let complete = migration || correction;
        // A seed correction keeps the in-memory stores. A fresh run does
        // not inherit the NG+ count, even when its seed is identical.
        if !correction {
            writer.generation = prior.filter(|_| same).map_or(0, |h| h.generation);
        }
        if !same && !complete {
            // Publish a seed-only identity while waiting for a full, clean
            // checkpoint. A restarted proxy can no longer read the prior world.
            let h = Header {
                kind: Kind::Seed,
                seed,
                run,
                generation: 0,
            };
            disk::commit(&self.path, |f| h.write(f))?;
        }
        writer.active = Some((seed, run));
        Ok(complete)
    }

    /// Only called after the local engine confirms this map. Held in the
    /// same writer as the run ID so no subsequent save can silently regress.
    pub(crate) fn enter_biome(&self, generation: u16) {
        let mut writer = self.writer.lock().unwrap();
        if writer.active.is_some() {
            writer.generation = writer.generation.max(generation);
        }
    }

    pub(crate) fn store<A: SaveStateEntry, B: SaveStateEntry, C: SaveStateEntry>(
        &self,
        a: &A,
        b: &B,
        c: &C,
    ) -> io::Result<()> {
        let writer = self.writer.lock().unwrap();
        let Some((seed, run)) = writer.active else {
            return Ok(());
        };
        if !a.consistent() || !b.consistent() || !c.consistent() {
            return Err(disk::invalid("Invalid state cannot replace a checkpoint"));
        }
        let started = std::time::Instant::now();
        disk::commit(&self.path, |file| {
            Header {
                kind: Kind::Full,
                seed,
                run,
                generation: writer.generation,
            }
            .write(file)?;
            disk::write_section(file, a, FLAG_CAP)?;
            disk::write_section(file, b, ENTITY_CAP)?;
            disk::write_section(file, c, WORLD_CAP)
        })?;
        tracing::info!(
            seed,
            run,
            generation = writer.generation,
            elapsed_ms = started.elapsed().as_millis(),
            "Host checkpoint committed"
        );
        Ok(())
    }

    pub(crate) fn finish(&self) {
        *self.writer.lock().unwrap() = Writer::default();
    }

    pub(crate) fn reset(&self) -> io::Result<()> {
        self.reset_checked(None)
    }

    /// Automatic game-over must describe the currently attached world.
    /// A GUI reset is a separate, explicitly confirmed action.
    pub(crate) fn end_attached(&self, seed: u64, run: u16, generation: u16) -> io::Result<()> {
        self.reset_checked(Some((seed, run, generation)))
    }

    pub(crate) fn first_capture_needed(
        &self,
        seed: u64,
        run: u16,
        generation: u16,
    ) -> io::Result<bool> {
        let mut writer = self.writer.lock().unwrap();
        self.check_active(&mut writer, (seed, run, generation))
    }

    fn check_active(&self, writer: &mut Writer, expected: (u64, u16, u16)) -> io::Result<bool> {
        let (seed, run, generation) = expected;
        if writer.active != Some((seed, run)) || writer.generation != generation {
            return Err(disk::invalid("No matching active host world for game over"));
        }
        let header = self.header();
        if let Ok(Some(h)) = header
            && (h.seed, h.run) == (seed, run)
            && (h.kind == Kind::Seed || (h.kind == Kind::Full && h.generation == generation))
        {
            return Ok(h.kind == Kind::Seed);
        }
        // This is our writer but the profile changed. Never let the later
        // disconnect/Drop replace another instance's world.
        *writer = Writer::default();
        Err(disk::invalid(
            "Host checkpoint changed or unreadable, saving suspended",
        ))
    }

    fn reset_checked(&self, expected: Option<(u64, u16, u16)>) -> io::Result<()> {
        let mut writer = self.writer.lock().unwrap();
        if let Some(identity) = expected {
            self.check_active(&mut writer, identity)?;
        }
        disk::directory(&self.path)?;
        let legacy = self.header()?.is_none() && self.legacy_identity()?.is_some();
        let h = Header {
            kind: Kind::Empty,
            seed: 0,
            run: 0,
            generation: 0,
        };
        if let Err(error) = disk::commit(&self.path, |f| h.write(f)) {
            // A failed manual reset has not yet signalled the game. Keep
            // its writer while the exact same world is still current.
            if expected.is_some()
                || !matches!(self.header(), Ok(Some(saved))
                if saved.kind != Kind::Empty && writer.active == Some((saved.seed,saved.run))
                && (saved.kind==Kind::Seed || saved.generation==writer.generation))
            {
                *writer = Writer::default();
                return Err(io::Error::new(
                    error.kind(),
                    format!("Host saving suspended: {error}"),
                ));
            }
            return Err(error);
        }
        *writer = Writer::default();
        // Never delete arbitrary input paths or a legacy user's data.
        // Archive the old marker after committing the v5 tombstone.
        if legacy {
            let marker = format!("{}.bit", RunInfo::FILENAME);
            let dir = tempfile::Builder::new()
                .prefix("legacy-")
                .tempdir_in(&self.path)?
                .keep();
            fs::rename(self.path.join(&marker), dir.join(marker))?;
        }
        Ok(())
    }

    // Test helpers for generating the exact old v4.17 on-disk contract.
    #[cfg(test)]
    pub(crate) fn load<D: SaveStateEntry>(&self) -> Option<D> {
        disk::legacy(&self.path, WORLD_CAP).unwrap()
    }
    #[cfg(test)]
    pub(crate) fn save_atomic<D: SaveStateEntry>(&self, data: &D) {
        if !self.writer.lock().unwrap().started {
            return;
        }
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.path).unwrap();
        tmp.write_all(&lz4_flex::compress_prepend_size(&bitcode::encode(data)))
            .unwrap();
        tmp.as_file().sync_all().unwrap();
        tmp.persist(self.path.join(format!("{}.bit", D::FILENAME)))
            .unwrap();
    }
}
#[cfg(test)]
mod seed_checkpoint_test {
    use super::*;

    #[test]
    fn run_seed_is_recoverable_before_proxy_drop_and_reset_clears_it() {
        let path = std::env::temp_dir().join(format!("ew-seed-checkpoint-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        let active = SaveState::new(&path);
        active.save_atomic(&RunInfo { seed: 42 });
        assert!(!active.has_savestate());
        assert!(!path.join("run_info_v2.bit").exists());
        active.mark_game_started();
        active.save_atomic(&RunInfo { seed: 3068144630 });
        let restarted = SaveState::new(&path);
        assert!(restarted.has_savestate());
        assert_eq!(restarted.load::<RunInfo>().unwrap().seed, 3068144630);
        active.save_atomic(&RunInfo { seed: 7 });
        assert_eq!(restarted.load::<RunInfo>().unwrap().seed, 7);
        active.reset().unwrap();
        active.save_atomic(&RunInfo { seed: 7 });
        assert!(!path.join("run_info_v2.bit").exists());
        fs::remove_dir_all(&path).unwrap();
    }
}

#[cfg(test)]
#[path = "save_state_tests.rs"]
mod group_tests;
