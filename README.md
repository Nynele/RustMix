<p align="center">
  <img src="assets/banner.png" alt="RustMix — Every app. Its own channel." width="100%" />
</p>

<p align="center">
  <strong>A native Rust Windows audio mixer with per-channel routing, live DSP, EQ, and virtual audio devices.</strong>
</p>

<p align="center">
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%2011%20x64-0078D4?style=flat-square" />
  <img alt="UI" src="https://img.shields.io/badge/UI-WinUI%203%20(Rust)-F59442?style=flat-square" />
  <img alt="License" src="https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-blue?style=flat-square" />
  <img alt="Status" src="https://img.shields.io/badge/release-v0.1.0--dev.1-orange?style=flat-square" />
</p>

---

## Screenshots

### Mixer (Per-Channel Faders, Live Meters & Drag-and-Drop Routing)
![RustMix Mixer](docs/screenshots/mixer.png)

### Channel Page (5-Band Parametric EQ, Spatial Audio, Volume Boost & Smart Volume)
![RustMix Channel EQ](docs/screenshots/channel-eq.png)

### System Tray & Quick Installer
| Taskbar Tray Icon (Accent-Tinted) | NSIS Installer (`RustMix-Setup.exe`) |
|---|---|
| ![RustMix Tray](docs/screenshots/tray.png) | ![RustMix Installer](docs/screenshots/installer.png) |

---

## Features

- **5 Virtual Audio Endpoints** — `RustMix - Game`, `RustMix - Chat`, `RustMix - Media`, `RustMix - Aux`, and `RustMix - Mic` hosted over loopback-only (`127.0.0.1`) USB/IP UAC 1.0 using unmodified, Authenticode-signed `usbip-win2`.
- **Per-Channel Mixer & Live Meters** — smooth 60 fps peak meters with peak hold and exponential decay, per-channel faders, mute, and bidirectional drag-and-drop app routing between channels.
- **Per-Channel Playback DSP** — 5-band parametric EQ with live graph, spatial audio, volume boost, and smart volume.
- **Microphone DSP Chain** — real-time noise cancellation, noise gate, compressor, mute, and waveform/level metering.
- **Native WinUI 3 Interface** — Fluent 2 controls, light / dark / system themes, customizable accent color (tinting UI and window/tray icon), and Mica / Mica Alt / Acrylic / solid backdrops.
- **Single-Instance & Full Persistence** — launching a second instance focuses the existing window without duplicating virtual devices. All channel volumes, mutes, devices, DSP settings, assignments, appearance, and startup preferences persist in `%APPDATA%\RustMix\winui_config.json` (debounced save + flush on exit).
- **Safe Cold Start** — applies persisted channel gains, mutes, and DSP **before** the render bridge emits its first frame, with a smooth `200 ms` linear ramp-in to prevent startup blasts.
- **System Tray & Autostart** — optional Start with Windows, start minimized to tray, and an Acrylic quick-mixer tray flyout. Closing the window minimizes to tray (keeping virtual devices attached); **Quit** cleanly detaches only RustMix's own virtual ports.
- **Opt-In Auto-Updater** — checks GitHub Releases (`Nynele/RustMix`) with SemVer 2.0.0 prerelease ordering, verifies SHA-256 strictly, backs up config before silent `/S` upgrade, and **never** installs without your click.

---

## Installation

1. Download **`RustMix-Setup.exe`** and **`RustMix-Setup.exe.sha256`** from the [Releases](https://github.com/Nynele/RustMix/releases) page.
2. *(Recommended)* Verify the checksum:
   ```powershell
   Get-FileHash .\RustMix-Setup.exe -Algorithm SHA256
   ```
3. Run `RustMix-Setup.exe` and follow the wizard. The installer bundles:
   - **`rustmix-winui.exe`** and the **self-contained Windows App SDK runtime** (no separate runtime install required).
   - **Unmodified, Authenticode-signed `usbip-win2` `v.0.9.8.1`** (automatically skipped if already installed).
   - `LICENSE` and `THIRD_PARTY_NOTICES.md`.
4. **Silent install options:**
   ```powershell
   RustMix-Setup.exe /S [/NODESKTOP] [/NOSTARTMENU] [/AUTOSTART] [/SKIPUSBIP] [/D=C:\Path]
   ```
5. Uninstalling stops RustMix, detaches **only** RustMix's own `1209:524*` virtual USB/IP ports (never `--all`), removes autostart/shortcuts, and deletes application files.

---

## Release Channels

Release channels in **Settings → Updates** map directly to repository branches:

| Channel | Branch | Description |
|---|---|---|
| **Stable** | `main` | Tested public releases (e.g. `v0.1.0`). |
| **Beta** | `beta` | Release candidates and beta builds (e.g. `v0.1.0-beta.1`). |
| **Development** | `development` | Active integration builds and prereleases (e.g. `v0.1.0-dev.1`). |

---

## Auto-Updater

- Checks `https://api.github.com/repos/Nynele/RustMix/releases` on startup (configurable) or via **Settings → Updates → Check for updates**.
- Compares versions using **SemVer 2.0.0** (including prerelease precedence across channels).
- **Explicit user consent required** — an update never downloads or runs without clicking **Download & Install**.
- Verifies **`SHA-256`** against the release's `RustMix-Setup.exe.sha256` asset before executing. Mismatches immediately delete the download and leave your installation untouched.
- Backs up `winui_config.json` to `winui_config.json.bak` and provides rollback instructions if installation fails.

---

## Building from Source

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p rustmix-winui
```

To build the NSIS installer locally (requires NSIS 3.x):

```powershell
.\installer\build-installer.ps1 -Version "0.1.0-dev.1"
```

---

## License

`RustMix` is licensed under the **[PolyForm Noncommercial License 1.0.0](LICENSE)**.

Required Notice: Copyright (c) 2026 Héctor De Galdo Muñoz

## Third-Party Notices

For Phase 2 virtual audio devices, `RustMix` integrates with the **unmodified, separately signed** `usbip-win2` client driver package (`v.0.9.8.1`, <https://github.com/vadimgrn/usbip-win2>) over the standard USB/IP wire protocol on loopback (`127.0.0.1`). `usbip-win2` is licensed under the **BSD 2-Clause License** — see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for the full copyright notice, disclaimer, and pinned SHA-256 hashes.
