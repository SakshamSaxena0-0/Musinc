//! The Musinc window: state, user flow and background workers.
//!
//! UX flow: open the app -> it scans by itself once the phone and folders are ready ->
//! review what's missing -> one glossy "Sync" button -> success screen (rescan confirms).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, Color32, Layout, RichText, Sense, Stroke};

use crate::adb::{self, Adb, Device};
use crate::config::Config;
use crate::sync::{self, Action, Direction, Entry, Item, MatchMode};
use crate::ui_kit::{self as k, font, W};

const ROW_H: f32 = 52.0;

enum Msg {
    AdbFound(Option<PathBuf>),
    AdbDownloaded(Result<PathBuf, String>),
    Devices(Result<Vec<Device>, String>),
    Log(String),
    Status(String),
    Progress { done: u64, total: u64, index: usize, count: usize, current: String },
    ScanDone(Result<ScanOut, String>),
    ItemDone(usize, Result<(), String>),
    SyncDone { copied: usize, failed: usize, cancelled: bool, bytes: u64 },
    WifiStatus(String, bool),
    Mdns(Vec<String>, Vec<String>),
    Dirs(String, Result<Vec<String>, String>),
}

pub struct ScanOut {
    items: Vec<Item>,
    pc: (usize, u64),
    phone: (usize, u64),
}

/// Sends messages to the UI thread and wakes it up.
#[derive(Clone)]
struct Sink {
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl Sink {
    fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        self.ctx.request_repaint();
    }
    fn log(&self, s: impl Into<String>) {
        self.send(Msg::Log(s.into()));
    }
    fn status(&self, s: impl Into<String>) {
        self.send(Msg::Status(s.into()));
    }
}

#[derive(PartialEq, Clone, Copy)]
enum AdbState {
    Searching,
    Missing,
    Downloading,
    Ready,
}

#[derive(PartialEq, Clone, Copy)]
enum Task {
    Scanning,
    Syncing,
}

#[derive(PartialEq, Clone, Copy)]
enum Filter {
    All,
    ToPhone,
    ToPc,
    Differs,
}

#[derive(Default)]
struct WifiDialog {
    open: bool,
    pair_addr: String,
    pair_code: String,
    connect_addr: String,
    status: String,
    busy: bool,
}

#[derive(Default)]
struct Browser {
    open: bool,
    path: String,
    dirs: Vec<String>,
    loading: bool,
    error: String,
}

/// What a scan was run against, so a sync uses exactly the same folders.
#[derive(Clone)]
struct ScanTarget {
    serial: String,
    pc_root: PathBuf,
    phone_root: String,
}

struct SyncProgress {
    done: u64,
    total: u64,
    index: usize,
    count: usize,
    current: String,
    started: Instant,
}

struct Toast {
    text: String,
    color: Color32,
    at: Instant,
}

pub struct App {
    grain: egui::TextureHandle,
    cfg: Config,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
    adb: Option<Adb>,
    adb_state: AdbState,
    adb_error: String,
    devices: Vec<Device>,
    last_ready_serial: Option<String>,
    polling: bool,
    last_poll: Instant,
    items: Vec<Item>,
    stats: Option<((usize, u64), (usize, u64))>,
    scanned: Option<ScanTarget>,
    want_scan: bool,
    filter: Filter,
    search: String,
    task: Option<Task>,
    cancel: Arc<AtomicBool>,
    progress: Option<SyncProgress>,
    status: String,
    toast: Option<Toast>,
    log: Vec<String>,
    show_log: bool,
    show_help: bool,
    wifi: WifiDialog,
    browser: Browser,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        k::setup_fonts(&cc.egui_ctx);
        k::setup_style(&cc.egui_ctx);
        let (tx, rx) = channel();
        let cfg = Config::load();
        let app = App {
            grain: k::make_grain(&cc.egui_ctx),
            wifi: WifiDialog { connect_addr: cfg.wifi_address.clone(), ..Default::default() },
            cfg,
            tx,
            rx,
            ctx: cc.egui_ctx.clone(),
            adb: None,
            adb_state: AdbState::Searching,
            adb_error: String::new(),
            devices: Vec::new(),
            last_ready_serial: None,
            polling: false,
            last_poll: Instant::now(),
            items: Vec::new(),
            stats: None,
            scanned: None,
            want_scan: true,
            filter: Filter::All,
            search: String::new(),
            task: None,
            cancel: Arc::new(AtomicBool::new(false)),
            progress: None,
            status: String::new(),
            toast: None,
            log: Vec::new(),
            show_log: false,
            show_help: false,
            browser: Browser::default(),
        };
        app.spawn(|s| s.send(Msg::AdbFound(adb::find_adb())));
        app
    }

    fn sink(&self) -> Sink {
        Sink { tx: self.tx.clone(), ctx: self.ctx.clone() }
    }

    fn spawn(&self, f: impl FnOnce(Sink) + Send + 'static) {
        let s = self.sink();
        std::thread::spawn(move || f(s));
    }

    fn push_log(&mut self, s: String) {
        self.log.push(s);
        if self.log.len() > 2000 {
            self.log.drain(..500);
        }
    }

    fn toast(&mut self, text: impl Into<String>, color: Color32) {
        self.toast = Some(Toast { text: text.into(), color, at: Instant::now() });
    }

    fn selected_device(&self) -> Option<&Device> {
        self.devices.iter().find(|d| d.serial == self.cfg.device)
    }

    fn ready_device(&self) -> Option<&Device> {
        self.selected_device().filter(|d| d.ready())
    }

    fn phone_root(&self) -> String {
        let p = self.cfg.phone_folder.trim().replace('\\', "/");
        let t = p.trim_end_matches('/');
        if t.is_empty() { "/".into() } else { t.to_string() }
    }

    fn pc_ok(&self) -> bool {
        !self.cfg.pc_folder.trim().is_empty() && Path::new(self.cfg.pc_folder.trim()).is_dir()
    }

    /// What is stopping a scan, in plain words (None = good to go).
    fn blocker(&self) -> Option<&'static str> {
        match self.adb_state {
            AdbState::Searching => return Some("Getting ready…"),
            AdbState::Missing | AdbState::Downloading => return Some("Finish the one-time setup to begin"),
            AdbState::Ready => {}
        }
        if self.ready_device().is_none() {
            return Some(if self.devices.iter().any(|d| d.state == "unauthorized") {
                "Tap \"Allow\" on your phone"
            } else {
                "Connect your phone to start"
            });
        }
        if !self.pc_ok() {
            return Some("Choose your PC music folder");
        }
        None
    }

    fn counts(&self) -> ((usize, u64), (usize, u64), usize) {
        let mut tp = (0, 0);
        let mut tc = (0, 0);
        let mut df = 0;
        for i in &self.items {
            match i.action {
                Action::ToPhone => {
                    tp.0 += 1;
                    tp.1 += i.size;
                }
                Action::ToPc => {
                    tc.0 += 1;
                    tc.1 += i.size;
                }
                Action::Differs => df += 1,
            }
        }
        (tp, tc, df)
    }

    fn selection(&self) -> (usize, u64) {
        self.items
            .iter()
            .filter(|i| i.checked && !i.done && i.action != Action::Differs)
            .fold((0, 0), |(n, b), i| (n + 1, b + i.size))
    }

    fn settings_changed(&mut self) {
        self.cfg.save();
        self.want_scan = true;
    }

    // ------------------------------------------------------------------ messages

    fn handle_messages(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::AdbFound(Some(p)) | Msg::AdbDownloaded(Ok(p)) => self.adb_ready(p),
                Msg::AdbFound(None) => self.adb_state = AdbState::Missing,
                Msg::AdbDownloaded(Err(e)) => {
                    self.adb_state = AdbState::Missing;
                    self.adb_error = e.clone();
                    self.push_log(format!("Download failed: {e}"));
                }
                Msg::Devices(r) => {
                    self.polling = false;
                    self.last_poll = Instant::now();
                    match r {
                        Ok(d) => self.set_devices(d),
                        Err(e) => self.push_log(format!("adb: {e}")),
                    }
                }
                Msg::Log(s) => self.push_log(s),
                Msg::Status(s) => self.status = s,
                Msg::Progress { done, total, index, count, current } => {
                    if let Some(p) = &mut self.progress {
                        p.done = done;
                        p.total = total;
                        p.index = index;
                        p.count = count;
                        p.current = current;
                    }
                }
                Msg::ScanDone(r) => {
                    self.task = None;
                    match r {
                        Ok(out) => {
                            self.items = out.items;
                            self.stats = Some((out.pc, out.phone));
                        }
                        Err(e) => {
                            self.scanned = None;
                            self.stats = None;
                            self.toast(format!("Scan failed: {e}"), k::RED);
                            self.push_log(format!("Scan failed: {e}"));
                        }
                    }
                }
                Msg::ItemDone(i, r) => {
                    if let Some(it) = self.items.get_mut(i) {
                        match r {
                            Ok(()) => {
                                it.done = true;
                                it.checked = false;
                                it.error = None;
                            }
                            Err(e) => it.error = Some(e),
                        }
                    }
                }
                Msg::SyncDone { copied, failed, cancelled, bytes } => {
                    self.task = None;
                    let took = self.progress.take().map(|p| p.started.elapsed().as_secs_f64()).unwrap_or(0.0);
                    let songs = if copied == 1 { "song" } else { "songs" };
                    let summary = format!(
                        "Copied {copied} {songs} · {} in {}",
                        sync::human_size(bytes),
                        k::human_duration(took)
                    );
                    self.push_log(summary.clone());
                    if cancelled {
                        self.toast(format!("Stopped. {summary}"), k::AMBER);
                    } else if failed > 0 {
                        self.toast(format!("{summary} · {failed} failed - hover the red rows to see why"), k::AMBER);
                    } else {
                        self.toast(format!("✓  {summary}"), k::GREEN);
                        self.want_scan = true; // confirm with a fresh scan -> "Everything's in sync"
                    }
                }
                Msg::WifiStatus(s, done) => {
                    self.wifi.status = s;
                    if done {
                        self.wifi.busy = false;
                    }
                }
                Msg::Mdns(connect, pairing) => {
                    self.wifi.busy = false;
                    if let Some(a) = connect.first() {
                        self.wifi.connect_addr = a.clone();
                    }
                    if let Some(a) = pairing.first() {
                        self.wifi.pair_addr = a.clone();
                    }
                    self.wifi.status = if connect.is_empty() && pairing.is_empty() {
                        "No phone found. Check that Wireless debugging is on and both are on the same Wi-Fi.".into()
                    } else {
                        format!("Found {} phone(s) ready to connect, {} waiting to pair.", connect.len(), pairing.len())
                    };
                }
                Msg::Dirs(path, r) => {
                    if path == self.browser.path {
                        self.browser.loading = false;
                        match r {
                            Ok(d) => {
                                self.browser.dirs = d;
                                self.browser.error.clear();
                            }
                            Err(e) => self.browser.error = e,
                        }
                    }
                }
            }
        }
    }

    fn adb_ready(&mut self, exe: PathBuf) {
        let a = Adb::new(exe);
        self.push_log(format!("Using adb: {}", a.exe().display()));
        self.adb = Some(a.clone());
        self.adb_state = AdbState::Ready;
        self.polling = true;
        let wifi = self.cfg.wifi_address.trim().to_string();
        self.spawn(move |s| {
            if let Err(e) = a.start_server() {
                s.log(format!("adb start-server: {e}"));
            }
            let mut devs = a.devices();
            let none_ready = devs.as_ref().map(|d| !d.iter().any(|d| d.ready())).unwrap_or(true);
            if none_ready && !wifi.is_empty() {
                match a.connect(&wifi) {
                    Ok(m) => s.log(m),
                    Err(e) => s.log(format!("Wi-Fi reconnect to {wifi} failed: {e}")),
                }
                devs = a.devices();
            }
            s.send(Msg::Devices(devs));
        });
    }

    fn set_devices(&mut self, d: Vec<Device>) {
        self.devices = d;
        if self.ready_device().is_none() {
            if let Some(first) = self.devices.iter().find(|d| d.ready()) {
                self.cfg.device = first.serial.clone();
                self.cfg.save();
            }
        }
        let now_ready = self.ready_device().map(|d| d.serial.clone());
        if now_ready.is_some() && now_ready != self.last_ready_serial {
            self.want_scan = true; // phone (re)connected: refresh automatically
        }
        self.last_ready_serial = now_ready;
    }

    fn poll_devices(&mut self) {
        if self.adb_state != AdbState::Ready
            || self.polling
            || self.task == Some(Task::Syncing)
            || self.last_poll.elapsed() < Duration::from_secs(3)
        {
            return;
        }
        let Some(a) = self.adb.clone() else { return };
        self.polling = true;
        self.spawn(move |s| s.send(Msg::Devices(a.devices())));
    }

    // ------------------------------------------------------------------ actions

    fn start_scan(&mut self) {
        let Some(a) = self.adb.clone() else { return };
        if self.blocker().is_some() {
            return;
        }
        let Some(dev) = self.ready_device().cloned() else { return };
        let target = ScanTarget {
            serial: dev.serial.clone(),
            pc_root: PathBuf::from(self.cfg.pc_folder.trim()),
            phone_root: self.phone_root(),
        };
        self.cfg.save();
        self.want_scan = false;
        self.scanned = Some(target.clone());
        self.task = Some(Task::Scanning);
        self.status = "Scanning…".into();
        let (audio_only, mode, dir) = (self.cfg.audio_only, self.cfg.match_mode, self.cfg.direction);
        self.spawn(move |s| {
            let r = scan(&s, &a, &target, audio_only, mode, dir);
            s.send(Msg::ScanDone(r));
        });
    }

    fn start_sync(&mut self) {
        let (Some(a), Some(t)) = (self.adb.clone(), self.scanned.clone()) else { return };
        let jobs: Vec<(usize, Item)> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.checked && !i.done && i.action != Action::Differs)
            .map(|(n, i)| (n, i.clone()))
            .collect();
        if jobs.is_empty() {
            return;
        }
        if !self.devices.iter().any(|d| d.serial == t.serial && d.ready()) {
            self.toast("The phone that was scanned is no longer connected.", k::RED);
            return;
        }
        for (n, _) in &jobs {
            self.items[*n].error = None;
        }
        self.toast = None;
        self.cancel.store(false, Ordering::SeqCst);
        let cancel = self.cancel.clone();
        self.task = Some(Task::Syncing);
        self.progress = Some(SyncProgress {
            done: 0,
            total: jobs.iter().map(|(_, i)| i.size).sum(),
            index: 0,
            count: jobs.len(),
            current: String::new(),
            started: Instant::now(),
        });
        self.spawn(move |s| run_sync(&s, &a, &t, jobs, &cancel));
    }

    fn retry_failed(&mut self) {
        for it in &mut self.items {
            if it.error.is_some() && !it.done {
                it.checked = true;
            }
        }
        self.start_sync();
    }

    fn pick_pc_folder(&mut self) {
        let mut dlg = rfd::FileDialog::new().set_title("Choose your PC music folder");
        if self.pc_ok() {
            dlg = dlg.set_directory(self.cfg.pc_folder.trim());
        }
        if let Some(p) = dlg.pick_folder() {
            self.cfg.pc_folder = p.display().to_string();
            self.items.clear();
            self.stats = None;
            self.scanned = None;
            self.settings_changed();
        }
    }

    fn visible(&self, it: &Item) -> bool {
        let f = match self.filter {
            Filter::All => true,
            Filter::ToPhone => it.action == Action::ToPhone,
            Filter::ToPc => it.action == Action::ToPc,
            Filter::Differs => it.action == Action::Differs,
        };
        f && (self.search.is_empty() || it.rel.to_lowercase().contains(&self.search.to_lowercase()))
    }

    fn set_checked(&mut self, v: bool) {
        let vis: Vec<bool> = self.items.iter().map(|i| self.visible(i)).collect();
        for (it, vis) in self.items.iter_mut().zip(vis) {
            if vis && it.action != Action::Differs && !it.done {
                it.checked = v;
            }
        }
    }

    // ------------------------------------------------------------------ header

    fn ui_header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Musinc").font(font(30.0, W::XBold)));
                ui.label(RichText::new("Keep your music in sync between your PC and your phone.").color(k::DIM));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (text, color) = match self.adb_state {
                    AdbState::Searching => ("Starting…".to_string(), k::DIM),
                    AdbState::Missing | AdbState::Downloading => ("Setup needed".to_string(), k::AMBER),
                    AdbState::Ready => match self.selected_device() {
                        Some(d) if d.ready() => {
                            let how = if d.wireless() { "Wi-Fi" } else { "USB" };
                            let name = if d.model.is_empty() { d.serial.clone() } else { d.model.replace('_', " ") };
                            (format!("{name} · {how}"), k::GREEN)
                        }
                        _ if self.devices.iter().any(|d| d.state == "unauthorized") => {
                            ("Waiting for \"Allow\"".to_string(), k::AMBER)
                        }
                        _ => ("No phone connected".to_string(), k::RED),
                    },
                };
                k::status_pill(ui, &text, color);
            });
        });
    }

    // ------------------------------------------------------------------ hero: PC ⇄ Phone

    fn ui_hero(&mut self, ui: &mut egui::Ui) {
        let gap = 14.0;
        let conn_w = 130.0;
        let card_w = ((ui.available_width() - conn_w - gap * 2.0) / 2.0).max(240.0);
        let card_h = 206.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let down = Layout::top_down(Align::Min);
            let r1 = ui
                .allocate_ui_with_layout(egui::vec2(card_w, card_h), down, |ui| self.ui_pc_card(ui, card_w, card_h))
                .response
                .rect;
            let (cr, _) = ui.allocate_exact_size(egui::vec2(conn_w, r1.height()), Sense::hover());
            self.paint_connector(ui, cr);
            ui.allocate_ui_with_layout(egui::vec2(card_w, card_h), down, |ui| self.ui_phone_card(ui, card_w, card_h));
        });
    }

    fn card_frame<R>(ui: &mut egui::Ui, w: f32, h: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        k::card(ui, |ui| {
            ui.set_width(w - 38.0);
            ui.set_min_height(h - 38.0);
            add(ui)
        })
        .inner
    }

    fn stats_line(&self, ui: &mut egui::Ui, side: usize) {
        let text = match (self.stats, self.task) {
            (_, Some(Task::Scanning)) => RichText::new("Scanning…").color(k::DIM),
            (Some((pc, ph)), _) => {
                let (n, b) = if side == 0 { pc } else { ph };
                RichText::new(format!("{} songs · {}", k::human_count(n), sync::human_size(b))).color(k::DIM)
            }
            _ => RichText::new("Not scanned yet").color(k::FAINT),
        };
        ui.label(text.font(font(12.5, W::Mono)));
    }

    fn ui_pc_card(&mut self, ui: &mut egui::Ui, w: f32, h: f32) {
        let busy = self.task.is_some();
        Self::card_frame(ui, w, h, |ui| {
            ui.horizontal(|ui| {
                k::icon_badge(ui, "💻", k::BLUE);
                ui.vertical(|ui| {
                    k::caption(ui, "THIS PC");
                    if self.pc_ok() {
                        let name = Path::new(self.cfg.pc_folder.trim())
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| self.cfg.pc_folder.clone());
                        ui.add(egui::Label::new(RichText::new(name).font(font(17.0, W::Bold))).truncate());
                    } else {
                        ui.label(RichText::new("No folder chosen").font(font(17.0, W::Bold)).color(k::FAINT));
                    }
                });
            });
            ui.add_space(4.0);
            if self.pc_ok() {
                ui.add(egui::Label::new(RichText::new(self.cfg.pc_folder.trim()).font(font(12.0, W::Mono)).color(k::FAINT)).truncate())
                    .on_hover_text(self.cfg.pc_folder.trim());
                self.stats_line(ui, 0);
            } else {
                ui.label(RichText::new("Pick the folder where your music lives on this computer.").color(k::DIM));
            }
            ui.add_space(6.0);
            let clicked = if self.pc_ok() {
                k::steel_button(ui, "Change folder", !busy).clicked()
            } else {
                k::primary_button(ui, "Choose folder", !busy).clicked()
            };
            if clicked {
                self.pick_pc_folder();
            }
        });
    }

    fn ui_phone_card(&mut self, ui: &mut egui::Ui, w: f32, h: f32) {
        let busy = self.task.is_some();
        Self::card_frame(ui, w, h, |ui| {
            // ---- one-time setup: adb missing
            if matches!(self.adb_state, AdbState::Missing | AdbState::Downloading | AdbState::Searching) {
                ui.horizontal(|ui| {
                    k::icon_badge(ui, "🧰", k::AMBER);
                    ui.vertical(|ui| {
                        k::caption(ui, "ONE-TIME SETUP");
                        ui.label(RichText::new("Install phone tools").font(font(17.0, W::Bold)));
                    });
                });
                ui.label(RichText::new("Musinc uses Google's free Android platform-tools (about 7 MB) to talk to your phone.").color(k::DIM));
                if !self.adb_error.is_empty() {
                    ui.colored_label(k::RED, &self.adb_error);
                }
                ui.horizontal(|ui| match self.adb_state {
                    AdbState::Downloading | AdbState::Searching => {
                        ui.spinner();
                        ui.label(RichText::new(if self.adb_state == AdbState::Searching { "Looking…" } else { "Downloading…" }).color(k::DIM));
                    }
                    _ => {
                        if k::primary_button(ui, "Download & install", true).clicked() {
                            self.adb_state = AdbState::Downloading;
                            self.adb_error.clear();
                            self.spawn(|s| s.send(Msg::AdbDownloaded(adb::download_platform_tools())));
                        }
                        if k::link(ui, "I already have it").clicked() {
                            self.adb_state = AdbState::Searching;
                            self.spawn(|s| s.send(Msg::AdbFound(adb::find_adb())));
                        }
                    }
                });
                return;
            }

            let ready = self.ready_device().cloned();
            match ready {
                // ---- connected
                Some(dev) => {
                    ui.horizontal(|ui| {
                        k::icon_badge(ui, "📱", k::GREEN);
                        ui.vertical(|ui| {
                            k::caption(ui, if dev.wireless() { "PHONE · WI-FI" } else { "PHONE · USB" });
                            let ready_devs: Vec<Device> = self.devices.iter().filter(|d| d.ready()).cloned().collect();
                            let name = |d: &Device| if d.model.is_empty() { d.serial.clone() } else { d.model.replace('_', " ") };
                            if ready_devs.len() > 1 && !busy {
                                egui::ComboBox::from_id_salt("device")
                                    .selected_text(RichText::new(name(&dev)).font(font(16.0, W::Bold)))
                                    .show_ui(ui, |ui| {
                                        for d in &ready_devs {
                                            if ui.selectable_label(d.serial == self.cfg.device, d.label()).clicked() {
                                                self.cfg.device = d.serial.clone();
                                                self.items.clear();
                                                self.stats = None;
                                                self.scanned = None;
                                                self.settings_changed();
                                            }
                                        }
                                    });
                            } else {
                                ui.add(egui::Label::new(RichText::new(name(&dev)).font(font(17.0, W::Bold))).truncate());
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(self.phone_root()).font(font(12.0, W::Mono)).color(k::FAINT)).truncate());
                    self.stats_line(ui, 1);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if k::steel_button(ui, "Change folder", !busy).clicked() {
                            let start = self.phone_root();
                            self.open_browser(start);
                        }
                        if k::steel_button(ui, "Wi-Fi", !busy).on_hover_text("Connect without a cable").clicked() {
                            self.wifi.open = true;
                        }
                    });
                }
                // ---- waiting for the "Allow" prompt
                None if self.devices.iter().any(|d| d.state == "unauthorized") => {
                    ui.horizontal(|ui| {
                        k::icon_badge(ui, "🔐", k::AMBER);
                        ui.vertical(|ui| {
                            k::caption(ui, "PHONE");
                            ui.label(RichText::new("Tap \"Allow\" on your phone").font(font(17.0, W::Bold)));
                        });
                    });
                    ui.label(RichText::new("A USB debugging prompt is waiting on the phone's screen. Tick \"Always allow from this computer\" so you're only asked once.").color(k::DIM));
                }
                // ---- nothing connected: guided steps
                None => {
                    ui.horizontal(|ui| {
                        k::icon_badge(ui, "📱", k::DIM);
                        ui.vertical(|ui| {
                            k::caption(ui, "PHONE");
                            ui.label(RichText::new("Connect your phone").font(font(17.0, W::Bold)));
                        });
                    });
                    for (n, t) in [("1", "Turn on USB debugging on the phone"), ("2", "Plug in the cable and tap \"Allow\"")] {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(n).font(font(12.0, W::MonoBold)).color(k::BONE));
                            ui.label(RichText::new(t).color(k::DIM));
                        });
                    }
                    ui.horizontal(|ui| {
                        if k::steel_button(ui, "Use Wi-Fi instead", true).clicked() {
                            self.wifi.open = true;
                        }
                        if k::link(ui, "How?").clicked() {
                            self.show_help = true;
                        }
                    });
                }
            }
        });
    }

    /// The arrows between the two cards: counts before syncing, moving dots while syncing.
    fn paint_connector(&self, ui: &egui::Ui, r: egui::Rect) {
        let p = ui.painter();
        let (x0, x1) = (r.left() + 10.0, r.right() - 10.0);
        let (y_top, y_bot) = (r.center().y - 22.0, r.center().y + 22.0);
        let scanned = self.stats.is_some() && self.task != Some(Task::Scanning);
        let ((np, _), (nc, _), _) = self.counts();

        if self.task == Some(Task::Scanning) {
            let t = ui.input(|i| i.time) as f32;
            for i in 0..5 {
                let phase = (t * 0.8 + i as f32 / 5.0).fract();
                let x = egui::lerp(x0..=x1, phase);
                let a = (phase * std::f32::consts::PI).sin();
                p.circle_filled(egui::pos2(x, r.center().y), 3.0, k::BONE.gamma_multiply(a));
            }
            p.text(egui::pos2(r.center().x, r.center().y + 22.0), Align2::CENTER_CENTER, "comparing", font(11.0, W::Mono), k::FAINT);
            return;
        }
        if !scanned {
            k::dashed(p, egui::pos2(x0, r.center().y), egui::pos2(x1, r.center().y), k::white(60));
            p.circle_filled(r.center(), 16.0, Color32::from_rgb(10, 10, 10));
            p.text(r.center() - egui::vec2(0.0, 1.0), Align2::CENTER_CENTER, "⇄", font(18.0, W::Medium), k::DIM);
            return;
        }
        if np == 0 && nc == 0 {
            p.line_segment([egui::pos2(x0, r.center().y), egui::pos2(x1, r.center().y)], Stroke::new(1.5, k::GREEN.gamma_multiply(0.5)));
            p.circle_filled(r.center(), 19.0, Color32::from_rgb(10, 22, 14));
            p.circle_stroke(r.center(), 19.0, Stroke::new(1.5, k::GREEN));
            p.text(r.center(), Align2::CENTER_CENTER, "✓", font(18.0, W::Bold), k::GREEN);
            p.text(egui::pos2(r.center().x, r.center().y + 34.0), Align2::CENTER_CENTER, "in sync", font(11.5, W::MonoBold), k::GREEN);
            return;
        }
        let syncing = self.task == Some(Task::Syncing);
        let t = ui.input(|i| i.time) as f32;
        let lanes = [
            (y_top, np, k::BLUE, egui::pos2(x0, y_top), egui::pos2(x1, y_top)),
            (y_bot, nc, k::GREEN, egui::pos2(x1, y_bot), egui::pos2(x0, y_bot)),
        ];
        for (y, n, color, from, to) in lanes {
            if n == 0 {
                k::dashed(p, egui::pos2(x0, y), egui::pos2(x1, y), k::white(40));
                continue;
            }
            k::arrow(p, from, to, color.gamma_multiply(if syncing { 0.45 } else { 0.9 }), 2.0);
            if syncing {
                for i in 0..3 {
                    let phase = (t * 0.9 + i as f32 / 3.0).fract();
                    let pos = from + (to - from) * phase;
                    p.circle_filled(pos, 3.5, color);
                }
            }
            p.text(egui::pos2(r.center().x, y - 13.0), Align2::CENTER_CENTER, k::human_count(n), font(13.0, W::MonoBold), color);
        }
        // tiny legend so the numbers explain themselves
        p.text(egui::pos2(r.center().x, y_top + 12.0), Align2::CENTER_CENTER, "to phone", font(10.5, W::Mono), k::FAINT);
        p.text(egui::pos2(r.center().x, y_bot + 12.0), Align2::CENTER_CENTER, "to PC", font(10.5, W::Mono), k::FAINT);
    }

    // ------------------------------------------------------------------ options row

    fn ui_options(&mut self, ui: &mut egui::Ui) {
        let busy = self.task.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(40.0);
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.label(RichText::new("Copy").color(k::DIM));
                let dirs = [
                    (Direction::Both, "Both ways".to_string()),
                    (Direction::ToPhone, "PC → Phone".to_string()),
                    (Direction::ToPc, "Phone → PC".to_string()),
                ];
                if k::segmented(ui, &mut self.cfg.direction, &dirs) {
                    self.settings_changed();
                }
                ui.add_space(14.0);
                ui.label(RichText::new("Same song if").color(k::DIM)).on_hover_text(
                    "Folder + name: Rock/Song.mp3 must be Rock/Song.mp3 on the other side.\nName only: use this if your folders are organised differently on each side.",
                );
                let modes = [(MatchMode::Path, "Folder + name".to_string()), (MatchMode::Name, "Name only".to_string())];
                if k::segmented(ui, &mut self.cfg.match_mode, &modes) {
                    self.settings_changed();
                }
                ui.add_space(14.0);
                if k::toggle(ui, &mut self.cfg.audio_only)
                    .on_hover_text("Off = also sync cover images, lyrics files and playlists")
                    .changed()
                {
                    self.settings_changed();
                }
                ui.label(RichText::new("Audio files only").color(k::DIM));
            });
        });
    }

    // ------------------------------------------------------------------ results

    fn ui_results(&mut self, ui: &mut egui::Ui) {
        // Scanning / not ready / in sync states get a big friendly placeholder.
        let placeholder = |ui: &mut egui::Ui, icon: &str, color: Color32, title: &str, body: &str| {
            ui.add_space(ui.available_height() * 0.18);
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 32.0, color.gamma_multiply(0.12));
                ui.painter().circle_stroke(r.center(), 32.0, Stroke::new(1.5, color.gamma_multiply(0.6)));
                ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, font(26.0, W::Bold), color);
                ui.add_space(8.0);
                ui.label(RichText::new(title).font(font(20.0, W::Bold)));
                ui.label(RichText::new(body).color(k::DIM));
            });
        };

        if self.task == Some(Task::Scanning) {
            ui.add_space(ui.available_height() * 0.2);
            ui.vertical_centered(|ui| {
                ui.add(egui::Spinner::new().size(34.0).color(k::BONE));
                ui.add_space(8.0);
                ui.label(RichText::new("Comparing your libraries").font(font(20.0, W::Bold)));
                ui.label(RichText::new(&self.status).color(k::DIM));
            });
            return;
        }
        if self.scanned.is_none() || self.stats.is_none() {
            let body = self.blocker().unwrap_or("Press Scan to compare your folders.");
            placeholder(ui, "♪", k::DIM, "Your differences will appear here", body);
            return;
        }
        if self.items.is_empty() {
            let n = self.stats.map(|(pc, _)| pc.0).unwrap_or(0);
            placeholder(ui, "✓", k::GREEN, "Everything's in sync", &format!("{} songs on both sides. Nothing to copy.", k::human_count(n)));
            return;
        }

        // ---- toolbar
        let idle = self.task.is_none();
        let ((np, _), (nc, _), nd) = self.counts();
        ui.horizontal(|ui| {
            let mut opts = vec![(Filter::All, format!("All {}", self.items.len()))];
            if np > 0 {
                opts.push((Filter::ToPhone, format!("To phone {np}")));
            }
            if nc > 0 {
                opts.push((Filter::ToPc, format!("To PC {nc}")));
            }
            if nd > 0 {
                opts.push((Filter::Differs, format!("Conflicts {nd}")));
            }
            if !opts.iter().any(|(f, _)| *f == self.filter) {
                self.filter = Filter::All;
            }
            k::segmented(ui, &mut self.filter, &opts);
            ui.add_space(6.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("🔍  Search songs")
                    .font(font(13.5, W::Medium))
                    .desired_width(220.0)
                    .margin(egui::Margin::symmetric(10, 8)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(idle, |ui| {
                    if k::link(ui, "Select none").clicked() {
                        self.set_checked(false);
                    }
                    if k::link(ui, "Select all").clicked() {
                        self.set_checked(true);
                    }
                });
            });
        });
        ui.add_space(6.0);

        // ---- list
        let rows: Vec<usize> = (0..self.items.len()).filter(|&i| self.visible(&self.items[i])).collect();
        k::card(ui, |ui| {
            ui.set_width(ui.available_width());
            if rows.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    ui.label(RichText::new("No songs match your search.").color(k::DIM));
                    ui.add_space(20.0);
                });
                return;
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, ROW_H, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for &i in &rows[range] {
                    self.ui_row(ui, i, idle);
                }
            });
        });
    }

    fn ui_row(&mut self, ui: &mut egui::Ui, i: usize, idle: bool) {
        let w = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(egui::vec2(w, ROW_H), Sense::click());
        let it = &mut self.items[i];
        let copyable = it.action != Action::Differs && !it.done;
        if resp.clicked() && idle && copyable {
            it.checked = !it.checked;
        }
        if !ui.is_rect_visible(r) {
            return;
        }
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(r.shrink2(egui::vec2(0.0, 2.0)), 12.0, k::white(10));
        }
        let cy = r.center().y;
        let mut x = r.left() + 10.0;
        k::paint_check(p, egui::Rect::from_center_size(egui::pos2(x + 9.0, cy), egui::vec2(18.0, 18.0)), it.checked, idle && copyable);
        x += 32.0;
        let (label, color) = match it.action {
            Action::ToPhone => ("TO PHONE", k::BLUE),
            Action::ToPc => ("TO PC", k::GREEN),
            Action::Differs => ("CONFLICT", k::AMBER),
        };
        let chip_w = k::paint_chip(p, egui::pos2(x, cy), label, color);
        x += chip_w.max(78.0) + 12.0;

        // right side: status + size
        let mut right = r.right() - 12.0;
        if it.done {
            p.text(egui::pos2(right, cy), Align2::RIGHT_CENTER, "✓", font(16.0, W::Bold), k::GREEN);
            right -= 24.0;
        } else if it.error.is_some() {
            p.text(egui::pos2(right, cy), Align2::RIGHT_CENTER, "✕", font(16.0, W::Bold), k::RED);
            right -= 24.0;
        }
        let size = if it.action == Action::Differs {
            format!("PC {} · phone {}", sync::human_size(it.size), sync::human_size(it.other_size))
        } else {
            sync::human_size(it.size)
        };
        let sr = p.text(egui::pos2(right, cy), Align2::RIGHT_CENTER, size, font(12.5, W::Mono), k::DIM);
        let text_w = (sr.left() - 16.0 - x).max(40.0);

        // song name + folder, two lines
        let (folder, name) = match it.rel.rsplit_once('/') {
            Some((f, n)) => (f.to_string(), n.to_string()),
            None => (String::new(), it.rel.clone()),
        };
        let name_color = if it.done { k::DIM } else { k::BONE };
        k::paint_text_trunc(p, egui::pos2(x, cy - 9.0), &name, font(14.5, W::Semi), name_color, text_w);
        let folder = if folder.is_empty() { "(top folder)".to_string() } else { folder };
        k::paint_text_trunc(p, egui::pos2(x, cy + 10.0), &folder, font(12.0, W::Medium), k::FAINT, text_w);

        if let Some(e) = &it.error {
            resp.on_hover_text(format!("Couldn't copy: {e}"));
        } else if it.action == Action::Differs {
            resp.on_hover_text("This song is on both sides but the files differ (usually edited tags).\nMusinc never overwrites, so it's left alone.");
        } else if idle {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
    }

    // ------------------------------------------------------------------ bottom action bar

    fn ui_action_bar(&mut self, ui: &mut egui::Ui) {
        if let Some(pr) = &self.progress {
            let frac = if pr.total > 0 { pr.done as f32 / pr.total as f32 } else { 0.0 };
            let secs = pr.started.elapsed().as_secs_f64().max(0.001);
            let speed = pr.done as f64 / secs;
            let left = if speed > 1.0 { (pr.total.saturating_sub(pr.done)) as f64 / speed } else { 0.0 };
            let (index, count, current, done, total) = (pr.index, pr.count, pr.current.clone(), pr.done, pr.total);
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Copying {} of {}", index.max(1), count)).font(font(15.0, W::Bold)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{:.0}%", frac * 100.0)).font(font(22.0, W::MonoBold)));
                    ui.add(egui::Label::new(RichText::new(current).color(k::DIM)).truncate());
                });
            });
            k::progress_bar(ui, frac);
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let mut info = format!("{} of {}", sync::human_size(done), sync::human_size(total));
                if done > 0 && secs > 1.5 {
                    info = format!("{}/s · {} left · {info}", sync::human_size(speed as u64), k::human_duration(left));
                }
                ui.label(RichText::new(info).font(font(12.5, W::Mono)).color(k::DIM));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let stopping = self.cancel.load(Ordering::SeqCst);
                    if k::steel_button(ui, if stopping { "Stopping…" } else { "Stop" }, !stopping).clicked() {
                        self.cancel.store(true, Ordering::SeqCst);
                    }
                });
            });
            return;
        }

        ui.horizontal(|ui| {
            ui.set_min_height(44.0);
            // left: toast, otherwise a hint about the next step
            let toast_live = self.toast.as_ref().is_some_and(|t| t.at.elapsed() < Duration::from_secs(12));
            if toast_live {
                let t = self.toast.as_ref().unwrap();
                ui.label(RichText::new(t.text.clone()).font(font(14.0, W::Semi)).color(t.color));
            } else if let Some(b) = self.blocker() {
                ui.label(RichText::new(b).color(k::DIM));
            } else if self.stats.is_some() && !self.items.is_empty() {
                let ((np, _), (nc, _), _) = self.counts();
                ui.label(RichText::new(format!("{np} to copy to your phone · {nc} to copy to your PC")).color(k::DIM));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let scanning = self.task == Some(Task::Scanning);
                let ready = self.blocker().is_none();
                let (n, bytes) = self.selection();
                let has_failed = self.items.iter().any(|i| i.error.is_some() && !i.done);
                if self.stats.is_some() && n > 0 && !scanning {
                    let label = format!("Sync {n} {} · {}", if n == 1 { "song" } else { "songs" }, sync::human_size(bytes));
                    if k::primary_button(ui, &label, ready).clicked() {
                        self.start_sync();
                    }
                    if k::steel_button_sized(ui, "Rescan", ready, 42.0).clicked() {
                        self.start_scan();
                    }
                } else if self.stats.is_some() && self.items.is_empty() && !scanning {
                    // all in sync: nothing to push the user towards, so no glossy button
                    if k::steel_button_sized(ui, "Rescan", ready, 42.0).clicked() {
                        self.start_scan();
                    }
                } else {
                    let label = if scanning { "Scanning…" } else if self.stats.is_some() { "Rescan" } else { "Scan" };
                    if k::primary_button(ui, label, ready && !scanning).clicked() {
                        self.start_scan();
                    }
                }
                if has_failed && !scanning && k::steel_button_sized(ui, "Retry failed", ready, 42.0).clicked() {
                    self.retry_failed();
                }
                if k::link(ui, "Activity").on_hover_text("What Musinc has been doing").clicked() {
                    self.show_log = !self.show_log;
                }
            });
        });
    }

    // ------------------------------------------------------------------ dialogs

    fn ui_wifi(&mut self, ctx: &egui::Context) {
        if !self.wifi.open {
            return;
        }
        let mut open = true;
        egui::Window::new(RichText::new("Connect over Wi-Fi").font(font(17.0, W::Bold)))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(470.0)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new("Android 11 or newer, with your PC and phone on the same Wi-Fi.").color(k::DIM));
                ui.label(RichText::new("On the phone: Settings › Developer options › Wireless debugging → On").color(k::DIM));
                ui.add_space(8.0);
                let adb = self.adb.clone();
                let enabled = !self.wifi.busy && adb.is_some();
                if k::steel_button(ui, "🔎  Find my phone", enabled).clicked() {
                    let a = adb.clone().unwrap();
                    self.wifi.busy = true;
                    self.wifi.status = "Searching your network…".into();
                    self.spawn(move |s| match a.mdns() {
                        Ok((c, p)) => s.send(Msg::Mdns(c, p)),
                        Err(e) => s.send(Msg::WifiStatus(e, true)),
                    });
                }
                ui.add_space(10.0);
                k::caption(ui, "STEP 1 · PAIR (FIRST TIME ONLY)");
                ui.label(RichText::new("Tap \"Pair device with pairing code\" on the phone and type what it shows.").color(k::DIM));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.wifi.pair_addr).hint_text("IP address & port").desired_width(190.0).margin(egui::Margin::symmetric(10, 8)));
                    ui.add(egui::TextEdit::singleline(&mut self.wifi.pair_code).hint_text("Code").desired_width(90.0).margin(egui::Margin::symmetric(10, 8)));
                    if k::steel_button(ui, "Pair", enabled).clicked() {
                        let a = adb.clone().unwrap();
                        let (addr, code) = (self.wifi.pair_addr.trim().to_string(), self.wifi.pair_code.trim().to_string());
                        self.wifi.busy = true;
                        self.wifi.status = "Pairing…".into();
                        self.spawn(move |s| {
                            let msg = match a.pair(&addr, &code) {
                                Ok(_) => "✓ Paired. Now connect below.".to_string(),
                                Err(e) => format!("Pairing failed: {e}"),
                            };
                            s.send(Msg::WifiStatus(msg, true));
                        });
                    }
                });
                ui.add_space(10.0);
                k::caption(ui, "STEP 2 · CONNECT");
                ui.label(RichText::new("Use the \"IP address & Port\" at the top of the Wireless debugging screen.").color(k::DIM));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.wifi.connect_addr).hint_text("192.168.1.5:41235").desired_width(190.0).margin(egui::Margin::symmetric(10, 8)));
                    if k::primary_button(ui, "Connect", enabled).clicked() {
                        let a = adb.clone().unwrap();
                        let addr = self.wifi.connect_addr.trim().to_string();
                        self.cfg.wifi_address = addr.clone();
                        self.cfg.save();
                        self.wifi.busy = true;
                        self.wifi.status = "Connecting…".into();
                        self.spawn(move |s| {
                            let msg = match a.connect(&addr) {
                                Ok(_) => "✓ Connected. You can close this window.".to_string(),
                                Err(e) => format!("Couldn't connect: {e}"),
                            };
                            s.send(Msg::WifiStatus(msg, true));
                            s.send(Msg::Devices(a.devices()));
                        });
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if self.wifi.busy {
                        ui.spinner();
                    }
                    if !self.wifi.status.is_empty() {
                        let c = if self.wifi.status.starts_with('✓') { k::GREEN } else { k::BONE };
                        ui.label(RichText::new(&self.wifi.status).color(c));
                    }
                });
            });
        self.wifi.open = open;
    }

    fn ui_help(&mut self, ctx: &egui::Context) {
        if !self.show_help {
            return;
        }
        let mut open = true;
        egui::Window::new(RichText::new("Turn on USB debugging").font(font(17.0, W::Bold)))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                for (n, t) in [
                    ("1", "Open Settings › About phone."),
                    ("2", "Tap \"Build number\" 7 times until it says you're a developer."),
                    ("3", "Go back to Settings › System › Developer options."),
                    ("4", "Turn on \"USB debugging\"."),
                    ("5", "Plug the phone into this PC and tap \"Allow\"."),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(n).font(font(13.0, W::MonoBold)));
                        ui.label(RichText::new(t).color(k::DIM));
                    });
                }
                ui.add_space(6.0);
                ui.label(RichText::new("The exact menu names vary a little between phone brands.").color(k::FAINT));
            });
        self.show_help = open;
    }

    fn ui_log(&mut self, ctx: &egui::Context) {
        if !self.show_log {
            return;
        }
        let mut open = true;
        egui::Window::new(RichText::new("Activity").font(font(17.0, W::Bold)))
            .open(&mut open)
            .default_width(560.0)
            .default_height(320.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                    if self.log.is_empty() {
                        ui.label(RichText::new("Nothing yet.").color(k::FAINT));
                    }
                    for l in &self.log {
                        ui.label(RichText::new(l).font(font(12.0, W::Mono)).color(k::DIM));
                    }
                });
            });
        self.show_log = open;
    }

    fn open_browser(&mut self, path: String) {
        self.browser.open = true;
        self.load_dir(path);
    }

    fn load_dir(&mut self, path: String) {
        let (Some(a), Some(d)) = (self.adb.clone(), self.ready_device().cloned()) else { return };
        self.browser.path = path.clone();
        self.browser.dirs.clear();
        self.browser.loading = true;
        self.browser.error.clear();
        self.spawn(move |s| {
            let r = match a.is_dir(&d.serial, &path) {
                Ok(true) => a.list_dirs(&d.serial, &path),
                Ok(false) => Err("This folder doesn't exist on the phone yet - it will be created when syncing.".into()),
                Err(e) => Err(e),
            };
            s.send(Msg::Dirs(path, r));
        });
    }

    fn ui_browser(&mut self, ctx: &egui::Context) {
        if !self.browser.open {
            return;
        }
        let mut open = true;
        let mut nav: Option<String> = None;
        let mut choose = false;
        egui::Window::new(RichText::new("Choose phone folder").font(font(17.0, W::Bold)))
            .open(&mut open)
            .collapsible(false)
            .default_width(460.0)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if k::steel_button_sized(ui, "⬆  Up", true, 32.0).clicked() {
                        let p = self.browser.path.trim_end_matches('/');
                        nav = Some(match p.rfind('/') {
                            Some(0) | None => "/".to_string(),
                            Some(i) => p[..i].to_string(),
                        });
                    }
                    if k::link(ui, "Internal storage").clicked() {
                        nav = Some("/sdcard".into());
                    }
                    if k::link(ui, "SD card").clicked() {
                        nav = Some("/storage".into());
                    }
                });
                let mut path = self.browser.path.clone();
                let resp = ui.add(egui::TextEdit::singleline(&mut path).font(font(13.0, W::Mono)).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8)));
                if resp.changed() {
                    self.browser.path = path.clone();
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    nav = Some(path);
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, false]).show(ui, |ui| {
                    if self.browser.loading {
                        ui.spinner();
                    }
                    if !self.browser.error.is_empty() {
                        ui.label(RichText::new(&self.browser.error).color(k::AMBER));
                    }
                    for d in &self.browser.dirs {
                        let w = ui.available_width();
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 34.0), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 10.0, k::white(14));
                        }
                        ui.painter().text(egui::pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, "📁", font(14.0, W::Medium), k::DIM);
                        k::paint_text_trunc(ui.painter(), egui::pos2(r.left() + 38.0, r.center().y), d, font(14.0, W::Semi), k::BONE, w - 50.0);
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            let base = self.browser.path.trim_end_matches('/');
                            nav = Some(format!("{base}/{d}"));
                        }
                    }
                    if !self.browser.loading && self.browser.dirs.is_empty() && self.browser.error.is_empty() {
                        ui.label(RichText::new("No folders inside.").color(k::FAINT));
                    }
                });
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if k::primary_button(ui, "Use this folder", true).clicked() {
                        choose = true;
                    }
                });
            });
        if let Some(p) = nav {
            self.load_dir(p);
        }
        if choose {
            self.cfg.phone_folder = self.browser.path.clone();
            self.items.clear();
            self.stats = None;
            self.scanned = None;
            self.settings_changed();
            open = false;
        }
        self.browser.open = open;
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_messages();
        self.poll_devices();
        if self.want_scan && self.task.is_none() && self.blocker().is_none() {
            self.start_scan();
        }
        // Development builds only: MUSINC_DEMO_SYNC=1 starts a sync after the first scan,
        // so the progress screen can be checked without clicking.
        #[cfg(debug_assertions)]
        if self.task.is_none()
            && self.progress.is_none()
            && self.selection().0 > 0
            && std::env::var_os("MUSINC_DEMO_SYNC").is_some()
            && self.toast.is_none()
        {
            self.start_sync();
        }
        // smooth animations while busy, otherwise a slow tick to notice phones being plugged in
        if self.task.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.cancel.store(true, Ordering::SeqCst);
            self.cfg.save();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        k::paint_background(ui.painter(), ui.max_rect(), &self.grain);
        let edge = |x: i8, y: i8| egui::Frame::new().inner_margin(egui::Margin::symmetric(x, y));

        egui::Panel::top("header").frame(edge(32, 20)).show(ui, |ui| self.ui_header(ui));
        egui::Panel::bottom("actions")
            .frame(edge(32, 16).fill(Color32::from_rgba_premultiplied(4, 4, 4, 200)).stroke(Stroke::new(1.0, k::white(20))))
            .show(ui, |ui| self.ui_action_bar(ui));
        egui::CentralPanel::default().frame(edge(32, 6)).show(ui, |ui| {
            self.ui_hero(ui);
            ui.add_space(14.0);
            self.ui_options(ui);
            ui.add_space(14.0);
            self.ui_results(ui);
        });
        self.ui_wifi(&ctx);
        self.ui_browser(&ctx);
        self.ui_help(&ctx);
        self.ui_log(&ctx);
    }
}

// ---------------------------------------------------------------------- workers

fn scan(s: &Sink, a: &Adb, t: &ScanTarget, audio_only: bool, mode: MatchMode, dir: Direction) -> Result<ScanOut, String> {
    s.status("Reading your PC folder…");
    let pc = sync::scan_pc(&t.pc_root, audio_only)?;
    s.log(format!("PC: {} files in {}", pc.len(), t.pc_root.display()));

    s.status("Reading your phone folder…");
    let phone: Vec<Entry> = if a.is_dir(&t.serial, &t.phone_root)? {
        a.list_files(&t.serial, &t.phone_root)?
            .into_iter()
            .filter(|f| sync::include(&f.rel, audio_only))
            .map(|f| Entry { rel: f.rel, size: f.size })
            .collect()
    } else if dir == Direction::ToPc {
        return Err(format!("Folder {} does not exist on the phone", t.phone_root));
    } else {
        s.log(format!("{} doesn't exist on the phone yet - it will be created.", t.phone_root));
        Vec::new()
    };
    s.log(format!("Phone: {} files in {}", phone.len(), t.phone_root));
    let tot = |v: &[Entry]| (v.len(), v.iter().map(|e| e.size).sum::<u64>());
    Ok(ScanOut { pc: tot(&pc), phone: tot(&phone), items: sync::compare(&pc, &phone, mode, dir) })
}

fn local_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(root.to_path_buf(), |p, c| p.join(c))
}

fn remote_path(root: &str, rel: &str) -> String {
    if root == "/" { format!("/{rel}") } else { format!("{root}/{rel}") }
}

fn run_sync(s: &Sink, a: &Adb, t: &ScanTarget, jobs: Vec<(usize, Item)>, cancel: &AtomicBool) {
    let total: u64 = jobs.iter().map(|(_, i)| i.size).sum();
    let mut done_bytes = 0u64;
    let (mut copied, mut failed, mut copied_bytes) = (0usize, 0usize, 0u64);
    let mut pushed = Vec::new();

    // Create all needed folders on the phone in a few quick calls.
    let mut dirs: Vec<String> = jobs
        .iter()
        .filter(|(_, i)| i.action == Action::ToPhone)
        .filter_map(|(_, i)| remote_path(&t.phone_root, &i.rel).rsplit_once('/').map(|(d, _)| d.to_string()))
        .filter(|d| !d.is_empty())
        .collect();
    dirs.sort();
    dirs.dedup();
    if !dirs.is_empty() {
        if let Err(e) = a.mkdirs(&t.serial, &dirs) {
            s.log(format!("Could not create folders on phone: {e}"));
        }
    }

    let n = jobs.len();
    let mut cancelled = false;
    for (k, (idx, item)) in jobs.into_iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }
        let arrow = if item.action == Action::ToPhone { "→ phone" } else { "→ PC" };
        s.send(Msg::Progress { done: done_bytes, total, index: k + 1, count: n, current: item.rel.clone() });
        let r = match item.action {
            Action::ToPhone => {
                let src = local_path(&t.pc_root, &item.rel);
                let dst = remote_path(&t.phone_root, &item.rel);
                a.push(&t.serial, &src, &dst).map(|_| pushed.push(dst))
            }
            Action::ToPc => {
                let src = remote_path(&t.phone_root, &item.rel);
                let dst = local_path(&t.pc_root, &sync::sanitize_rel(&item.rel));
                if dst.exists() {
                    Err("a file with this name already exists on the PC - not overwriting".into())
                } else {
                    let r = dst
                        .parent()
                        .map(|p| std::fs::create_dir_all(p).map_err(|e| e.to_string()))
                        .unwrap_or(Ok(()))
                        .and_then(|_| a.pull(&t.serial, &src, &dst));
                    if r.is_err() {
                        let _ = std::fs::remove_file(&dst); // don't leave half-copied songs behind
                    }
                    r
                }
            }
            Action::Differs => Ok(()),
        };
        match &r {
            Ok(()) => {
                copied += 1;
                copied_bytes += item.size;
                s.log(format!("{arrow}  {}", item.rel));
            }
            Err(e) => {
                failed += 1;
                s.log(format!("FAILED {arrow} {}: {e}", item.rel));
            }
        }
        s.send(Msg::ItemDone(idx, r));
        done_bytes += item.size;
        s.send(Msg::Progress { done: done_bytes, total, index: k + 1, count: n, current: item.rel.clone() });
    }
    if !pushed.is_empty() {
        s.status("Letting the phone's music apps know about the new songs…");
        a.media_scan(&t.serial, &pushed);
    }
    s.send(Msg::SyncDone { copied, failed, cancelled, bytes: copied_bytes });
}

#[cfg(test)]
mod e2e {
    //! End-to-end run against a fake adb. Run with:
    //! MUSINC_FAKE_ADB=<fake adb.exe> FAKE_PHONE=<dir> cargo test -- --ignored
    use super::*;

    fn write(p: &Path, bytes: usize) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![7u8; bytes]).unwrap();
    }

    #[test]
    #[ignore]
    fn scan_sync_rescan() {
        let adb_exe = PathBuf::from(std::env::var("MUSINC_FAKE_ADB").expect("MUSINC_FAKE_ADB"));
        let phone_dir = PathBuf::from(std::env::var("FAKE_PHONE").expect("FAKE_PHONE"));
        let pc_dir = phone_dir.parent().unwrap().join("pc_music");
        let _ = std::fs::remove_dir_all(&phone_dir);
        let _ = std::fs::remove_dir_all(&pc_dir);

        write(&pc_dir.join("Rock").join("Don't Stop Me Now.mp3"), 100);
        write(&pc_dir.join("Bollywood").join("तुम ही हो.flac"), 200);
        write(&pc_dir.join("Shared Song.mp3"), 50);
        write(&pc_dir.join("cover.jpg"), 5); // not audio -> ignored
        write(&phone_dir.join("Music").join("Shared Song.mp3"), 50);
        write(&phone_dir.join("Music").join("Phone Only").join("Song (Live) [2024].m4a"), 300);
        write(&phone_dir.join("Music").join("AC-DC").join("It's a Long Way (Café) $x.mp3"), 30);
        write(&phone_dir.join("Music").join(".thumbnails").join("x.mp3"), 1); // hidden -> ignored

        let a = Adb::new(adb_exe);
        let (tx, rx) = channel();
        let s = Sink { tx, ctx: egui::Context::default() };
        let t = ScanTarget { serial: "FAKE123".into(), pc_root: pc_dir.clone(), phone_root: "/sdcard/Music".into() };

        let out = scan(&s, &a, &t, true, MatchMode::Path, Direction::Both).unwrap();
        assert_eq!(out.pc.0, 3);
        assert_eq!(out.phone.0, 3);
        let items = out.items;
        assert_eq!(items.len(), 4);
        assert_eq!(items.iter().filter(|i| i.action == Action::ToPhone).count(), 2);
        assert_eq!(items.iter().filter(|i| i.action == Action::ToPc).count(), 2);

        let jobs: Vec<_> = items.iter().cloned().enumerate().collect();
        run_sync(&s, &a, &t, jobs, &AtomicBool::new(false));
        let mut failures = Vec::new();
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::ItemDone(_, Err(e)) => failures.push(e),
                Msg::Log(l) => println!("log: {l}"),
                _ => {}
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
        assert!(phone_dir.join("Music").join("Bollywood").join("तुम ही हो.flac").is_file());
        assert!(pc_dir.join("AC-DC").join("It's a Long Way (Café) $x.mp3").is_file());
        assert!(pc_dir.join("Phone Only").join("Song (Live) [2024].m4a").is_file());

        let again = scan(&s, &a, &t, true, MatchMode::Path, Direction::Both).unwrap();
        assert!(again.items.is_empty(), "still different after sync: {:?}", again.items);
    }
}
