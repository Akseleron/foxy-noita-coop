//! Do not touch the running game. Snapshot executable names only.
use eyre::Result;
#[cfg(not(windows))]
use std::fs;
#[cfg(windows)]
use std::{io, mem::size_of};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::*,
};

pub fn game(name: &str) -> bool {
    matches!(name, "noita.exe" | "noita_dev.exe")
}

#[cfg(windows)]
pub fn processes() -> Result<Vec<String>> {
    // SAFETY: this is a read-only system snapshot, released on all paths
    // after creation. PROCESSENTRY32W has the required size and alignment.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error().into());
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut names = Vec::new();
        let mut ok = Process32FirstW(snap, &mut entry);
        while ok != 0 {
            names.push(
                String::from_utf16_lossy(
                    &entry.szExeFile[..entry
                        .szExeFile
                        .iter()
                        .position(|v| *v == 0)
                        .unwrap_or(entry.szExeFile.len())],
                )
                .to_ascii_lowercase(),
            );
            ok = Process32NextW(snap, &mut entry);
        }
        let last = io::Error::last_os_error();
        CloseHandle(snap);
        if last.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
            return Err(last.into());
        }
        Ok(names)
    }
}

#[cfg(not(windows))]
pub fn processes() -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir("/proc")?.flatten() {
        let name = entry.file_name();
        if !name.as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        if let Ok(value) = fs::read_to_string(entry.path().join("comm")) {
            names.push(value.trim_end().to_ascii_lowercase());
        }
    }
    Ok(names)
}
