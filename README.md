# Musinc

**Keep your music folder in sync between your Windows PC and your Android phone** — over a USB cable or Wi-Fi.

Musinc scans a music folder on your PC and one on your phone, shows you which songs are missing on
each side, and copies them across with one click. It never deletes or overwrites anything.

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
- **Safe by design** — never deletes, never overwrites. Files that exist on both sides with different
  sizes (e.g. edited tags) are flagged as *conflicts* and left alone.
- **Scans automatically** when the app opens or the phone is plugged in.
- **USB or Wi-Fi** — Wi-Fi uses Android's *Wireless debugging* (Android 11+), with automatic discovery.
- **Smart matching** — case- and Unicode-insensitive, works with Hindi, CJK and other non-Latin song
  names; phone file names that are illegal on Windows (`:`, `?`, …) are made safe and still matched later.
- **Audio-only filter** — or turn it off to also sync cover art, lyrics (`.lrc`) and playlists.
- **Live progress** with speed and time left, per-song status, *Retry failed*.

## Getting started

1. **Download** `Musinc.exe` with the button above and run it. Windows SmartScreen may warn about an
   unrecognised app the first time — choose *More info › Run anyway*.
2. **On the phone (one time):** Settings › About phone › tap **Build number** 7 times, then
   Settings › Developer options › turn on **USB debugging** (and/or **Wireless debugging** for Wi-Fi).
3. Plug the phone in and tap **Allow** on the phone.
4. In Musinc, choose your PC music folder and the phone folder (default `/sdcard/Music`).
   It scans by itself — review the list and press **Sync**.

Musinc talks to the phone through Google's `adb` (Android platform-tools). If it isn't installed,
Musinc offers to download it for you (~7 MB, from Google).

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

Debug builds also honour `MUSINC_DEMO_SYNC=1`, which starts a sync right after the first scan so the
progress screen can be checked without clicking.

## Code map

| File | What it does |
|------|--------------|
| `src/adb.rs` | adb wrapper: devices, Wi-Fi pair/connect, list files, push/pull, media scan |
| `src/sync.rs` | PC scan and the compare logic (matching, filters, Windows-safe names) |
| `src/config.rs` | settings in `%APPDATA%\Musinc\config.json` |
| `src/ui_kit.rs` | visual style: grain background, fonts, glossy/steel buttons, segmented controls, toggles |
| `src/app.rs` | the window, user flow and background workers |

## License

Musinc is released under the [MIT License](LICENSE).

The bundled fonts, [Manrope](https://github.com/sharanda/manrope) and
[JetBrains Mono](https://github.com/JetBrains/JetBrainsMono), keep their own
SIL Open Font License (see `assets/licenses`).
