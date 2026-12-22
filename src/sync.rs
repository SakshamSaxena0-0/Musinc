//! Scanning and comparing the two music folders.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use unicode_normalization::UnicodeNormalization;

pub const AUDIO_EXTS: &[&str] = &[
    "mp3", "flac", "m4a", "aac", "ogg", "oga", "opus", "wav", "wma", "alac", "aiff", "aif",
    "ape", "mka", "wv", "mpc", "dsf", "dff", "amr", "3gp", "m4b", "mid", "midi",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum MatchMode {
    /// Same sub-folder and same file name.
    Path,
    /// Same file name, wherever it lives.
    Name,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Direction {
    Both,
    ToPhone,
    ToPc,
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// Path relative to the chosen folder, always with `/` separators.
    pub rel: String,
    pub size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    ToPhone,
    ToPc,
    /// Present on both sides but the sizes differ. Shown for information only.
    Differs,
    /// Was on both sides at the last sync, has since been deleted on the phone:
    /// remove the PC copy too (to the Recycle Bin). `rel` is the PC file.
    DeletePc,
    /// Was on both sides at the last sync, has since been deleted on the PC:
    /// remove the phone copy too. `rel` is the phone file.
    DeletePhone,
}

impl Action {
    pub fn is_delete(self) -> bool {
        matches!(self, Action::DeletePc | Action::DeletePhone)
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub rel: String,
    pub size: u64,
    pub other_size: u64,
    pub action: Action,
    pub checked: bool,
    pub done: bool,
    pub error: Option<String>,
}

/// Should this file take part in the sync?
pub fn include(rel: &str, audio_only: bool) -> bool {
    if rel.split('/').any(|c| c.starts_with('.')) {
        return false; // hidden files/folders (.thumbnails, .nomedia, ...)
    }
    let name = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
    if name == "desktop.ini" || name == "thumbs.db" {
        return false;
    }
    if !audio_only {
        return true;
    }
    match name.rsplit_once('.') {
        Some((_, ext)) => AUDIO_EXTS.contains(&ext),
        None => false,
    }
}

/// Make a phone path safe to use as a Windows path (no `<>:"\|?*`, no trailing dots/spaces).
pub fn sanitize_rel(rel: &str) -> String {
    rel.split('/')
        .map(|comp| {
            let mut s: String = comp
                .chars()
                .map(|c| match c {
                    '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*' => '_',
                    c if (c as u32) < 32 => '_',
                    c => c,
                })
                .collect();
            while s.ends_with('.') || s.ends_with(' ') {
                s.pop();
            }
            if s.is_empty() {
                s.push('_');
            }
            s
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub fn key(rel: &str, mode: MatchMode) -> String {
    let k: String = sanitize_rel(rel).nfc().collect::<String>().to_lowercase();
    match mode {
        MatchMode::Path => k,
        MatchMode::Name => k.rsplit('/').next().unwrap_or(&k).to_string(),
    }
}

/// Recursively scan a folder on the PC.
pub fn scan_pc(root: &Path, audio_only: bool) -> Result<Vec<Entry>, String> {
    if !root.is_dir() {
        return Err(format!("PC folder not found: {}", root.display()));
    }
    let mut out = Vec::new();
    for e in walkdir::WalkDir::new(root).follow_links(false) {
        let e = match e {
            Ok(e) => e,
            Err(_) => continue, // unreadable entry: skip
        };
        if !e.file_type().is_file() {
            continue;
        }
        let Ok(relp) = e.path().strip_prefix(root) else { continue };
        let rel = relp
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if !include(&rel, audio_only) {
            continue;
        }
        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
        out.push(Entry { rel, size });
    }
    Ok(out)
}

/// Work out what is missing where (no deletion sync).
#[cfg(test)]
pub fn compare(pc: &[Entry], phone: &[Entry], mode: MatchMode, dir: Direction) -> Vec<Item> {
    compare_with(pc, phone, mode, dir, None).0
}

/// If more than this many songs, and more than half of what was synced before, look deleted on
/// one side, that's more likely a missing SD card or a wrong folder than a clear-out: pause deletions.
const MASS_DELETE: usize = 25;

/// Work out what is missing where. With `known` (the songs that were on both sides at the last
/// sync, as `key(rel, Path)` keys), songs that have since disappeared from one side are offered
/// for deletion on the other side instead of being copied back.
/// Returns the items and, if deletions were paused for safety, a message saying why.
pub fn compare_with(
    pc: &[Entry],
    phone: &[Entry],
    mode: MatchMode,
    dir: Direction,
    known: Option<&HashSet<String>>,
) -> (Vec<Item>, Option<String>) {
    fn index(v: &[Entry], mode: MatchMode) -> HashMap<String, Vec<&Entry>> {
        let mut m: HashMap<String, Vec<&Entry>> = HashMap::new();
        for e in v {
            m.entry(key(&e.rel, mode)).or_default().push(e);
        }
        m
    }
    let pc_idx = index(pc, mode);
    let ph_idx = index(phone, mode);
    let mut items = Vec::new();

    // Deleted on one side since the last sync? Only if that side isn't empty (unplugged SD card).
    let was_synced = |e: &Entry, other_side: &[Entry]| {
        known.is_some_and(|kn| !other_side.is_empty() && kn.contains(&key(&e.rel, MatchMode::Path)))
    };
    let mut gone_from_phone: Vec<&Entry> = Vec::new();
    let mut gone_from_pc: Vec<&Entry> = Vec::new();

    for (k, pcs) in &pc_idx {
        match ph_idx.get(k) {
            None => {
                for e in pcs {
                    if dir != Direction::ToPhone && was_synced(e, phone) {
                        gone_from_phone.push(e);
                    } else if dir != Direction::ToPc {
                        items.push(Item::new(&e.rel, e.size, 0, Action::ToPhone));
                    }
                }
            }
            Some(phs) => {
                let same = pcs.iter().any(|a| phs.iter().any(|b| a.size == b.size));
                if !same {
                    items.push(Item::new(&pcs[0].rel, pcs[0].size, phs[0].size, Action::Differs));
                }
            }
        }
    }
    for (k, phs) in &ph_idx {
        if !pc_idx.contains_key(k) {
            for e in phs {
                if dir != Direction::ToPc && was_synced(e, pc) {
                    gone_from_pc.push(e);
                } else if dir != Direction::ToPhone {
                    items.push(Item::new(&e.rel, e.size, 0, Action::ToPc));
                }
            }
        }
    }

    let mut warning = None;
    let known_n = known.map_or(0, |k| k.len());
    let mass = |n: usize| n > MASS_DELETE && n * 2 > known_n;
    for (gone, side, delete, copy_back, copy_ok) in [
        (gone_from_phone, "phone", Action::DeletePc, Action::ToPhone, dir != Direction::ToPc),
        (gone_from_pc, "PC", Action::DeletePhone, Action::ToPc, dir != Direction::ToPhone),
    ] {
        if mass(gone.len()) {
            warning = Some(format!(
                "{} songs seem to be missing from your {side}, so deletions were paused to be safe. Check the {side} folder.",
                gone.len()
            ));
            if copy_ok {
                items.extend(gone.iter().map(|e| Item::new(&e.rel, e.size, 0, copy_back)));
            }
        } else {
            items.extend(gone.iter().map(|e| Item::new(&e.rel, e.size, 0, delete)));
        }
    }
    items.sort_by(|a, b| a.rel.to_lowercase().cmp(&b.rel.to_lowercase()));
    (items, warning)
}

/// Update the "was on both sides" history after a scan: add songs now on both sides, and forget
/// songs that are gone from both (so a song re-added later is treated as new, not as deleted).
/// Keys outside the current filter are kept untouched.
pub fn update_history(known: &mut HashSet<String>, pc: &[Entry], phone: &[Entry], audio_only: bool) {
    let pk: HashSet<String> = pc.iter().map(|e| key(&e.rel, MatchMode::Path)).collect();
    let fk: HashSet<String> = phone.iter().map(|e| key(&e.rel, MatchMode::Path)).collect();
    known.retain(|k| !include(k, audio_only) || pk.contains(k) || fk.contains(k));
    known.extend(pk.intersection(&fk).cloned());
}

impl Item {
    fn new(rel: &str, size: u64, other_size: u64, action: Action) -> Self {
        Item {
            rel: rel.to_string(),
            size,
            other_size,
            action,
            checked: action != Action::Differs,
            done: false,
            error: None,
        }
    }
}

pub fn human_size(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

#[cfg(test)]
mod tests {
    fn set(v: &[&str]) -> HashSet<String> {
        v.iter().map(|s| key(s, MatchMode::Path)).collect()
    }

    #[test]
    fn deletions_follow_history() {
        let pc = vec![e("A/one.mp3", 1), e("A/two.mp3", 2), e("new_pc.mp3", 3)];
        let ph = vec![e("A/one.mp3", 1), e("A/three.mp3", 4), e("new_phone.mp3", 5)];
        // two.mp3 and three.mp3 were on both sides before.
        let known = set(&["A/one.mp3", "A/two.mp3", "A/three.mp3"]);
        let (items, warn) = compare_with(&pc, &ph, MatchMode::Path, Direction::Both, Some(&known));
        assert!(warn.is_none());
        let get = |r: &str| items.iter().find(|i| i.rel == r).unwrap().action;
        assert_eq!(get("A/two.mp3"), Action::DeletePc); // deleted on phone
        assert_eq!(get("A/three.mp3"), Action::DeletePhone); // deleted on PC
        assert_eq!(get("new_pc.mp3"), Action::ToPhone);
        assert_eq!(get("new_phone.mp3"), Action::ToPc);
        assert_eq!(items.len(), 4);

        // One-way: PC is the master, so a song missing on the phone is copied back, never deleted on the PC.
        let (items, _) = compare_with(&pc, &ph, MatchMode::Path, Direction::ToPhone, Some(&known));
        assert_eq!(items.iter().find(|i| i.rel == "A/two.mp3").unwrap().action, Action::ToPhone);
        assert_eq!(items.iter().find(|i| i.rel == "A/three.mp3").unwrap().action, Action::DeletePhone);
        assert!(!items.iter().any(|i| i.action == Action::ToPc || i.action == Action::DeletePc));

        // One-way the other way: the phone is the master.
        let (items, _) = compare_with(&pc, &ph, MatchMode::Path, Direction::ToPc, Some(&known));
        assert_eq!(items.iter().find(|i| i.rel == "A/two.mp3").unwrap().action, Action::DeletePc);
        assert_eq!(items.iter().find(|i| i.rel == "A/three.mp3").unwrap().action, Action::ToPc);
        assert!(!items.iter().any(|i| i.action == Action::ToPhone || i.action == Action::DeletePhone));
    }

    #[test]
    fn empty_side_never_deletes() {
        let pc = vec![e("a.mp3", 1), e("b.mp3", 1)];
        let known = set(&["a.mp3", "b.mp3"]);
        let (items, _) = compare_with(&pc, &[], MatchMode::Path, Direction::Both, Some(&known));
        assert!(items.iter().all(|i| i.action == Action::ToPhone));
    }

    #[test]
    fn mass_deletion_is_paused() {
        let all: Vec<String> = (0..60).map(|i| format!("s{i}.mp3")).collect();
        let pc: Vec<Entry> = all.iter().map(|r| e(r, 1)).collect();
        let ph: Vec<Entry> = all[..10].iter().map(|r| e(r, 1)).collect(); // 50 gone from phone
        let known: HashSet<String> = all.iter().map(|r| key(r, MatchMode::Path)).collect();
        let (items, warn) = compare_with(&pc, &ph, MatchMode::Path, Direction::Both, Some(&known));
        assert!(warn.is_some());
        assert_eq!(items.iter().filter(|i| i.action == Action::ToPhone).count(), 50);
        assert!(!items.iter().any(|i| i.action.is_delete()));
    }

    #[test]
    fn history_updates() {
        let mut known = set(&["gone.mp3", "cover.jpg", "half.mp3"]);
        let pc = vec![e("both.mp3", 1), e("half.mp3", 1)];
        let ph = vec![e("both.mp3", 1)];
        update_history(&mut known, &pc, &ph, true);
        assert_eq!(known, set(&["both.mp3", "half.mp3", "cover.jpg"]));
    }

    use super::*;

    fn e(rel: &str, size: u64) -> Entry {
        Entry { rel: rel.into(), size }
    }

    #[test]
    fn finds_missing_both_ways() {
        let pc = vec![e("A/one.mp3", 10), e("two.flac", 20), e("same.mp3", 5)];
        let ph = vec![e("same.mp3", 5), e("B/three.m4a", 30)];
        let items = compare(&pc, &ph, MatchMode::Path, Direction::Both);
        let got: Vec<_> = items.iter().map(|i| (i.rel.as_str(), i.action)).collect();
        assert_eq!(
            got,
            vec![
                ("A/one.mp3", Action::ToPhone),
                ("B/three.m4a", Action::ToPc),
                ("two.flac", Action::ToPhone)
            ]
        );
    }

    #[test]
    fn case_and_unicode_insensitive() {
        let pc = vec![e("Café/Song.MP3", 1)];
        let ph = vec![e("cafe\u{301}/song.mp3", 1)]; // decomposed é
        assert!(compare(&pc, &ph, MatchMode::Path, Direction::Both).is_empty());
    }

    #[test]
    fn name_mode_ignores_folders() {
        let pc = vec![e("Rock/x.mp3", 1)];
        let ph = vec![e("Downloads/x.mp3", 1)];
        assert!(compare(&pc, &ph, MatchMode::Name, Direction::Both).is_empty());
        assert_eq!(compare(&pc, &ph, MatchMode::Path, Direction::Both).len(), 2);
    }

    #[test]
    fn direction_filter() {
        let pc = vec![e("a.mp3", 1)];
        let ph = vec![e("b.mp3", 1)];
        let only_phone = compare(&pc, &ph, MatchMode::Path, Direction::ToPhone);
        assert_eq!(only_phone.len(), 1);
        assert_eq!(only_phone[0].action, Action::ToPhone);
        let only_pc = compare(&pc, &ph, MatchMode::Path, Direction::ToPc);
        assert_eq!(only_pc.len(), 1);
        assert_eq!(only_pc[0].action, Action::ToPc);
    }

    #[test]
    fn size_difference_is_reported_not_copied() {
        let items = compare(&[e("a.mp3", 1)], &[e("a.mp3", 2)], MatchMode::Path, Direction::Both);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].action, Action::Differs);
        assert!(!items[0].checked);
    }

    #[test]
    fn windows_unsafe_names_match_after_copy() {
        // A phone file with ':' gets saved on the PC with '_' - it must not be re-copied later.
        let ph = vec![e("AC:DC/Back In Black?.mp3", 3)];
        let pc = vec![e("AC_DC/Back In Black_.mp3", 3)];
        assert!(compare(&pc, &ph, MatchMode::Path, Direction::Both).is_empty());
    }

    #[test]
    fn filters() {
        assert!(include("a/b.MP3", true));
        assert!(!include("a/cover.jpg", true));
        assert!(include("a/cover.jpg", false));
        assert!(!include(".thumbnails/x.mp3", true));
        assert!(!include("a/desktop.ini", false));
    }
}
