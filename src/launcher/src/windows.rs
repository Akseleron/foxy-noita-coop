//! Windows GUI entry point. Use Unicode Win32 calls and Command arguments.
//! No console host, PowerShell, temporary result file or shell parsing.
use eyre::{Result, ensure, eyre};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::ptr::null_mut;
use std::{
    env,
    mem::size_of,
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::{
    Win32::{
        System::Registry::*,
        UI::{Controls::Dialogs::*, WindowsAndMessaging::*},
    },
    w,
};

fn name(buf: &[u16]) -> OsString {
    OsString::from_wide(&buf[..buf.iter().position(|w| *w == 0).unwrap_or(buf.len())])
}

pub fn steam_roots() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut buf = vec![0u16; 32768];
    let mut bytes = std::mem::size_of_val(buf.as_slice()) as u32;
    // SAFETY: read one fixed string value into the bounded UTF-16 buffer.
    if unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    } == 0
    {
        let path = PathBuf::from(name(&buf));
        if path.is_absolute() {
            paths.push(path);
        }
    }
    for key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(dir) = env::var_os(key) {
            paths.push(PathBuf::from(dir).join("Steam"));
        }
    }
    paths
}

pub fn start_steam() -> Result<()> {
    let steam = steam_roots()
        .into_iter()
        .map(|root| root.join("steam.exe"))
        .find(|path| path.is_absolute() && path.is_file())
        .ok_or_else(|| eyre!("Откройте Steam перед запуском"))?;
    Command::new(steam).arg("-silent").spawn()?;
    Ok(())
}

pub fn error(message: &str) {
    let wide: Vec<_> = message.encode_utf16().chain([0]).collect();
    // SAFETY: both strings are terminated and live through the synchronous call.
    unsafe {
        MessageBoxW(
            null_mut(),
            wide.as_ptr(),
            w!("Foxy Noita Co-op"),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn choose(_candidates: &[PathBuf], _gui: bool) -> Result<Option<PathBuf>> {
    choose_file(false)
}
pub fn dependencies() -> Result<Option<PathBuf>> {
    choose_file(true)
}
fn choose_file(legacy: bool) -> Result<Option<PathBuf>> {
    let mut buffer = vec![0u16; 32768];
    let mut dlg = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrTitle: match (legacy, crate::russian()) {
            (true, true) => {
                w!("Выберите steam_api64.dll из EW 1.6.8 или прежний START-WINDOWS.exe")
            }
            (true, false) => {
                w!("Select steam_api64.dll from EW 1.6.8 or your previous START-WINDOWS.exe")
            }
            (false, true) => w!("Foxy Noita Co-op — выберите noita.exe"),
            (false, false) => w!("Foxy Noita Co-op — select noita.exe"),
        },
        lpstrFilter: if legacy {
            w!("EW / Foxy EW\0START-WINDOWS.exe;steam_api64.dll;noita_proxy.exe\0")
        } else {
            w!("Noita (noita.exe)\0noita.exe\0")
        },
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_DONTADDTORECENT | OFN_NOCHANGEDIR | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    // SAFETY: buffer is mutable, has nMaxFile code units and outlives dlg.
    if unsafe { GetOpenFileNameW(&mut dlg) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        ensure!(code == 0, "File dialog failed ({code})");
        return Ok(None);
    }
    Ok(Some(PathBuf::from(name(&buffer))))
}

pub fn executable(file: &Path) -> Result<()> {
    crate::bundle::regular(file)
}
pub fn launch_args(_: &mut Command, _: &Path, _: &Path, _: bool) -> Result<()> {
    Ok(())
}
