//! Phones in normal USB "File transfer" mode (MTP), through Windows Portable Devices.
//! Needs no Developer options and no adb on the phone.
//!
//! MTP has object IDs instead of paths, so this module maps "/Storage name/Folder/song.mp3"
//! style paths onto object IDs and caches what it has already looked up.
//! Every connection lives on one worker thread (COM is initialised per thread).

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use windows::core::{GUID, HSTRING, PWSTR};
use windows::Win32::Devices::PortableDevices::*;
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, PROPERTYKEY};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PROPVARIANT};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, CoTaskMemFree, CoUninitialize, IStream, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, STGC_DEFAULT, STGM_READ,
};

use crate::adb::RemoteFile;

pub type Result<T> = std::result::Result<T, String>;

fn err(what: &str, e: windows::core::Error) -> String {
    format!("{what}: {}", e.message())
}

/// Initialises COM for the current thread for as long as it lives.
struct ComGuard(bool);

impl ComGuard {
    fn new() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        ComGuard(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Take ownership of a COM-allocated string.
unsafe fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

#[derive(Clone, Debug, PartialEq)]
pub struct MtpDevice {
    pub id: String,
    pub name: String,
}

/// All portable devices Windows can see right now (phones in File transfer mode, cameras, players).
pub fn list_devices() -> Result<Vec<MtpDevice>> {
    let _com = ComGuard::new();
    unsafe {
        let mgr: IPortableDeviceManager = CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| err("Windows device manager", e))?;
        let _ = mgr.RefreshDeviceList();
        let mut count = 0u32;
        mgr.GetDevices(std::ptr::null_mut(), &mut count).map_err(|e| err("list devices", e))?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut ids = vec![PWSTR::null(); count as usize];
        mgr.GetDevices(ids.as_mut_ptr(), &mut count).map_err(|e| err("list devices", e))?;
        let mut out = Vec::new();
        for p in ids.into_iter().take(count as usize) {
            let id = take(p);
            let name = friendly_name(&mgr, &id).unwrap_or_else(|| "Portable device".into());
            out.push(MtpDevice { id, name });
        }
        Ok(out)
    }
}

unsafe fn friendly_name(mgr: &IPortableDeviceManager, id: &str) -> Option<String> {
    let hid = HSTRING::from(id);
    let mut len = 0u32;
    mgr.GetDeviceFriendlyName(&hid, PWSTR::null(), &mut len).ok()?;
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    mgr.GetDeviceFriendlyName(&hid, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

#[derive(Clone)]
struct Child {
    id: String,
    name: String,
    folder: bool,
    size: u64,
}

/// An open connection to one device.
pub struct Mtp {
    // COM objects first: struct fields drop in order, and they must go before CoUninitialize.
    device: IPortableDevice,
    content: IPortableDeviceContent,
    props: IPortableDeviceProperties,
    keys: IPortableDeviceKeyCollection,
    children: HashMap<String, Vec<Child>>,
    paths: HashMap<String, String>,
    _com: ComGuard,
}

impl Drop for Mtp {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.Close();
        }
    }
}

fn norm(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    format!("/{}", parts.join("/"))
}

fn values() -> Result<IPortableDeviceValues> {
    unsafe { CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER).map_err(|e| err("values", e)) }
}

impl Mtp {
    pub fn open(device_id: &str) -> Result<Self> {
        let com = ComGuard::new();
        unsafe {
            let device: IPortableDevice = CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| err("portable device", e))?;
            let info = values()?;
            let _ = info.SetStringValue(&WPD_CLIENT_NAME, &HSTRING::from("Musinc"));
            let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_SECURITY_QUALITY_OF_SERVICE, 0x0002_0000); // SECURITY_IMPERSONATION
            let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, GENERIC_READ.0 | GENERIC_WRITE.0);
            let hid = HSTRING::from(device_id);
            device.Open(&hid, &info).map_err(|e| err("Couldn't open the phone (is it unlocked?)", e))?;
            let content = device.Content().map_err(|e| err("phone content", e))?;
            let props = content.Properties().map_err(|e| err("phone properties", e))?;
            let keys: IPortableDeviceKeyCollection =
                CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER).map_err(|e| err("keys", e))?;
            for k in [&WPD_OBJECT_ORIGINAL_FILE_NAME, &WPD_OBJECT_NAME, &WPD_OBJECT_CONTENT_TYPE, &WPD_OBJECT_SIZE] {
                let _ = keys.Add(k as *const PROPERTYKEY);
            }
            let mut paths = HashMap::new();
            paths.insert("/".to_string(), "DEVICE".to_string());
            Ok(Mtp { device, content, props, keys, children: HashMap::new(), paths, _com: com })
        }
    }

    fn info(&self, id: &str) -> Child {
        unsafe {
            let hid = HSTRING::from(id);
            let Ok(v) = self.props.GetValues(&hid, &self.keys) else {
                return Child { id: id.into(), name: id.into(), folder: false, size: 0 };
            };
            let mut name = v.GetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME).map(|p| take(p)).unwrap_or_default();
            if name.is_empty() {
                name = v.GetStringValue(&WPD_OBJECT_NAME).map(|p| take(p)).unwrap_or_else(|_| id.to_string());
            }
            let ct: GUID = v.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).unwrap_or_default();
            let folder = ct == WPD_CONTENT_TYPE_FOLDER || ct == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT;
            let size = v.GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE).unwrap_or(0);
            Child { id: id.into(), name, folder, size }
        }
    }

    fn kids(&mut self, parent: &str) -> Result<Vec<Child>> {
        if let Some(c) = self.children.get(parent) {
            return Ok(c.clone());
        }
        let mut ids = Vec::new();
        unsafe {
            let hp = HSTRING::from(parent);
            let en = self.content.EnumObjects(0, &hp, None).map_err(|e| err("read folder", e))?;
            loop {
                let mut batch = [PWSTR::null(); 64];
                let mut got = 0u32;
                let _ = en.Next(&mut batch, &mut got);
                if got == 0 {
                    break;
                }
                for p in batch.iter().take(got as usize) {
                    ids.push(take(*p));
                }
            }
        }
        let list: Vec<Child> = ids.iter().map(|id| self.info(id)).collect();
        self.children.insert(parent.to_string(), list.clone());
        Ok(list)
    }

    /// Object ID for a path like "/Internal shared storage/Music", or None if it doesn't exist.
    pub fn resolve(&mut self, path: &str) -> Result<Option<String>> {
        let path = norm(path);
        if let Some(id) = self.paths.get(&path.to_lowercase()) {
            return Ok(Some(id.clone()));
        }
        let mut id = "DEVICE".to_string();
        let mut cur = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let found = self
                .kids(&id)?
                .into_iter()
                .find(|c| c.folder && c.name.eq_ignore_ascii_case(part))
                .or_else(|| self.children[&id].iter().find(|c| c.name.eq_ignore_ascii_case(part)).cloned());
            let Some(c) = found else { return Ok(None) };
            cur = format!("{cur}/{}", c.name);
            id = c.id.clone();
            self.paths.insert(cur.to_lowercase(), id.clone());
        }
        Ok(Some(id))
    }

    /// Names of the phone's storages ("Internal shared storage", "SD card", ...).
    pub fn storages(&mut self) -> Result<Vec<String>> {
        Ok(self.kids("DEVICE")?.into_iter().map(|c| c.name).collect())
    }

    pub fn is_dir(&mut self, path: &str) -> Result<bool> {
        Ok(self.resolve(path)?.is_some())
    }

    pub fn list_dirs(&mut self, path: &str) -> Result<Vec<String>> {
        let Some(id) = self.resolve(path)? else { return Err("Folder not found on the phone".into()) };
        let mut d: Vec<String> = self.kids(&id)?.into_iter().filter(|c| c.folder).map(|c| c.name).collect();
        d.sort_by_key(|s| s.to_lowercase());
        Ok(d)
    }

    /// Every file below `root`, with paths relative to it. Hidden folders are skipped.
    pub fn list_files(&mut self, root: &str) -> Result<Vec<RemoteFile>> {
        let Some(id) = self.resolve(root)? else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        let mut stack = vec![(id, String::new())];
        while let Some((id, prefix)) = stack.pop() {
            for c in self.kids(&id)? {
                if c.name.starts_with('.') {
                    continue;
                }
                let rel = if prefix.is_empty() { c.name.clone() } else { format!("{prefix}/{}", c.name) };
                if c.folder {
                    stack.push((c.id, rel));
                } else {
                    out.push(RemoteFile { rel, size: c.size });
                }
            }
        }
        Ok(out)
    }

    /// Make sure a folder path exists, creating missing parts. Returns its object ID.
    pub fn ensure_dir(&mut self, path: &str) -> Result<String> {
        if let Some(id) = self.resolve(path)? {
            return Ok(id);
        }
        let path = norm(path);
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", &path));
        if parent.is_empty() {
            return Err("Can't create a new storage on the phone".into());
        }
        let parent_id = self.ensure_dir(parent)?;
        let new_id = unsafe {
            let v = values()?;
            let _ = v.SetStringValue(&WPD_OBJECT_PARENT_ID, &HSTRING::from(parent_id.as_str()));
            let _ = v.SetStringValue(&WPD_OBJECT_NAME, &HSTRING::from(name));
            let _ = v.SetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME, &HSTRING::from(name));
            let _ = v.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_FOLDER);
            let mut out = PWSTR::null();
            self.content.CreateObjectWithPropertiesOnly(&v, &mut out).map_err(|e| err("create folder", e))?;
            take(out)
        };
        self.children.remove(&parent_id);
        self.paths.insert(path.to_lowercase(), new_id.clone());
        Ok(new_id)
    }

    /// Copy a PC file to `remote` (full phone path including the file name).
    pub fn push(&mut self, local: &Path, remote: &str) -> Result<()> {
        let remote = norm(remote);
        let (dir, name) = remote.rsplit_once('/').ok_or("bad phone path")?;
        let parent_id = self.ensure_dir(dir)?;
        let mut file = File::open(local).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        unsafe {
            let v = values()?;
            let _ = v.SetStringValue(&WPD_OBJECT_PARENT_ID, &HSTRING::from(parent_id.as_str()));
            let _ = v.SetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE, size);
            let _ = v.SetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME, &HSTRING::from(name));
            let _ = v.SetStringValue(&WPD_OBJECT_NAME, &HSTRING::from(name));
            let _ = v.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_GENERIC_FILE);
            let _ = v.SetGuidValue(&WPD_OBJECT_FORMAT, &WPD_OBJECT_FORMAT_UNSPECIFIED);
            let mut stream: Option<IStream> = None;
            let mut optimal = 0u32;
            self.content
                .CreateObjectWithPropertiesAndData(&v, &mut stream, &mut optimal, std::ptr::null_mut())
                .map_err(|e| err("start upload", e))?;
            let stream = stream.ok_or("phone did not accept the file")?;
            let mut buf = vec![0u8; (optimal as usize).clamp(64 * 1024, 4 * 1024 * 1024)];
            loop {
                let n = file.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                let mut off = 0;
                while off < n {
                    let mut written = 0u32;
                    stream
                        .Write(buf[off..].as_ptr() as *const _, (n - off) as u32, Some(&mut written))
                        .ok()
                        .map_err(|e| err("upload", e))?;
                    if written == 0 {
                        return Err("upload stalled".into());
                    }
                    off += written as usize;
                }
            }
            stream.Commit(STGC_DEFAULT).map_err(|e| err("finish upload", e))?;
        }
        self.children.remove(&parent_id);
        Ok(())
    }

    /// Delete one file on the phone (permanent: MTP has no recycle bin).
    pub fn delete(&mut self, remote: &str) -> Result<()> {
        let remote = norm(remote);
        let id = self.resolve(&remote)?.ok_or("the file is no longer on the phone")?;
        if self.paths.get(&remote.to_lowercase()).is_some_and(|i| i == "DEVICE") {
            return Err("refusing to delete the device root".into());
        }
        unsafe {
            let ids: IPortableDevicePropVariantCollection =
                CoCreateInstance(&PortableDevicePropVariantCollection, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| err("delete", e))?;
            // As in Microsoft's WPD sample: the ID string is CoTaskMem-allocated, Add() makes its own
            // copy, and we clear ours afterwards with PropVariantClear.
            let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
            let buf = CoTaskMemAlloc(wide.len() * 2) as *mut u16;
            if buf.is_null() {
                return Err("out of memory".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), buf, wide.len());
            let mut pv = PROPVARIANT::default();
            (*pv.Anonymous.Anonymous).vt = VT_LPWSTR;
            (*pv.Anonymous.Anonymous).Anonymous.pwszVal = PWSTR(buf);
            let added = ids.Add(&pv);
            let _ = PropVariantClear(&mut pv);
            added.map_err(|e| err("delete", e))?;
            self.content
                .Delete(PORTABLE_DEVICE_DELETE_NO_RECURSION.0 as u32, &ids, std::ptr::null_mut())
                .map_err(|e| err("delete", e))?;
        }
        if let Some((dir, _)) = remote.rsplit_once('/') {
            if let Some(pid) = self.paths.get(&norm(dir).to_lowercase()).cloned() {
                self.children.remove(&pid);
            }
        }
        self.paths.remove(&remote.to_lowercase());
        Ok(())
    }

    /// Copy a phone file (full path) to a PC file.
    pub fn pull(&mut self, remote: &str, local: &Path) -> Result<()> {
        let id = self.resolve(remote)?.ok_or("file not found on the phone")?;
        let mut out = File::create(local).map_err(|e| e.to_string())?;
        unsafe {
            let res = self.content.Transfer().map_err(|e| err("download", e))?;
            let mut optimal = 0u32;
            let mut stream: Option<IStream> = None;
            res.GetStream(&HSTRING::from(id.as_str()), &WPD_RESOURCE_DEFAULT, STGM_READ.0, &mut optimal, &mut stream)
                .map_err(|e| err("start download", e))?;
            let stream = stream.ok_or("phone did not send the file")?;
            let mut buf = vec![0u8; (optimal as usize).clamp(64 * 1024, 4 * 1024 * 1024)];
            loop {
                let mut read = 0u32;
                let hr = stream.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut read));
                if hr.is_err() {
                    return Err(err("download", hr.into()));
                }
                if read == 0 {
                    break;
                }
                out.write_all(&buf[..read as usize]).map_err(|e| e.to_string())?;
            }
        }
        out.flush().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    /// Read-only check against a real phone in File transfer mode: `cargo test mtp_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn mtp_live() {
        let devs = super::list_devices().expect("list devices");
        println!("devices: {devs:?}");
        for d in devs {
            let mut m = match super::Mtp::open(&d.id) {
                Ok(m) => m,
                Err(e) => {
                    println!("{}: open failed: {e}", d.name);
                    continue;
                }
            };
            let st = m.storages().unwrap_or_default();
            println!("{}: storages {st:?}", d.name);
            if let Some(s0) = st.first() {
                let root = std::env::var("MUSINC_MTP_ROOT").unwrap_or_else(|_| format!("/{s0}/Music"));
                let t = std::time::Instant::now();
                match m.list_files(&root) {
                    Ok(f) => {
                        println!("{root}: {} files, {} bytes, listed in {:?}", f.len(), f.iter().map(|f| f.size).sum::<u64>(), t.elapsed());
                        for x in f.iter().take(5) {
                            println!("  {} ({} bytes)", x.rel, x.size);
                        }
                        // Download the smallest song into MUSINC_PULL_DIR and compare sizes.
                        if let (Ok(dir), Some(x)) = (std::env::var("MUSINC_PULL_DIR"), f.iter().filter(|x| crate::sync::include(&x.rel, true)).min_by_key(|x| x.size)) {
                            let dst = std::path::Path::new(&dir).join("pulled.bin");
                            let t = std::time::Instant::now();
                            let r = m.pull(&format!("{root}/{}", x.rel), &dst);
                            let got = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
                            println!("pull {}: {r:?}, {got} of {} bytes in {:?}", x.rel, x.size, t.elapsed());
                            assert_eq!(got, x.size);
                        }
                    }
                    Err(e) => println!("{root}: {e}"),
                }
            }
        }
    }

    /// Writes ONE small file to the phone ("<first storage>/Musinc test/musinc-test-<n>.txt"), reads it back,
    /// then deletes that same file (the empty "Musinc test" folder stays).
    /// Only run with the phone owner's OK: `cargo test mtp_push_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn mtp_push_live() {
        let dir = std::env::temp_dir().join("musinc_push_test");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("up.txt");
        let data: Vec<u8> = (0..1024u32).map(|i| (i * 7 % 251) as u8).collect();
        std::fs::write(&src, &data).unwrap();
        let d = super::list_devices().unwrap().into_iter().next().expect("no phone");
        let mut m = super::Mtp::open(&d.id).unwrap();
        let st = m.storages().unwrap();
        let remote = format!("/{}/Musinc test/musinc-test-{}.txt", st[0], std::process::id());
        let t = std::time::Instant::now();
        m.push(&src, &remote).expect("push");
        println!("push: {:?}", t.elapsed());
        // Fresh connection, so nothing comes from the cache.
        let t = std::time::Instant::now();
        drop(m);
        let mut m = super::Mtp::open(&d.id).unwrap();
        println!("close+reopen after push: {:?}", t.elapsed());
        let back = dir.join("down.txt");
        m.pull(&remote, &back).expect("pull back");
        assert_eq!(std::fs::read(&back).unwrap(), data);
        println!("pushed and read back {remote}: identical");
        // Then delete exactly that file again, and check it's gone.
        let t = std::time::Instant::now();
        m.delete(&remote).expect("delete");
        println!("delete: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        drop(m);
        println!("close: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let mut m = super::Mtp::open(&d.id).unwrap();
        println!("reopen: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        assert!(m.resolve(&remote).unwrap().is_none(), "still on the phone after delete");
        println!("resolve: {:?}", t.elapsed());
        println!("deleted {remote} again");
    }

    /// Deletes the leftover files of mtp_push_live (only files named musinc-test-*.txt in "Musinc test").
    #[test]
    #[ignore]
    fn mtp_cleanup_live() {
        let d = super::list_devices().unwrap().into_iter().next().expect("no phone");
        let mut m = super::Mtp::open(&d.id).unwrap();
        let st = m.storages().unwrap();
        let dir = format!("/{}/Musinc test", st[0]);
        let files = m.list_files(&dir).unwrap();
        println!("in {dir}: {:?}", files.iter().map(|f| &f.rel).collect::<Vec<_>>());
        for f in files {
            if f.rel.starts_with("musinc-test-") && f.rel.ends_with(".txt") && !f.rel.contains('/') {
                let path = format!("{dir}/{}", f.rel);
                m.delete(&path).expect("delete");
            }
        }
    }
}
