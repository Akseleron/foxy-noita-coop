use super::*;
use bitcode::{Decode, Encode};
use std::io::Write;

#[derive(Debug, Default, PartialEq, Encode, Decode)]
struct Flags(u32);
#[derive(Debug, Default, PartialEq, Encode, Decode)]
struct Entities(Vec<u8>);
#[derive(Debug, Default, PartialEq, Encode, Decode)]
struct Terrain(String);
impl SaveStateEntry for Flags {
    const FILENAME: &'static str = "flags";
}
impl SaveStateEntry for Entities {
    const FILENAME: &'static str = "des_entity_storage";
}
impl SaveStateEntry for Terrain {
    const FILENAME: &'static str = "world_chunks";
    fn consistent(&self) -> bool {
        self.0 != "impossible"
    }
}

type Group = (Flags, Entities, Terrain);
fn data() -> Group {
    (
        Flags(491),
        Entities(vec![0, 12, 84, 255]),
        Terrain("world:two".into()),
    )
}
fn restore(s: &SaveState) -> io::Result<Group> {
    Ok(s.restore(18, 3)?.1)
}

#[test]
fn startup_and_reset_leave_unrelated_files_and_orphaned_chunks_alone() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    fs::create_dir(dir.path().join("unrelated"))?;
    let paths = [
        "unrelated/keep",
        "important.bit",
        "world_chunks.bit",
        "flags.bit.tmp",
    ];
    for name in paths {
        fs::write(dir.path().join(name), b"keep")?;
    }
    let s = SaveState::new(dir.path());
    assert!(!s.has_savestate());
    assert_eq!(restore(&s)?, Group::default());
    assert_eq!(fs::read_dir(dir.path())?.count(), 4);
    s.reset()?;
    for name in paths {
        assert_eq!(fs::read(dir.path().join(name))?, b"keep");
    }
    Ok(())
}

#[test]
fn atomic_restart_same_seed_next_world_and_unstarted_drop() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = SaveState::new(dir.path());
    let (a, b, c) = data();
    s.begin(18, 3)?;
    s.store(&a, &b, &c)?;
    assert!(!s.has_savestate());
    s.mark_game_started();
    assert!(!s.begin(18, 3)?);
    let restarted = SaveState::new(dir.path());
    let (r, seq) = restarted.seed_info();
    assert_eq!((r.unwrap().seed, seq.unwrap().world_num), (18, 3));
    assert_eq!(restore(&restarted)?, Group::default());
    s.store(&a, &b, &c)?;
    assert_eq!(restore(&restarted)?, data());
    s.finish();
    s.store(&Flags(33), &b, &c)?;
    assert_eq!(restore(&restarted)?, data());
    assert_eq!(
        restarted.restore::<Flags, Entities, Terrain>(18, 4)?.1,
        Group::default()
    );
    assert_eq!(
        restarted.restore::<Flags, Entities, Terrain>(19, 3)?.1,
        Group::default()
    );
    restarted.mark_game_started();
    restarted.begin(18, 3)?;
    assert_eq!(restore(&restarted)?, data());
    assert!(restarted.begin(24, 3)?);
    restarted.store(&a, &b, &c)?;
    assert_eq!(restore(&restarted)?, Group::default());
    assert_eq!(
        restarted.restore::<Flags, Entities, Terrain>(24, 3)?.1,
        data()
    );
    restarted.reset()?;
    restarted.store(&a, &b, &c)?;
    assert!(!s.has_savestate());
    restarted.mark_game_started();
    restarted.begin(18, 3)?;
    assert_eq!(restore(&restarted)?, Group::default());
    Ok(())
}

#[test]
fn no_partial_group_after_write_failure_or_corrupt_record() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = SaveState::new(dir.path());
    let (a, b, c) = data();
    s.mark_game_started();
    s.begin(18, 3)?;
    s.store(&a, &b, &c)?;
    let path = dir.path().join(CURRENT);
    let bytes = fs::read(&path)?;
    assert!(
        disk::commit(dir.path(), |f| {
            Header {
                kind: Kind::Full,
                seed: 18,
                run: 3,
                generation: 0,
            }
            .write(f)?;
            disk::write_section(f, &Flags(22), FLAG_CAP)?;
            Err(io::Error::other("volume unavailable"))
        })
        .is_err()
    );
    assert!(s.store(&a, &b, &Terrain("impossible".into())).is_err());
    assert_eq!(fs::read(&path)?, bytes);
    assert_eq!(restore(&s)?, data());
    for end in 0..bytes.len() {
        fs::write(&path, &bytes[..end])?;
        assert!(
            restore(&s).is_err(),
            "accepted truncated checkpoint of {end} bytes"
        );
    }
    let mut broken = bytes.clone();
    for i in 0..bytes.len() {
        broken[i] ^= 1;
        fs::write(&path, &broken)?;
        assert!(restore(&s).is_err(), "accepted changed byte {i}");
        broken[i] ^= 1;
    }
    broken.push(1);
    fs::write(&path, &broken)?;
    assert!(restore(&s).is_err());
    fs::write(&path, &bytes)?;
    assert_eq!(restore(&s)?, data());
    Ok(())
}

#[test]
fn bounded_lengths_and_semantically_invalid_content_fail_closed() -> io::Result<()> {
    for impossible in [true, false] {
        // A broken Full now prevents replacement. Exercise the second
        // independent corruption case without overwriting the first one.
        let dir = tempfile::tempdir()?;
        let s = SaveState::new(dir.path());
        disk::commit(dir.path(), |f| {
            Header {
                kind: Kind::Full,
                seed: 18,
                run: 3,
                generation: 0,
            }
            .write(f)?;
            if impossible {
                f.write_all(&u32::MAX.to_le_bytes())?;
            } else {
                let (a, b, _) = data();
                disk::write_section(f, &a, FLAG_CAP)?;
                disk::write_section(f, &b, ENTITY_CAP)?;
                disk::write_section(f, &Terrain("impossible".into()), WORLD_CAP)?;
            }
            Ok(())
        })?;
        assert!(restore(&s).is_err());
    }
    let tmp = tempfile::tempdir()?;
    fs::write(tmp.path().join("run_info_v2.bit"), [255; 8])?;
    assert!(restore(&SaveState::new(tmp.path())).is_err());
    Ok(())
}

#[test]
fn v417_requires_complete_matching_group_and_migrates_without_touching_source() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = SaveState::new(dir.path());
    let (a, b, c) = data();
    s.mark_game_started();
    s.save_atomic(&RunInfo { seed: 18 });
    s.save_atomic(&RunSequence {
        seed: 18,
        world_num: 3,
    });
    s.save_atomic(&a);
    assert!(restore(&s).is_err());
    s.save_atomic(&b);
    s.save_atomic(&c);
    assert_eq!(restore(&s)?, data());
    let path = dir.path().join("des_entity_storage.bit");
    let original = fs::read(&path)?;
    assert!(s.begin(18, 3)?);
    s.store(&a, &b, &c)?;
    assert_eq!(fs::read(&path)?, original);
    fs::write(path, b"stale legacy data")?;
    assert_eq!(restore(&s)?, data());
    s.reset()?;
    assert_eq!(restore(&s)?, Group::default());
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuse_a_linked_save_or_unrelated_named_file() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let other = tempfile::tempdir()?;
    let marker = other.path().join("unrelated");
    fs::write(&marker, b"precious")?;
    let dst = dir.path().join(CURRENT);
    std::os::unix::fs::symlink(&marker, &dst)?;
    let s = SaveState::new(dir.path());
    assert!(s.reset().is_err());
    s.mark_game_started();
    assert!(s.begin(18, 3).is_err());
    assert_eq!(fs::read(&marker)?, b"precious");
    fs::remove_file(&dst)?;
    fs::write(&dst, b"unrelated user data")?;
    assert!(s.reset().is_err());
    assert_eq!(fs::read(&dst)?, b"unrelated user data");
    Ok(())
}

#[test]
fn generation_is_part_of_a_verified_host_group_not_an_independent_hint() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join(CURRENT);
    let s = SaveState::new(dir.path());
    let (a, b, c) = data();
    s.mark_game_started();
    s.begin(18, 3)?;
    s.store(&a, &b, &c)?;
    assert_eq!(&fs::read(&path)?[..8], b"FEWSAVE1");
    s.enter_biome(3);
    s.enter_biome(1);
    // Disk still describes the initial world until the whole new group commits.
    let load = |store: &SaveState, seed, run| store.restore::<Flags, Entities, Terrain>(seed, run);
    assert_eq!(load(&s, 18, 3)?, (0, data()));
    s.store(&a, &b, &c)?;
    let bytes = fs::read(&path)?;
    assert_eq!(&bytes[..8], b"FEWSAVE2");
    assert_eq!(&bytes[19..21], &[3, 0]);
    assert_eq!(load(&s, 18, 3)?, (3, data()));
    for index in [7, 19, 20, 21, bytes.len() - 1] {
        let mut edited = bytes.clone();
        edited[index] ^= 1;
        fs::write(&path, edited)?;
        assert!(load(&s, 18, 3).is_err());
    }
    fs::write(&path, &bytes)?;
    let cold = SaveState::new(dir.path());
    cold.mark_game_started();
    cold.begin(18, 3)?;
    cold.store(&a, &b, &c)?;
    assert_eq!(load(&cold, 18, 3)?, (3, data()));
    assert!(cold.begin(44, 3)?);
    cold.store(&a, &b, &c)?;
    assert_eq!(load(&cold, 44, 3)?, (3, data()));
    assert!(!cold.begin(44, 4)?);
    cold.store(&a, &b, &c)?;
    assert_eq!(load(&cold, 44, 4)?, (0, data()));
    assert_eq!(&fs::read(&path)?[..8], b"FEWSAVE1");
    Ok(())
}

#[test]
fn end_requires_writer_and_keeps_last_full_for_manual_recovery() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = SaveState::new(dir.path());
    let (a, b, c) = data();
    let current = dir.path().join(CURRENT);
    let retired = dir.path().join("foxy_retired_v1.bin");
    let previous = dir.path().join("foxy_prev_v1.bin");
    assert!(s.end_attached(18, 3, 0).is_err());
    s.mark_game_started();
    s.begin(18, 3)?;
    s.store(&a, &b, &c)?;
    let first = fs::read(&current)?;
    s.store(&Flags(999), &b, &c)?;
    s.store(&Flags(999), &b, &c)?;
    assert_eq!(fs::read(&previous)?, first);
    let last = fs::read(&current)?;
    for (seed, run, ng) in [(19, 3, 0), (18, 4, 0), (18, 3, 1)] {
        assert!(s.end_attached(seed, run, ng).is_err());
        assert_eq!(fs::read(&current)?, last);
        assert!(!retired.exists());
    }
    s.end_attached(18, 3, 0)?;
    assert!(!s.has_savestate());
    assert_eq!(restore(&s)?, Group::default());
    assert_eq!(fs::read(&retired)?, last);
    assert!(s.end_attached(18, 3, 0).is_err());
    s.reset()?;
    s.mark_game_started();
    s.begin(18, 4)?;
    s.end_attached(18, 4, 0)?;
    assert_eq!(fs::read(&retired)?, last);
    assert!(!dir.path().join("foxy_retired_old_v1.bin").exists());
    let export = tempfile::tempdir()?;
    fs::copy(retired, export.path().join(CURRENT))?;
    assert_eq!(restore(&SaveState::new(export.path()))?, (Flags(999), b, c));
    Ok(())
}

#[test]
fn archive_rotation_distinguishes_biomes_and_survives_interrupted_reset() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = SaveState::new(dir.path());
    let (a, b, c) = data();
    let current = dir.path().join(CURRENT);
    let retired = dir.path().join("foxy_retired_v1.bin");
    let older = dir.path().join("foxy_retired_old_v1.bin");
    s.mark_game_started();
    s.begin(18, 3)?;
    s.store(&a, &b, &c)?;
    let first = fs::read(&current)?;
    s.enter_biome(1);
    s.store(&a, &b, &c)?;
    let second = fs::read(&current)?;
    assert_eq!(fs::read(&retired)?, first);
    s.end_attached(18, 3, 1)?;
    assert_eq!(fs::read(&retired)?, second);
    assert_eq!(fs::read(&older)?, first);
    // Replay the disk state immediately before the final atomic swap.
    fs::write(&current, &second)?;
    s.reset()?;
    assert_eq!(fs::read(&older)?, first);
    assert_eq!(fs::read(&retired)?, second);
    assert!(!s.has_savestate());
    Ok(())
}

#[test]
fn archival_failure_preserves_full_and_never_overwrites_an_unknown_file() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = SaveState::new(dir.path());
    let (a, b, c) = data();
    let current = dir.path().join(CURRENT);
    let retired = dir.path().join("foxy_retired_v1.bin");
    s.mark_game_started();
    s.begin(18, 3)?;
    s.store(&a, &b, &c)?;
    let full = fs::read(&current)?;
    fs::write(&retired, b"unrelated")?;
    assert!(s.end_attached(18, 3, 0).is_err());
    s.store(&Flags(0), &b, &c)?;
    assert_eq!(fs::read(&current)?, full);
    assert_eq!(fs::read(&retired)?, b"unrelated");
    assert_eq!(restore(&s)?, data());
    fs::write(&retired, &full)?;
    let mut broken = full.clone();
    *broken.last_mut().unwrap() ^= 1;
    fs::write(&current, &broken)?;
    assert!(s.reset().is_err());
    assert_eq!(fs::read(&retired)?, full);
    assert_eq!(fs::read(&current)?, broken);
    Ok(())
}

#[test]
fn active_run_check_disarms_drop_after_external_reset_but_not_stale_local_messages()
-> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = SaveState::new(dir.path());
    let (a, b, c) = data();
    s.mark_game_started();
    s.begin(18, 3)?;
    assert!(s.first_capture_needed(18, 3, 0)?);
    assert!(s.end_attached(18, 4, 0).is_err());
    s.store(&a, &b, &c)?;
    assert!(!s.first_capture_needed(18, 3, 0)?);
    let other = SaveState::new(dir.path());
    other.reset()?;
    assert!(s.end_attached(18, 3, 0).is_err());
    s.store(&a, &b, &c)?;
    assert!(!other.has_savestate());
    Ok(())
}

#[test]
fn failed_manual_reset_keeps_the_running_world_writable() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = SaveState::new(dir.path());
    let (a, b, c) = data();
    s.mark_game_started();
    s.begin(18, 3)?;
    s.store(&a, &b, &c)?;
    fs::write(dir.path().join("foxy_retired_v1.bin"), b"occupied")?;
    assert!(s.reset().is_err());
    s.store(&Flags(7), &b, &c)?;
    assert_eq!(restore(&s)?, (Flags(7), b, c));
    Ok(())
}
