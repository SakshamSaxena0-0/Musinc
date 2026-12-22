//! Scanning and comparing the two music folders.

use std::collections::HashMap;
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

/// Work out what is missing where.
pub fn compare(pc: &[Entry], phone: &[Entry], mode: MatchMode, dir: Direction) -> Vec<Item> {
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

    for (k, pcs) in &pc_idx {
        match ph_idx.get(k) {
            None => {
                if dir != Direction::ToPc {
                    for e in pcs {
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
    if dir != Direction::ToPhone {
        for (k, phs) in &ph_idx {
            if !pc_idx.contains_key(k) {
                for e in phs {
                    items.push(Item::new(&e.rel, e.size, 0, Action::ToPc));
                }
            }
        }
    }
    items.sort_by(|a, b| a.rel.to_lowercase().cmp(&b.rel.to_lowercase()));
    items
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
