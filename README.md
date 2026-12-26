<p align="center">
  <img src="assets/banner.png" alt="RustMix — Every app. Its own channel." width="100%" />
</p>

<p align="center">
  <a href="https://github.com/Nynele/RustMix/actions/workflows/ci.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/Nynele/RustMix/ci.yml?branch=development&label=Windows%20CI" alt="Windows CI" />
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-e85d1c" alt="License" />
  </a>
  <img src="https://img.shields.io/badge/rust-stable%20(2024%20edition)-orange" alt="Rust" />
  <img src="https://img.shields.io/badge/platform-Windows%2011%20(x64)-0078d4" alt="Windows 11" />
</p>

<p align="center">
  <strong>A native, lightweight per-channel audio mixer for Windows 11 built in Rust.</strong><br />
  No Electron. No WebView. No bloat. Every app gets its own channel.
</p>

---

## Screenshots

| Mixer | Channel EQ & Effects |
| --- | --- |
| ![RustMix Mixer](assets/screenshots/mixer.png) | ![RustMix Channel EQ](assets/screenshots/channel-eq.png) |

| System Tray Quick Mixer | NSIS Installer |
| --- | --- |
| ![RustMix Tray Quick Mixer](assets/screenshots/tray.png) | ![RustMix Installer](assets/screenshots/installer.png) |

---

## Features

### Phase 1 — Core Mixer (Native Rust + WASAPI)
- **Per-app audio sessions:** Live enumeration and session notifications via Windows WASAPI (`IAudioSessionManager2`).
- **6 mixer channels:** `Master`, `Game`, `Chat`, `Media`, `Aux`, and `Mic` with independent volume sliders, mute toggles, and real-time peak meters.
- **ChatMix balance:** Smooth Game/Chat crossfader with clamped safe deserialization.
- **Per-channel DSP:** Parametric EQ, presets, spatial audio ring, boost, and smart volume controls.
- **Microphone DSP chain:** Capture, level metering, mute, noise cancellation, noise gate, compressor, and custom presets.
- **App-to-channel routing & persistence:** Save and restore channel volumes, mutes, devices, EQ/effects, mic DSP, app assignments, appearance (theme, Mica/Acrylic backdrop, accent RGB), and startup/tray settings.
- **Native WinUI 3 UI & system tray:** Built with pure Rust `windows-reactor` (no WebView/Electron), plus a compact tray quick-mixer flyout.
- **Single-instance guard:** Launching a second copy focuses the existing window instead of creating duplicates.

### Phase 2 — Virtual Audio Devices (`usbip-win2`)
- **Real system endpoints (no custom kernel driver, no test signing, $0):** `RustMix - Game`, `RustMix - Chat`, `RustMix - Media`, `RustMix - Aux`, and `RustMix - Mic` exposed via a user-mode Rust USB/IP UAC1 server over `127.0.0.1` loopback using the unmodified, Microsoft-signed [`usbip-win2`](https://github.com/vadimgrn/usbip-win2) driver (Secure Boot stays **ON**).
- **Devices exist only while RustMix is running** (no always-on background service; optional logon autostart to tray via `--background`).
- **Clean detach on exit/uninstall:** Only RustMix's own USB/IP ports (`VID 1209`, `PID 524d–5251`) are detached — never `usbip detach --all`.

> See [docs/architecture.md](docs/architecture.md) and [docs/virtual-audio-driver.md](docs/virtual-audio-driver.md) for the full design rationale and trade-offs.

---

## Install

### Prebuilt Installer (Windows 11 x64)
Download **`RustMix-Setup.exe`** (and its matching **`RustMix-Setup.exe.sha256`**) from [GitHub Releases](https://github.com/Nynele/RustMix/releases).

The NSIS installer bundles:
- `rustmix-winui.exe` + the **self-contained Windows App SDK runtime**
- Optional unmodified, Microsoft-signed **`usbip-win2`** (`USBip-0.9.8.1-x64.exe`, skipped if already installed)
- Full **PolyForm Noncommercial 1.0.0** license and **BSD 2-Clause** notice for `usbip-win2`

Silent install / uninstall:
```powershell
# Silent install (default path)
.\RustMix-Setup.exe /S

# Silent install (custom path — /D= must be last and unquoted)
.\RustMix-Setup.exe /S /D=C:\Apps\RustMix

# Silent uninstall
"C:\Program Files\RustMix\Uninstall.exe" /S
```

### Build from Source
Requirements: Windows 11 (x64), Rust stable (2024 edition), and NSIS (optional, for the installer).

```powershell
git clone https://github.com/Nynele/RustMix.git
cd RustMix

# Run workspace checks and tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Build workspace
cargo build --workspace

# Build the WinUI 3 app with self-contained Windows App SDK runtime
cargo build --release -p rustmix-winui --features self-contained

# Build RustMix-Setup.exe (optional)
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1 `
  -Version 0.1.0 `
  -ReleaseDir target\release `
  -DownloadUsbipIfMissing
```

---

## Release Channels

RustMix uses three branches that map directly to update channels:

| Channel | Branch | Tag format | Description |
| --- | --- | --- | --- |
| **Development** | `development` | `vX.Y.Z-dev.N` | Bleeding-edge builds for early testing |
| **Beta** | `beta` | `vX.Y.Z-beta.N` | Release candidates and prereleases |
| **Stable** | `main` | `vX.Y.Z` | Verified stable releases |

---

## Autoupdater

Built into **Settings → Updates** (Fluent `SettingsCard`):
- **Auto-check on startup** (toggleable) + manual **Check now** button
- **Channel selector:** `Stable` / `Beta` / `Development`
- **Strict SemVer 2.0.0 comparison** (including prerelease precedence)
- **SHA-256 verification** against the release's `RustMix-Setup.exe.sha256` asset before running anything
- **Explicit user consent:** RustMix never downloads or installs an update without your click
- **Config preserved & rollback notice:** Runs `RustMix-Setup.exe /S`, restarts automatically, preserves `%APPDATA%\RustMix\winui_config.json`, and displays manual rollback guidance if an update fails

---

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) for branch naming (`nynele/rmx-<issue>-<slug>`), commit conventions, PR checklist, and release workflow, and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) for community expectations.

For security vulnerabilities, see [SECURITY.md](SECURITY.md).

---

## License & Third-Party Notices

### RustMix
Licensed under the **[PolyForm Noncommercial License 1.0.0](LICENSE)**.
Required Notice: `Copyright (c) 2026 Héctor De Galdo Muñoz`

### usbip-win2 (BSD 2-Clause License)
For Phase 2 virtual audio devices, RustMix integrates with and optionally bundles the **unmodified**, Microsoft-signed [`usbip-win2`](https://github.com/vadimgrn/usbip-win2) installer (`USBip-0.9.8.1-x64.exe`, SHA-256 `38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a`):

```text
BSD 2-Clause License

Copyright (c) 2021-2026, Vadym Hrynchyshyn <vadimgrn@gmail.com>

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [installer/THIRD_PARTY_USBIP_BSD2.txt](installer/THIRD_PARTY_USBIP_BSD2.txt) for full details.
