//! One interface over the two ways Musinc can reach a phone:
//! - **File transfer** (MTP): normal USB mode, no Developer options needed.
//! - **adb**: USB debugging or Wi-Fi Wireless debugging (needs Developer options).

use std::path::Path;

use crate::adb::{Adb, RemoteFile};
#[cfg(windows)]
use crate::mtp::{self, Mtp};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// USB "File transfer" mode.
    Mtp,
    /// adb over USB debugging.
    AdbUsb,
    /// adb over Wi-Fi Wireless debugging.
    AdbWifi,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PhoneDevice {
    /// adb serial, or the Windows device ID for MTP.
    pub id: String,
    pub link: Link,
    /// "device" when usable; adb may also report "unauthorized" / "offline".
    pub state: String,
    pub name: String,
}

impl PhoneDevice {
    pub fn ready(&self) -> bool {
        self.state == "device"
    }
    /// Short connection label for captions and the status pill.
    pub fn how(&self) -> &'static str {
        match self.link {
            Link::Mtp => "File transfer",
            Link::AdbUsb => "USB debugging",
            Link::AdbWifi => "Wi-Fi",
        }
    }
    pub fn label(&self) -> String {
        format!("{} · {}", self.name, self.how())
    }
}

pub fn from_adb(d: &crate::adb::Device) -> PhoneDevice {
    PhoneDevice {
        id: d.serial.clone(),
        link: if d.wireless() { Link::AdbWifi } else { Link::AdbUsb },
        state: d.state.clone(),
        name: if d.model.is_empty() { d.serial.clone() } else { d.model.replace('_', " ") },
    }
}

/// Phones in File transfer mode that Windows can see right now.
pub fn mtp_devices() -> Vec<PhoneDevice> {
    #[cfg(windows)]
    {
        mtp::list_devices()
            .unwrap_or_default()
            .into_iter()
            .map(|d| {
                // A locked phone, or one set to "Charging only", shows up with no storage.
                let shares = Mtp::open(&d.id).and_then(|mut m| m.storages()).is_ok_and(|s| !s.is_empty());
                let state = if shares { "device" } else { "locked" };
                PhoneDevice { id: d.id, link: Link::Mtp, state: state.into(), name: d.name }
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// An open connection, used from a single worker thread.
pub enum Conn {
    Adb(Adb, String),
    #[cfg(windows)]
    Mtp(Box<Mtp>),
}

impl Conn {
    pub fn open(adb: Option<&Adb>, dev: &PhoneDevice) -> Result<Conn> {
        match dev.link {
            Link::Mtp => {
                #[cfg(windows)]
                {
                    Ok(Conn::Mtp(Box::new(Mtp::open(&dev.id)?)))
                }
                #[cfg(not(windows))]
                {
                    Err("File transfer mode is only supported on Windows".into())
                }
            }
            _ => match adb {
                Some(a) => Ok(Conn::Adb(a.clone(), dev.id.clone())),
                None => Err("adb is not installed".into()),
            },
        }
    }

    /// A sensible music folder when none has been chosen yet. `adb_folder` is the folder used
    /// over USB debugging / Wi-Fi, so File transfer mode can start from the same place.
    pub fn default_root(&mut self, adb_folder: &str) -> Result<String> {
        match self {
            Conn::Adb(..) => Ok("/sdcard/Music".into()),
            #[cfg(windows)]
            Conn::Mtp(m) => {
                let storages = m.storages()?;
                if storages.is_empty() {
                    return Err("The phone isn't sharing its storage. Unlock the phone and choose \"File transfer\" in the USB notification.".into());
                }
                Ok(mtp_path_for(adb_folder, &storages))
            }
        }
    }

    pub fn is_dir(&mut self, path: &str) -> Result<bool> {
        match self {
            Conn::Adb(a, s) => a.is_dir(s, path),
            #[cfg(windows)]
            Conn::Mtp(m) => m.is_dir(path),
        }
    }

    pub fn list_dirs(&mut self, path: &str) -> Result<Vec<String>> {
        match self {
            Conn::Adb(a, s) => a.list_dirs(s, path),
            #[cfg(windows)]
            Conn::Mtp(m) => {
                let d = m.list_dirs(path)?;
                if d.is_empty() && (path == "/" || path.is_empty()) {
                    return Err("No storage visible. Unlock the phone and choose \"File transfer\" in the USB notification.".into());
                }
                Ok(d)
            }
        }
    }

    pub fn list_files(&mut self, root: &str) -> Result<Vec<RemoteFile>> {
        match self {
            Conn::Adb(a, s) => a.list_files(s, root),
            #[cfg(windows)]
            Conn::Mtp(m) => m.list_files(root),
        }
    }

    /// Create folders ahead of copying (adb does it in one go; MTP creates them as it pushes).
    pub fn mkdirs(&mut self, dirs: &[String]) -> Result<()> {
        match self {
            Conn::Adb(a, s) => a.mkdirs(s, dirs),
            #[cfg(windows)]
            Conn::Mtp(_) => Ok(()),
        }
    }

    pub fn push(&mut self, local: &Path, remote: &str) -> Result<()> {
        match self {
            Conn::Adb(a, s) => a.push(s, local, remote),
            #[cfg(windows)]
            Conn::Mtp(m) => m.push(local, remote),
        }
    }

    pub fn pull(&mut self, remote: &str, local: &Path) -> Result<()> {
        match self {
            Conn::Adb(a, s) => a.pull(s, remote, local),
            #[cfg(windows)]
            Conn::Mtp(m) => m.pull(remote, local),
        }
    }

    /// Delete one file on the phone (permanent).
    pub fn delete(&mut self, remote: &str) -> Result<()> {
        match self {
            Conn::Adb(a, s) => a.delete(s, remote),
            #[cfg(windows)]
            Conn::Mtp(m) => m.delete(remote),
        }
    }

    /// Make new songs show up in music apps (File transfer mode does this by itself).
    pub fn media_scan(&mut self, paths: &[String]) {
        match self {
            Conn::Adb(a, s) => a.media_scan(s, paths),
            #[cfg(windows)]
            Conn::Mtp(_) => {}
        }
    }
}

/// Translate an Android path ("/sdcard/Music", "/storage/1A2B-3C4D/Songs") to the File transfer
/// path of the same folder ("/Internal storage/Music", "/SD card/Songs").
pub fn mtp_path_for(adb_folder: &str, storages: &[String]) -> String {
    let internal = storages.first().map(String::as_str).unwrap_or("Internal storage");
    let p = adb_folder.trim().trim_end_matches('/');
    let rest_of = |prefix: &str| p.strip_prefix(prefix).filter(|r| r.is_empty() || r.starts_with('/')).map(str::to_string);
    let (storage, rest) = if let Some(r) = rest_of("/sdcard").or_else(|| rest_of("/storage/emulated/0")).or_else(|| rest_of("/storage/self/primary")) {
        (internal, r)
    } else if let Some(after) = p.strip_prefix("/storage/") {
        // Removable card: /storage/<volume id>/...
        let rest = after.find('/').map(|i| after[i..].to_string()).unwrap_or_default();
        let card = storages
            .iter()
            .find(|s| s.to_lowercase().contains("sd") || s.to_lowercase().contains("card"))
            .or_else(|| storages.get(1))
            .map(String::as_str)
            .unwrap_or(internal);
        (card, rest)
    } else {
        (internal, "/Music".to_string())
    };
    let rest = if rest.is_empty() { "/Music".to_string() } else { rest };
    format!("/{storage}{rest}")
}

#[cfg(test)]
mod tests {
    use super::mtp_path_for;

    #[test]
    fn maps_android_paths_to_file_transfer_paths() {
        let st = vec!["Internal storage".to_string(), "SD card".to_string()];
        assert_eq!(mtp_path_for("/sdcard/Music", &st), "/Internal storage/Music");
        assert_eq!(mtp_path_for("/storage/emulated/0/Songs/", &st), "/Internal storage/Songs");
        assert_eq!(mtp_path_for("/storage/707C-0C16/mujik", &st), "/SD card/mujik");
        assert_eq!(mtp_path_for("", &st), "/Internal storage/Music");
        assert_eq!(mtp_path_for("/sdcardx/a", &st), "/Internal storage/Music");
        assert_eq!(mtp_path_for("/storage/707C-0C16/mujik", &st[..1]), "/Internal storage/mujik");
    }
}
