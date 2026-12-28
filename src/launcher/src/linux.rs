use eyre::{Result, ensure, eyre};
use std::io::{self, Write};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub fn steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(data) = env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data).join("Steam"));
    }
    if let Some(home) = env::var_os("HOME") {
        for rel in [
            ".local/share/Steam",
            ".steam/steam",
            ".var/app/com.valvesoftware.Steam/data/Steam",
        ] {
            roots.push(PathBuf::from(&home).join(rel));
        }
    }
    roots
}

pub fn start_steam() -> Result<()> {
    let mut command = Command::new("steam");
    command.arg("-silent");
    if command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_err()
    {
        Command::new("flatpak")
            .args(["run", "com.valvesoftware.Steam", "-silent"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    Ok(())
}

pub fn error(message: &str) {
    for (program, args) in [
        (
            "zenity",
            vec![
                "--error",
                "--no-markup",
                "--title=Foxy Noita Co-op",
                "--text",
                message,
            ],
        ),
        (
            "kdialog",
            vec!["--title", "Foxy Noita Co-op", "--error", message],
        ),
        ("xmessage", vec!["-center", message]),
    ] {
        if Command::new(program).args(args).status().is_ok() {
            return;
        }
    }
}

pub fn choose(candidates: &[PathBuf], gui: bool) -> Result<Option<PathBuf>> {
    choose_folder(
        candidates,
        gui,
        crate::message(
            "Foxy Noita Co-op — выберите папку Noita с noita.exe",
            "Foxy Noita Co-op — select the Noita folder containing noita.exe",
        ),
        "--game-path",
    )
}
pub fn dependencies() -> Result<Option<PathBuf>> {
    choose_folder(
        &[],
        true,
        crate::message(
            "Foxy Noita Co-op — выберите папку EW 1.6.8 или прежнего комплекта Foxy EW",
            "Foxy Noita Co-op — select your EW 1.6.8 or previous Foxy EW folder",
        ),
        "--runtime-dir",
    )
}
fn choose_folder(
    candidates: &[PathBuf],
    gui: bool,
    title: &str,
    option: &str,
) -> Result<Option<PathBuf>> {
    if gui {
        let initial = candidates
            .first()
            .map(PathBuf::as_path)
            .unwrap_or_else(|| Path::new("."));
        for (program, args) in [
            (
                "zenity",
                vec!["--file-selection", "--directory", "--title", title],
            ),
            (
                "kdialog",
                vec!["--title", title, "--getexistingdirectory", "."],
            ),
        ] {
            if let Ok(output) = Command::new(program)
                .args(args)
                .current_dir(initial)
                .output()
            {
                if !output.status.success() {
                    return Ok(None);
                }
                return Ok(Some(PathBuf::from(
                    String::from_utf8(output.stdout)?.trim_end_matches(['\n', '\r']),
                )));
            }
        }
        return Err(eyre!("START-LINUX.sh {option} <path> · zenity / kdialog"));
    }
    for (i, p) in candidates.iter().enumerate() {
        println!("{}. {}", i + 1, p.display());
    }
    print!(
        "{} > ",
        crate::message(
            "Выберите номер или введите путь к папке Noita",
            "Choose a number or enter the path to Noita"
        )
    );
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let input = line.trim().trim_matches('"');
    if input.is_empty() {
        return Ok(None);
    }
    if let Ok(index) = input.parse::<usize>() {
        ensure!(index >= 1 && index <= candidates.len(), "Unknown library");
        return Ok(Some(candidates[index - 1].clone()));
    }
    Ok(Some(input.into()))
}

pub fn executable(file: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let m = fs::symlink_metadata(file)?;
    ensure!(m.is_file() && !m.is_symlink(), "Invalid executable");
    let mut permissions = m.permissions();
    if permissions.mode() & 0o100 == 0 {
        permissions.set_mode(permissions.mode() | 0o100);
        fs::set_permissions(file, permissions)?;
    }
    Ok(())
}

pub fn launch_args(cmd: &mut Command, dir: &Path, game: &Path, gui: bool) -> Result<()> {
    let launcher = dir.join("launch-noita.sh");
    executable(&launcher)?;
    let launcher = launcher
        .to_str()
        .ok_or_else(|| eyre!("Invalid Proton launcher name"))?;
    let quoted = format!("'{}'", launcher.replace('\'', "'\\''"));
    cmd.arg("--launch-cmd")
        .arg(quoted)
        .env("FOXY_EW_GAME_PATH", game)
        .env("FOXY_EW_GUI", if gui { "1" } else { "0" });
    Ok(())
}
