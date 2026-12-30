#![cfg_attr(windows, windows_subsystem = "windows")]
//! One local installation path on both supported platforms.
mod bundle;
mod install;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "linux.rs")]
mod platform;
#[path = "../../update/processes.rs"]
mod processes;
#[path = "../../update/manifest.rs"]
mod release_manifest;
mod runtime;
mod updates;

use bundle::{Bundle, PROXY, directory, regular};
use eyre::{Result, WrapErr, bail, ensure, eyre};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, time::Duration};

fn russian() -> bool {
    #[cfg(windows)]
    {
        // SAFETY: this parameterless query returns the user's UI language ID.
        let language = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        (language & 0x03ff) == 0x19
    }
    #[cfg(not(windows))]
    {
        ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"]
            .into_iter()
            .filter_map(|name| env::var(name).ok())
            .find(|s| !s.is_empty())
            .is_some_and(|s| {
                s.split(['.', '_', '-', ':'])
                    .next()
                    .is_some_and(|v| v.eq_ignore_ascii_case("ru"))
            })
    }
}

fn message(ru: &'static str, en: &'static str) -> &'static str {
    if russian() { ru } else { en }
}

const HELP: &str = concat!(
    "Foxy Noita Co-op ",
    env!("CARGO_PKG_VERSION"),
    r#"
  --help                   Show this help and exit
  --verify-only            Verify extracted files without looking for a game or Steam
  --game-path PATH         Noita directory or noita.exe
  --no-launch              Install the verified mod, then stop before Steam and proxy startup
  --runtime-dir PATH       Use a local EW 1.6.8 or older Foxy EW runtime
  --proxy-data-path PATH   Explicit profile with proxy.ron (default is a new portable profile)
  --rollback               Cancel a pending update or return to the last verified version
  --no-steam-start         Do not start Steam automatically
  --gui                    Show graphical error messages
Unpack outside the game. Old mods are kept under Noita/.foxy-ew-backups.
"#
);

#[derive(Default)]
struct Options {
    game: Option<PathBuf>,
    profile: Option<PathBuf>,
    runtime: Option<PathBuf>,
    verify_only: bool,
    rollback: bool,
    no_launch: bool,
    skip_steam: bool,
    gui: bool,
}

fn options(args: Vec<OsString>, gui: bool) -> Result<Options> {
    let mut opt = Options {
        gui,
        ..Default::default()
    };
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--rollback") => opt.rollback = true,
            Some("--verify-only") => opt.verify_only = true,
            Some("--no-launch") => opt.no_launch = true,
            Some("--no-steam-start") => opt.skip_steam = true,
            Some("--gui") => {}
            Some("--game-path" | "--proxy-data-path" | "--runtime-dir") => {
                let field = if arg == "--game-path" {
                    &mut opt.game
                } else if arg == "--runtime-dir" {
                    &mut opt.runtime
                } else {
                    &mut opt.profile
                };
                ensure!(field.is_none(), "Duplicate option {arg:?}");
                let val = it
                    .next()
                    .ok_or_else(|| eyre!("Expected a path after {arg:?}"))?;
                ensure!(
                    !val.is_empty() && !val.to_string_lossy().starts_with("--"),
                    "Invalid path after {arg:?}"
                );
                *field = Some(std::path::absolute(val)?);
            }
            _ => return Err(eyre!("Unknown option {arg:?}\n{HELP}")),
        }
    }
    ensure!(
        !opt.verify_only
            || (!opt.no_launch
                && !opt.rollback
                && opt.game.is_none()
                && opt.profile.is_none()
                && opt.runtime.is_none()),
        "--verify-only cannot install"
    );
    Ok(opt)
}

fn libraries(text: &str) -> impl Iterator<Item = PathBuf> + '_ {
    text.lines().filter_map(|line| {
        let line = line.trim_start().strip_prefix("\"path\"")?.trim_start();
        let value = line.strip_prefix('"')?.split_once('"')?.0;
        let path = PathBuf::from(value.replace("\\\\", "\\"));
        path.is_absolute().then_some(path)
    })
}

fn discover(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |path: &Path| {
        let game = path.join("steamapps/common/Noita");
        if game.join("noita.exe").is_file()
            && game.join("data/data.wak").is_file()
            && let Ok(real) = game.canonicalize()
            && seen.insert(real)
        {
            folders.push(game);
        }
    };
    for root in roots {
        add(&root);
        if let Ok(file) = fs::File::open(root.join("steamapps/libraryfolders.vdf")) {
            let mut vdf = String::new();
            if file.take(1024 * 1024).read_to_string(&mut vdf).is_ok() {
                for dir in libraries(&vdf) {
                    add(&dir);
                }
            }
        }
    }
    folders
}

fn game_path(opt: &Options) -> Result<Option<PathBuf>> {
    let mut path = if let Some(path) = &opt.game {
        path.clone()
    } else {
        let mut candidates = discover(platform::steam_roots());
        if candidates.len() == 1 {
            candidates.remove(0)
        } else if let Some(chosen) = platform::choose(&candidates, opt.gui)? {
            std::path::absolute(chosen)?
        } else {
            return Ok(None);
        }
    };
    if path.is_file() {
        ensure!(
            path.file_name()
                .is_some_and(|p| p.eq_ignore_ascii_case("noita.exe")),
            "Select noita.exe"
        );
        path.pop();
    }
    install::validate(&path).wrap_err(message(
        "Выберите папку Noita с noita.exe и data/data.wak",
        "Choose the Noita folder containing noita.exe and data/data.wak",
    ))?;
    Ok(Some(path))
}

fn ensure_closed() -> Result<()> {
    for name in processes::processes()? {
        if processes::game(&name)
            || matches!(
                name.as_str(),
                "noita_proxy" | "noita_proxy.exe" | "noita_proxy.x86" | "noita_proxy.x86_64"
            )
        {
            bail!(
                "{}",
                message(
                    "Закройте Noita и предыдущий прокси, затем повторите запуск.",
                    "Close Noita and the previous proxy, then start again."
                )
            );
        }
    }
    Ok(())
}

fn ensure_steam() -> Result<()> {
    let running = || -> Result<bool> {
        Ok(processes::processes()?
            .iter()
            .any(|name| name == "steam.exe" || name == "steam"))
    };
    if running()? {
        return Ok(());
    }
    platform::start_steam().wrap_err(message(
        "Откройте Steam или используйте --no-steam-start для прямой игры",
        "Open Steam, or use --no-steam-start for a direct game",
    ))?;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_secs(1));
        if running()? {
            std::thread::sleep(Duration::from_secs(2));
            return Ok(());
        }
    }
    Err(eyre!(
        "{}",
        message(
            "Дождитесь загрузки Steam и откройте Foxy Noita Co-op ещё раз.",
            "Wait for Steam to start, then open Foxy Noita Co-op again."
        )
    ))
}

fn start_proxy(bundle: &Bundle, base: &Path, game: &Path, opt: &Options) -> Result<()> {
    let dir = bundle.platform_dir();
    let profile = if let Some(path) = &opt.profile {
        path.clone()
    } else {
        let dir = base.join(bundle::PLATFORM);
        directory(&dir)?;
        let path = dir.join("profile");
        install::make_directory(&path)?;
        path
    };
    directory(&profile)?;
    for item in ["proxy.ron", "save_state"] {
        let p = profile.join(item);
        if fs::symlink_metadata(&p).is_ok() {
            if item == "proxy.ron" {
                regular(&p)?;
            } else {
                directory(&p)?;
            }
        }
    }
    let proxy = dir.join(PROXY);
    platform::executable(&proxy)?;
    let mut command = Command::new(&proxy);
    command
        .current_dir(&dir)
        .env_remove("NP_SKIP_MOD_CHECK")
        .env("FOXY_EW_UPDATE_HOME", base.join(release_manifest::ROOT))
        .arg("--exe-path")
        .arg(game.join("noita.exe"))
        .arg("--settings-path")
        .arg(profile.join("proxy.ron"))
        .arg("--save-state-path")
        .arg(profile.join("save_state"));
    platform::launch_args(&mut command, &dir, game, opt.gui)?;
    if !opt.skip_steam {
        ensure_steam()?;
    }
    ensure_closed()?;
    runtime::check_library(bundle)?;
    let status = command.status().wrap_err(message(
        "Не удалось запустить прокси",
        "Could not start the proxy",
    ))?;
    ensure!(
        status.success(),
        "Proxy exited with {status}. See {}/ew_log.txt",
        dir.display()
    );
    Ok(())
}

// The signed package may reuse an older starter and even an older game.
fn verified_version(
    release: Option<&release_manifest::Release>,
    identity: Option<&release_manifest::Identity>,
) -> String {
    match (release, identity) {
        (Some(r), _) => r.tag(),
        (None, Some(id)) => id.version.to_string(),
        (None, None) => env!("CARGO_PKG_VERSION").to_owned(),
    }
}

fn run(opt: Options) -> Result<()> {
    let exe = env::current_exe()?;
    let dir = exe.parent().ok_or_else(|| eyre!("Missing launcher path"))?;
    #[cfg(not(windows))]
    let dir = dir.parent().ok_or_else(|| eyre!("Missing bundle folder"))?;
    let (base, child) = updates::bootstrap(dir)?;
    release_manifest::set_current(base)?;
    println!("Launcher component v{}", env!("CARGO_PKG_VERSION"));
    let guard = if opt.verify_only {
        None
    } else {
        ensure_closed()?;
        updates::lock(&base.join(release_manifest::ROOT))?
    };
    let mut selection = updates::Selection::choose(base, opt.rollback, child).wrap_err(message(
        "Не удалось проверить обновление. Прежняя установка сохранена.",
        "Update verification failed. Your previous installation is safe.",
    ))?;
    let mut selected = if let Some(bundle) = selection.bundle.take() {
        let r = selection
            .release
            .as_ref()
            .ok_or_else(|| eyre!("Missing signed selection"))?;
        let expected = bundle.root.join(updates::START);
        regular(&expected)?;
        if child {
            ensure!(
                expected.canonicalize()? == exe.canonicalize()?,
                "Starter does not match signed selection"
            );
        } else if !opt.verify_only {
            // The immutable entry point can forward to a different launcher
            // version without ever overwriting an open executable on Windows.
            platform::executable(&expected)?;
            drop(guard);
            ensure_closed()?;
            println!("Starting signed launcher {} ({})", r.tag(), r.channel());
            let status = Command::new(expected)
                .args(env::args_os().skip(1))
                .status()?;
            if !status.success() {
                std::process::exit(status.code().unwrap_or(1));
            }
            return Ok(());
        }
        println!("Signed Foxy Noita Co-op {}", r.tag());
        bundle
    } else {
        ensure!(
            !child,
            "Start through the original Foxy Noita Co-op shortcut"
        );
        Bundle::load(base.to_owned()).wrap_err(message(
            "Распакуйте полный архив Foxy Noita Co-op в отдельную папку",
            "Extract the complete Foxy Noita Co-op ZIP into its own folder",
        ))?
    };
    let identity = if !opt.verify_only || selection.release.is_none() {
        release_manifest::Identity::read(&selected.root)?
    } else {
        // Verifying a pending upgrade can involve a different starter version.
        None
    };
    if let Some(id) = &identity {
        ensure!(
            id.launcher.to_string() == env!("CARGO_PKG_VERSION"),
            "Launcher component version differs from the signed build"
        );
    }
    println!(
        "Verified Foxy Noita Co-op {} ({} mod files)",
        verified_version(selection.release.as_ref(), identity.as_ref()),
        selected.files.len()
    );
    if let Some(id) = identity {
        println!(
            "Component versions: launcher v{}, game v{}",
            id.launcher, id.game
        );
    }
    if opt.verify_only {
        return Ok(());
    }
    if selection.recovered {
        let message = message(
            "Обновление повреждено. Запускаем последнюю проверенную версию Foxy Noita Co-op.",
            "This update is damaged. Starting the last verified version of Foxy Noita Co-op.",
        );
        eprintln!("{message}");
        if opt.gui {
            platform::error(message);
        }
    }
    if let Some(profile) = &opt.profile {
        directory(profile)?;
        regular(&profile.join("proxy.ron"))?;
    }
    let Some(game) = game_path(&opt)? else {
        return Ok(());
    };
    let root = base.canonicalize()?;
    let actual = game.canonicalize()?;
    ensure!(
        !actual.starts_with(&root) && !root.starts_with(&actual),
        "Unpack outside Noita"
    );
    ensure_closed()?;
    let lib=runtime::prepare(&mut selected,&root,&game,opt.runtime.as_deref(),opt.gui)
        .wrap_err(message("Нужны файлы EW 1.6.8. Распакуйте рядом исходники EW нужной версии или прежний комплект Foxy EW для вашей системы. Можно указать папку через --runtime-dir. Подробнее в README-RU.md.", "EW 1.6.8 files are required. Extract the pinned EW source or your previous Foxy EW bundle for this platform alongside this folder. You can also specify --runtime-dir. See README-EN.md."))?;
    ensure_closed()?;
    let _lock = install::lock(&game)?;
    runtime::import_library(&selected, lib)?;
    match install::activate(&selected, &game, ensure_closed, || selection.commit())? {
        install::Outcome::Unchanged => println!("Mod already installed. No files replaced."),
        install::Outcome::Installed(Some(old)) => {
            println!("Previous mod kept at {}", old.display())
        }
        install::Outcome::Installed(None) => println!("Installed quant.ew"),
    }
    drop(guard);
    println!("Verified {}", game.display());
    if !opt.no_launch {
        start_proxy(&selected, base, &game, &opt)?;
    }
    Ok(())
}

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.iter().any(|s| s == "--help" || s == "-h") {
        print!("{HELP}");
        return;
    }
    let gui = args.iter().any(|s| s == "--gui")
        || (cfg!(windows)
            && !args
                .iter()
                .any(|s| s == "--verify-only" || s == "--no-launch"));
    if let Err(e) = options(args, gui).and_then(run) {
        let report = format!("{e:#}");
        eprintln!("{report}");
        if gui {
            platform::error(&report);
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_zip_reports_the_signed_package_instead_of_either_component() {
        use release_manifest::{Identity, Version};
        let id = Identity {
            version: Version([5, 4, 2]),
            game: Version([5, 4, 1]),
            launcher: Version([5, 4, 0]),
            test: true,
            mod_sha: Some("a".repeat(64)),
        };
        assert_eq!(verified_version(None, Some(&id)), "5.4.2");
        assert_eq!(verified_version(None, None), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn ambiguous_arguments_never_install() {
        for args in [
            vec!["--verify-only", "--no-launch"],
            vec!["--game-path"],
            vec!["--game-path", "--no-launch"],
            vec!["--game-path", "a", "--game-path", "b"],
            vec!["--launch-unknown"],
            vec!["--runtime-dir", "--game-path"],
            vec!["--verify-only", "--runtime-dir", "directory"],
        ] {
            assert!(options(args.into_iter().map(OsString::from).collect(), false).is_err());
        }
    }
    #[test]
    fn library_discovery_on_second_volume_and_duplicates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("Steam");
        let lib = dir.path().join("Steam library 2");
        fs::create_dir_all(root.join("steamapps"))?;
        let game = lib.join("steamapps/common/Noita");
        fs::create_dir_all(game.join("data"))?;
        fs::write(game.join("data/data.wak"), "a")?;
        fs::write(game.join("noita.exe"), "b")?;
        let raw = lib.to_string_lossy().replace('\\', "\\\\");
        fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!("  \"path\"  \"{raw}\"\n\"path\" \"other/relative\""),
        )?;
        assert_eq!(discover(vec![root, lib]), vec![game]);
        Ok(())
    }
}
