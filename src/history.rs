//! What was on both sides at the last sync, so deletions can be told apart from new songs.
//! One small file per (PC folder, phone, phone folder) pair in %APPDATA%\Musinc\history.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::config::app_dir;

/// Stable id for a folder pair (FNV-1a; std's hasher may change between Rust versions).
pub fn id(pc_root: &Path, phone_name: &str, phone_root: &str) -> String {
    let text = format!(
        "{}|{}|{}",
        pc_root.to_string_lossy().to_lowercase().trim_end_matches(['\\', '/']),
        phone_name.to_lowercase(),
        phone_root.to_lowercase().trim_end_matches('/')
    );
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn file(id: &str) -> PathBuf {
    app_dir().join("history").join(format!("{id}.json"))
}

pub fn load(id: &str) -> HashSet<String> {
    std::fs::read_to_string(file(id))
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(s.trim_start_matches('\u{feff}')).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

pub fn save(id: &str, known: &HashSet<String>) {
    let f = file(id);
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut v: Vec<&String> = known.iter().collect();
    v.sort();
    if let Ok(json) = serde_json::to_string(&v) {
        // Write then rename, so a crash never leaves a half-written history behind.
        let tmp = f.with_extension("tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &f);
        }
    }
}

/// Move a PC file to the Recycle Bin (so a deletion can always be undone).
#[cfg(windows)]
pub fn recycle(path: &Path) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
    };
    if !path.is_file() {
        return Err("the file is no longer on the PC".into());
    }
    // pFrom must be a full path ending in two NULs.
    let full = std::path::absolute(path).map_err(|e| e.to_string())?;
    let mut from: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(full.as_os_str()).collect();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0 | FOF_SILENT.0) as u16,
        ..Default::default()
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 || op.fAnyOperationsAborted.as_bool() {
        return Err(format!("couldn't move it to the Recycle Bin (code {rc})"));
    }
    if path.exists() {
        return Err("the file is still there after moving it to the Recycle Bin".into());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn recycle(_path: &Path) -> Result<(), String> {
    Err("Recycle Bin is only supported on Windows".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn id_is_stable_and_normalised() {
        let a = super::id(std::path::Path::new("C:\\Music\\"), "Phone", "/SD card/mujik/");
        let b = super::id(std::path::Path::new("c:\\music"), "phone", "/sd card/MUJIK");
        assert_eq!(a, b);
        assert_ne!(a, super::id(std::path::Path::new("C:\\Music"), "Other phone", "/SD card/mujik"));
    }

    #[cfg(windows)]
    #[test]
    fn recycles_a_file() {
        let dir = std::env::temp_dir().join(format!("musinc_recycle_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("delete me (musinc test).mp3");
        std::fs::write(&f, b"x").unwrap();
        super::recycle(&f).unwrap();
        assert!(!f.exists());
        assert!(super::recycle(&f).is_err());
        let _ = std::fs::remove_dir(&dir);
    }
}
