# Musinc

**Keep your music folder in sync between your Windows PC and your Android phone** — over a USB cable or Wi-Fi.
No Developer options needed: just plug in and choose *File transfer*.

Musinc scans a music folder on your PC and one on your phone, shows you which songs are missing on
each side, and copies them across with one click. It never overwrites anything, and only deletes
when you switch on *Sync deletions*.

Built in Rust with [egui](https://github.com/emilk/egui). Single ~11 MB `.exe`, starts instantly.

<p align="center">
  <a href="https://github.com/SakshamSaxena0-0/Musinc/releases/latest/download/Musinc.exe">
    <img alt="Download Musinc for Windows" src="https://img.shields.io/badge/Download-Musinc%20for%20Windows-ECECE8?style=for-the-badge&logo=windows&logoColor=070707&labelColor=ECECE8&color=070707">
  </a>
  <br>
  <sub>Windows 10 / 11 · 64-bit · no installer needed · <a href="https://github.com/SakshamSaxena0-0/Musinc/releases">all releases</a></sub>
</p>

## Features

- **Lossless, bit-perfect copies** — songs are copied byte-for-byte, never re-encoded or compressed,
  so audio quality, tags and album art stay exactly as they were.
- **Two-way sync** — songs missing on the phone go to the phone, songs missing on the PC come to the PC.
  Or choose *PC → Phone only* / *Phone → PC only*.
- **Safe by design** — never overwrites. Files that exist on both sides with different sizes
  (e.g. edited tags) are flagged as *conflicts* and left alone.
- **Sync deletions (optional)** — delete a song on one side and Musinc offers to delete it on the other
  too. It remembers what was on both sides at the last sync, so new songs are never mistaken for
  deleted ones; it always asks first, PC files go to the **Recycle Bin**, and if a whole side suddenly
  looks empty (say the SD card isn't mounted) deletions pause instead of wiping anything.
- **Scans automatically** when the app opens or the phone is plugged in.
- **No Developer options needed** — works with the phone's normal USB *File transfer* mode, so banking
  and other apps that refuse to run with Developer options on keep working. Internal storage and SD card.
- **Optional: USB debugging or Wi-Fi** — faster for huge libraries; Wi-Fi uses Android's *Wireless
  debugging* (Android 11+) with automatic discovery. These need Developer options.
- **Smart matching** — case- and Unicode-insensitive, works with Hindi, CJK and other non-Latin song
  names; phone file names that are illegal on Windows (`:`, `?`, …) are made safe and still matched later.
- **Audio-only filter** — or turn it off to also sync cover art, lyrics (`.lrc`) and playlists.
- **Live progress** with speed and time left, per-song status, *Retry failed*.

## Getting started

1. **Download** `Musinc.exe` with the button above and run it. Windows SmartScreen may warn about an
   unrecognised app the first time — choose *More info › Run anyway*.
2. Plug the phone in with a USB cable, **unlock it**, tap the USB notification and choose
   **File transfer**.
3. In Musinc, choose your PC music folder and the phone folder (default: *Music* on internal storage).
   It scans by itself — review the list and press **Sync**.

### Other ways to connect (optional)

Under **More ways to connect** Musinc can also use **USB debugging** or **Wi-Fi** (*Wireless
debugging*, Android 11+). These go through Google's `adb` — Musinc offers to download it (~7 MB, from
Google) — and need Developer options: Settings › About phone › tap **Build number** 7 times, then
Settings › Developer options. Some apps won't open while Developer options are on; you can switch them
off again after syncing.

> Microsoft Phone Link has no file-transfer API that other apps can use, so wireless sync uses
> adb *Wireless debugging* instead.

## Build from source

```
cargo build --release
target\release\musinc.exe
```

Requires the Rust MSVC toolchain on Windows.

### Tests

```
cargo test
```

An end-to-end test (scan → sync → rescan) runs against a fake `adb` that simulates a phone with a
local folder: `MUSINC_FAKE_ADB=<fake adb.exe> FAKE_PHONE=<dir> cargo test -- --ignored`.

A read-only check against a real phone in File transfer mode:
`cargo test mtp_live -- --ignored --nocapture` (set `MUSINC_MTP_ROOT` to pick the folder).

Debug builds also honour `MUSINC_DEMO_SYNC=1`, which starts a sync right after the first scan so the
progress screen can be checked without clicking.

## Code map

| File | What it does |
|------|--------------|
| `src/phone.rs` | one interface over both connection types (File transfer and adb) |
| `src/mtp.rs` | File transfer (MTP) mode through Windows Portable Devices: list, read, copy both ways |
| `src/adb.rs` | adb wrapper: devices, Wi-Fi pair/connect, list files, push/pull, media scan |
| `src/sync.rs` | PC scan and the compare logic (matching, filters, Windows-safe names) |
| `src/config.rs` | settings in `%APPDATA%\Musinc\config.json` |
| `src/history.rs` | what was on both sides at the last sync (for *Sync deletions*), Recycle Bin |
| `src/ui_kit.rs` | visual style: grain background, fonts, glossy/steel buttons, segmented controls, toggles |
| `src/app.rs` | the window, user flow and background workers |

## License

Musinc is released under the [MIT License](LICENSE).

The bundled fonts, [Manrope](https://github.com/sharanda/manrope) and
[JetBrains Mono](https://github.com/JetBrains/JetBrainsMono), keep their own
SIL Open Font License (see `assets/licenses`).
