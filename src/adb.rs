//! Wrapper around Google's `adb` tool: talks to the phone over USB cable or Wi-Fi
//! ("Wireless debugging" in Android 11+ Developer options).

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::config::app_dir;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const PLATFORM_TOOLS_URL: &str =
    "https://dl.google.com/android/repository/platform-tools-latest-windows.zip";

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub serial: String,
    pub state: String,
    pub model: String,
}

impl Device {
    pub fn wireless(&self) -> bool {
        self.serial.contains(':') || self.serial.contains("_adb-tls-connect")
    }
    pub fn ready(&self) -> bool {
        self.state == "device"
    }
    pub fn label(&self) -> String {
        let name = if self.model.is_empty() { self.serial.clone() } else { self.model.replace('_', " ") };
        let how = if self.wireless() { "Wi-Fi" } else { "USB" };
        match self.state.as_str() {
            "device" => format!("{name} ({how})"),
            "unauthorized" => format!("{name} ({how}) - tap \"Allow\" on the phone"),
            s => format!("{name} ({how}) - {s}"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct RemoteFile {
    pub rel: String,
    pub size: u64,
}

/// Quote a string for the Android shell.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn local_tools_dir() -> PathBuf {
    app_dir().join("platform-tools")
}

/// Look for adb.exe next to the app, in the auto-download folder, in an Android SDK, or on PATH.
pub fn find_adb() -> Option<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            bases.push(d.to_path_buf());
        }
    }
    bases.push(app_dir());
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(v) = std::env::var_os(var) {
            bases.push(PathBuf::from(v));
        }
    }
    if let Some(v) = std::env::var_os("LOCALAPPDATA") {
        bases.push(PathBuf::from(v).join("Android").join("Sdk"));
    }
    bases.push(PathBuf::from(r"C:\Android\Sdk"));
    for b in &bases {
        let p = b.join("platform-tools").join("adb.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&path) {
            let p = d.join("adb.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Download Google's official platform-tools into %APPDATA%\Musinc using PowerShell.
pub fn download_platform_tools() -> Result<PathBuf> {
    let dir = app_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let zip = dir.join("platform-tools.zip");
    let script = "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; \
                  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
                  Invoke-WebRequest -UseBasicParsing -Uri $env:MUSINC_URL -OutFile $env:MUSINC_ZIP; \
                  Expand-Archive -Force -LiteralPath $env:MUSINC_ZIP -DestinationPath $env:MUSINC_DEST; \
                  Remove-Item -LiteralPath $env:MUSINC_ZIP";
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .env("MUSINC_URL", PLATFORM_TOOLS_URL)
        .env("MUSINC_ZIP", &zip)
        .env("MUSINC_DEST", &dir);
    let out = run_hidden(&mut cmd)?;
    if !out.status.success() {
        return Err(format!("Download failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let adb = local_tools_dir().join("adb.exe");
    if adb.is_file() { Ok(adb) } else { Err("adb.exe missing after download".into()) }
}

fn run_hidden(cmd: &mut Command) -> Result<Output> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.output().map_err(|e| format!("Could not start {:?}: {e}", cmd.get_program()))
}

#[derive(Clone)]
pub struct Adb {
    exe: PathBuf,
}

struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
}

impl Out {
    fn all(&self) -> String {
        format!("{}\n{}", self.stdout, self.stderr).trim().to_string()
    }
    fn into_result(self) -> Result<String> {
        if self.ok {
            Ok(self.stdout)
        } else {
            let msg = if self.stderr.trim().is_empty() { self.stdout.trim() } else { self.stderr.trim() };
            Err(if msg.is_empty() { "adb command failed".into() } else { msg.to_string() })
        }
    }
}

impl Adb {
    pub fn new(exe: PathBuf) -> Self {
        Adb { exe }
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    fn run(&self, serial: Option<&str>, args: &[&str]) -> Result<Out> {
        let mut cmd = Command::new(&self.exe);
        if let Some(s) = serial {
            cmd.args(["-s", s]);
        }
        cmd.args(args);
        let o = run_hidden(&mut cmd)?;
        Ok(Out {
            ok: o.status.success(),
            stdout: String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"),
            stderr: String::from_utf8_lossy(&o.stderr).replace("\r\n", "\n"),
        })
    }

    pub fn start_server(&self) -> Result<()> {
        self.run(None, &["start-server"])?.into_result().map(|_| ())
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        let out = self.run(None, &["devices", "-l"])?.into_result()?;
        Ok(parse_devices(&out))
    }

    pub fn pair(&self, addr: &str, code: &str) -> Result<String> {
        let o = self.run(None, &["pair", addr, code])?;
        let text = o.all();
        if text.contains("Successfully paired") { Ok(text) } else { Err(text) }
    }

    pub fn connect(&self, addr: &str) -> Result<String> {
        let o = self.run(None, &["connect", addr])?;
        let text = o.all();
        if text.contains("connected to") && !text.contains("cannot") && !text.contains("failed") {
            Ok(text)
        } else {
            Err(if text.is_empty() { "Connection failed".into() } else { text })
        }
    }

    /// Wi-Fi discovery of phones that have Wireless debugging switched on.
    /// Returns (connect addresses, pairing addresses).
    pub fn mdns(&self) -> Result<(Vec<String>, Vec<String>)> {
        let o = self.run(None, &["mdns", "services"])?;
        let mut connect = Vec::new();
        let mut pairing = Vec::new();
        for line in o.stdout.lines() {
            let Some(addr) = line.split_whitespace().last() else { continue };
            if !addr.contains(':') || !addr.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                continue;
            }
            if line.contains("_adb-tls-connect") {
                connect.push(addr.to_string());
            } else if line.contains("_adb-tls-pairing") {
                pairing.push(addr.to_string());
            }
        }
        Ok((connect, pairing))
    }

    pub fn shell(&self, serial: &str, command: &str) -> Result<String> {
        self.run(Some(serial), &["shell", command])?.into_result()
    }

    /// Like `shell` but returns stdout even if the command exited non-zero.
    fn shell_lenient(&self, serial: &str, command: &str) -> Result<String> {
        Ok(self.run(Some(serial), &["shell", command])?.stdout)
    }

    pub fn sdk_level(&self, serial: &str) -> u32 {
        self.shell(serial, "getprop ro.build.version.sdk")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    pub fn is_dir(&self, serial: &str, path: &str) -> Result<bool> {
        let out = self.shell(serial, &format!("[ -d {} ] && echo YES || echo NO", sh_quote(path)))?;
        Ok(out.contains("YES"))
    }

    pub fn list_dirs(&self, serial: &str, path: &str) -> Result<Vec<String>> {
        let out = self.shell_lenient(
            serial,
            &format!("cd {} && find . -mindepth 1 -maxdepth 1 -type d 2>/dev/null", sh_quote(path)),
        )?;
        let mut dirs: Vec<String> = out
            .lines()
            .filter_map(|l| l.strip_prefix("./"))
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        dirs.sort_by_key(|d| d.to_lowercase());
        Ok(dirs)
    }

    /// Every file below `root`, with paths relative to `root`.
    pub fn list_files(&self, serial: &str, root: &str) -> Result<Vec<RemoteFile>> {
        let cmd = format!(
            "cd {} && find . -type f -exec stat -c '%s %n' {{}} + 2>/dev/null",
            sh_quote(root)
        );
        let out = self.shell_lenient(serial, &cmd)?;
        Ok(parse_file_list(&out))
    }

    pub fn mkdirs(&self, serial: &str, dirs: &[String]) -> Result<()> {
        for chunk in dirs.chunks(40) {
            let args: Vec<String> = chunk.iter().map(|d| sh_quote(d)).collect();
            self.shell(serial, &format!("mkdir -p {}", args.join(" ")))?;
        }
        Ok(())
    }

    pub fn push(&self, serial: &str, local: &Path, remote: &str) -> Result<()> {
        let local = local.to_string_lossy();
        self.run(Some(serial), &["push", &local, remote])?.into_result().map(|_| ())
    }

    pub fn pull(&self, serial: &str, remote: &str, local: &Path) -> Result<()> {
        let local = local.to_string_lossy();
        self.run(Some(serial), &["pull", "-a", remote, &local])?.into_result().map(|_| ())
    }

    /// Android 11+ indexes pushed files on its own; older versions need a nudge so the
    /// songs show up in music players.
    pub fn media_scan(&self, serial: &str, paths: &[String]) {
        if paths.is_empty() || self.sdk_level(serial) >= 30 {
            return;
        }
        for chunk in paths.chunks(25) {
            let cmd: Vec<String> = chunk
                .iter()
                .map(|p| {
                    format!(
                        "am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d {} >/dev/null 2>&1",
                        sh_quote(&format!("file://{p}"))
                    )
                })
                .collect();
            let _ = self.shell_lenient(serial, &cmd.join("; "));
        }
    }
}

pub fn parse_devices(out: &str) -> Vec<Device> {
    out.lines()
        .skip(1)
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('*') {
                return None;
            }
            let mut parts = line.split_whitespace();
            let serial = parts.next()?.to_string();
            let state = parts.next()?.to_string();
            let model = parts
                .find_map(|p| p.strip_prefix("model:"))
                .unwrap_or("")
                .to_string();
            Some(Device { serial, state, model })
        })
        .collect()
}

pub fn parse_file_list(out: &str) -> Vec<RemoteFile> {
    out.lines()
        .filter_map(|line| {
            let (size, path) = line.split_once(' ')?;
            let size: u64 = size.parse().ok()?;
            let rel = path.strip_prefix("./")?;
            if rel.is_empty() {
                return None;
            }
            Some(RemoteFile { rel: rel.to_string(), size })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_devices() {
        let out = "List of devices attached\n\
                   R58M123ABC  device usb:1-1 product:x model:SM_G991B device:o1s transport_id:1\n\
                   192.168.1.5:41235  unauthorized transport_id:2\n\n";
        let d = parse_devices(out);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].model, "SM_G991B");
        assert!(d[0].ready() && !d[0].wireless());
        assert!(!d[1].ready() && d[1].wireless());
        assert_eq!(d[0].label(), "SM G991B (USB)");
    }

    #[test]
    fn parses_file_list() {
        let out = "123 ./Rock/My Song.mp3\n45 ./a b/c d.flac\ngarbage\n9 ./x y z.m4a\n";
        let f = parse_file_list(out);
        assert_eq!(f.len(), 3);
        assert_eq!(f[0].rel, "Rock/My Song.mp3");
        assert_eq!(f[0].size, 123);
        assert_eq!(f[2].rel, "x y z.m4a");
    }

    #[test]
    fn quotes() {
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
    }
}
