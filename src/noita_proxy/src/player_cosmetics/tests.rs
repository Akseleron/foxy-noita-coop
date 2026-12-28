use super::{PlayerPngDesc, SpriteCache, files::prepare};
use crate::{PlayerAppearance, integrity::sha256, net::omni::OmniPeerId};
use std::{fs, io, path::Path, time::Instant};

const PLAYER: &str = "files/system/player";
const SHEET: &str = "files/system/player/unmodified.png";
const TMP: &str = "files/system/player/tmp";
const UV: &str = "data/generated/sprite_uv_maps";

fn fixture(root: &Path) -> io::Result<()> {
    fs::create_dir_all(root.join(PLAYER))?;
    fs::create_dir_all(root.join(UV))?;
    macro_rules! copy {
        ($folder:literal,$($file:literal),+) => {{
            fs::create_dir_all(root.join($folder))?;
            $(fs::write(root.join($folder).join($file),include_bytes!(concat!("../../../../Noita/mods/quant.ew/",$folder,"/",$file)))?;)+
        }}
    }
    copy!(
        "files/system/player",
        "unmodified.png",
        "unmodified_lukki.png",
        "unmodified.xml",
        "unmodified_arm.xml",
        "unmodified_base.xml",
        "unmodified_lukki.xml",
        "unmodified_cape.xml",
        "player_uv.png",
        "knee.png",
        "limb_a.png",
        "limb_b.png",
        "head.png",
        "left_hand.png",
        "left_arm.png",
        "left_thigh.png",
        "right_hand.png",
        "right_arm.png",
        "right_thigh.png",
        "torso.png"
    );
    copy!("files/system/map", "icon.png");
    copy!("files/resource/sprites", "cursor.png");
    copy!("files/system/player_arrows", "arrow_host.png", "arrow.png");
    copy!("files/system/player_ping", "arrow.png");
    prepare(root, &root.join(SHEET), [false; 3]).map(drop)
}

fn digest(tmp: &Path, id: OmniPeerId) -> io::Result<String> {
    let mut list = Vec::new();
    for file in fs::read_dir(tmp)? {
        let file = file?;
        let name = file.file_name().to_string_lossy().to_string();
        if name.starts_with(&id.as_hex()) {
            list.push(format!("{name} {}\n", sha256(&fs::read(file.path())?)));
        }
    }
    list.sort();
    assert_eq!(list.len(), 27);
    Ok(sha256(list.concat().as_bytes()))
}

#[test]
fn archived_appearances_are_identical_and_repeated_packets_skip_rendering() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fixture(root)?;
    let tmp = root.join(TMP);
    let mut cache = SpriteCache::default();
    let desc = PlayerPngDesc::default();
    let host = OmniPeerId(0);
    let guest = OmniPeerId(1);
    let cold = Instant::now();
    assert_eq!(
        cache.apply(root, host, desc, true)?.unwrap().dimensions(),
        (7, 16)
    );
    let warm = Instant::now();
    // With no new palette a second player reuses the already encoded PNGs.
    fs::rename(root.join(SHEET), root.join("temporarily-hidden"))?;
    assert!(cache.apply(root, guest, desc, false)?.is_some());
    let repeat = Instant::now();
    for _ in 0..10_000 {
        assert!(cache.apply(root, guest, desc, false)?.is_none());
    }
    println!(
        "Cold {:?}, second player {:?}, 10000 repeats {:?}",
        warm - cold,
        repeat - warm,
        repeat.elapsed()
    );
    // SHA-256 over sorted "<name> <file SHA256>\n" from both real proxies
    // of room-ufhlehhx, captured with the previous renderer.
    assert_eq!(
        digest(&tmp, host)?,
        "e1f63fd8234a4e53d3847268f2987ad3ae8817fa22642dd08af7934c8a9a93e9"
    );
    assert_eq!(
        digest(&tmp, guest)?,
        "b110ec85b476ca0ce6b512a59f1c712aedf339c5f82e0209a48f5ce04a3dd8ec"
    );
    cache.keep_local(host);
    assert!(cache.apply(root, host, desc, true)?.is_none());
    assert!(cache.apply(root, guest, desc, false)?.is_some());
    cache.forget(guest);
    assert!(cache.apply(root, guest, desc, false)?.is_some());
    assert!(cache.apply(root, guest, desc, true)?.is_some());
    Ok(())
}

#[test]
fn late_write_failure_and_bad_png_do_not_publish_truncated_sprites() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fixture(root)?;
    let tmp = root.join(TMP);
    let peer = OmniPeerId(7);
    let mut cache = SpriteCache::default();
    let desc = PlayerPngDesc::default();
    let mut next = desc;
    next.colors.player_main = [255.0, 0.0, 0.0, 255.0];
    next.cosmetics[0] = true;
    next.invert_border = true;
    let block = tmp.join(format!("{}_base.xml", peer.as_hex()));
    let image = tmp.join(format!("{}.png", peer.as_hex()));
    fs::write(&image, b"previous")?;
    fs::create_dir(&block)?;
    assert!(cache.apply(root, peer, desc, false).is_err());
    assert_eq!(fs::read(&image)?, b"previous");
    assert_eq!(fs::read_dir(&tmp)?.count(), 6);
    fs::remove_dir(&block)?;
    assert!(cache.apply(root, peer, desc, false)?.is_some());
    let before = digest(&tmp, peer)?;
    let sheet = fs::read(root.join(SHEET))?;
    fs::write(root.join(SHEET), b"invalid")?;
    assert!(cache.apply(root, peer, next, false).is_err());
    assert_eq!(digest(&tmp, peer)?, before);
    fs::write(root.join(SHEET), sheet)?;
    assert!(cache.apply(root, peer, next, false)?.is_some());
    assert_ne!(before, digest(&tmp, peer)?);
    let xml = fs::read_to_string(&block)?;
    assert!(xml.contains(r#"player_hat2.xml" _enabled="1""#));
    assert!(!xml.contains("MARKER_"));
    Ok(())
}

#[test]
fn cleanup_owns_only_generated_files_and_preserves_unrelated_content() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fixture(root)?;
    let tmp = root.join(TMP);
    let keep = [
        "another skin.png",
        "0000000000000000_custom.xml",
        "foxy_skin_a_01.png",
        "foxy_skin_0000000000000001_2_3_49.xml",
        "foxy_skin_0000000000000001_2_3_1.lua",
        "ааааааааа.png",
        "000000000000000а.png",
    ];
    let stale = [
        "foxy_skin_0000000000000001_2_3_48.xml",
        "foxy_skin_0000000000000001_2_3_48_hot.png",
        "0000000000000000_arm.xml",
    ];
    for name in keep.into_iter().chain(stale) {
        fs::write(tmp.join(name), b"content")?;
    }
    fs::create_dir(tmp.join("private"))?;
    fs::write(tmp.join("private/avatar.png"), b"art")?;
    let note = "mods.quant.ew.files.system.local_health.notplayer.notplayer.png";
    fs::write(root.join(UV).join(note), b"static")?;
    let generated = "mods.quant.ew.files.system.player.tmp.0000000000000000.png";
    fs::write(root.join(UV).join(generated), b"old")?;
    prepare(root, &root.join(SHEET), [true, false, true])?;
    for name in keep {
        assert_eq!(fs::read(tmp.join(name))?, b"content");
    }
    for name in stale {
        assert!(!tmp.join(name).exists());
    }
    assert_eq!(fs::read(tmp.join("private/avatar.png"))?, b"art");
    assert_eq!(fs::read(root.join(UV).join(note))?, b"static");
    assert!(!root.join(UV).join(generated).exists());
    assert!(!tmp.join("no_crown").exists());
    assert!(tmp.join("no_amulet").exists());
    assert!(!tmp.join("no_amulet_gem").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn linked_tmp_or_output_rejected_before_removing_markers() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fixture(root)?;
    let tmp = root.join(TMP);
    let destination = root.join("other");
    fs::write(&destination, b"other")?;
    symlink(
        &destination,
        tmp.join("foxy_skin_0000000000000001_0_43_1.png"),
    )?;
    assert!(prepare(root, &root.join(SHEET), [true; 3]).is_err());
    assert_eq!(fs::read(&destination)?, b"other");
    assert!(tmp.join("no_crown").exists());
    fs::rename(&tmp, root.join("keep"))?;
    symlink(root.join("keep"), &tmp)?;
    assert!(prepare(root, &root.join(SHEET), [true; 3]).is_err());
    assert!(tmp.join("no_crown").exists());
    Ok(())
}

#[test]
fn both_entry_points_use_selected_unlocked_cosmetics() -> io::Result<()> {
    let save = tempfile::tempdir()?;
    let path = Some(save.path().to_path_buf());
    let flags = save.path().join("save00/persistent/flags");
    fs::create_dir_all(&flags)?;
    let mut appearance = PlayerAppearance::default();
    assert_eq!(appearance.create_png_desc(None).cosmetics, [false; 3]);
    assert_eq!(
        appearance.create_png_desc(path.clone()).cosmetics,
        [false; 3]
    );
    fs::write(flags.join("secret_hat"), "")?;
    fs::write(flags.join("secret_amulet_gem"), "")?;
    assert_eq!(
        appearance.create_png_desc(path.clone()).cosmetics,
        [true, false, true]
    );
    appearance.cosmetics.2 = false;
    assert_eq!(
        appearance.create_png_desc(path).cosmetics,
        [true, false, false]
    );
    Ok(())
}

#[test]
fn second_proxy_cannot_reset_an_active_cache_and_saved_markers_follow_gui() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fixture(root)?;
    let lease = prepare(root, &root.join(SHEET), [true, false, false])?;
    let tmp = root.join(TMP);
    let player = tmp.join("0000000000000000_arm.png");
    fs::write(&player, b"active")?;
    assert!(prepare(root, &root.join(SHEET), [false; 3]).is_err());
    assert_eq!(fs::read(&player)?, b"active");
    assert!(!tmp.join("no_crown").exists());
    super::set_markers(root, [false, true, false])?;
    assert!(tmp.join("no_crown").is_file());
    assert!(!tmp.join("no_amulet").exists());
    drop(lease);
    let _next = prepare(root, &root.join(SHEET), [true; 3])?;
    assert!(!player.exists());
    Ok(())
}
