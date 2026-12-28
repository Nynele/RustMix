# RustMix NSIS Installer

Builds `RustMix-Setup.exe` (Windows x64, NSIS MUI2) bundling:

- `rustmix-winui.exe` and the **self-contained Windows App SDK runtime** (DLLs, PRIs, `Microsoft.UI.Xaml`, and locale resource directories)
- Unmodified, Microsoft-signed **`usbip-win2` (`USBip-0.9.8.1-x64.exe`)** verified by SHA-256 and Authenticode signature at build time (optional component, enabled by default; skipped if already installed)
- **GNU General Public License v3.0 only (`GPL-3.0-only`)** (`LICENSE`)
- **BSD 2-Clause notice** for `usbip-win2` (`THIRD_PARTY_USBIP_BSD2.txt` and `THIRD_PARTY_NOTICES.md`)

> Neither `USBip-0.9.8.1-x64.exe` nor `RustMix-Setup.exe` is committed to Git. `build-installer.ps1` and CI fetch and verify the unmodified upstream installer.

## Installer Features

- Welcome & Finish pages with custom RustMix branding (`assets/welcome.bmp`, `assets/header.bmp`, `assets/icon.ico`)
- License acceptance page (GPL-3.0-only)
- Components selection: RustMix app (required), `usbip-win2` virtual audio driver, Start Menu shortcuts, Desktop shortcut, and optional **Launch on Windows Startup**
- Install directory selection (defaults to `C:\Program Files\RustMix`)
- Progress page with installation details visible (`ShowInstDetails show`)
- Clean uninstaller (`Uninstall.exe`) that stops `rustmix-winui.exe`, detaches **only** RustMix virtual USB/IP ports (VID `1209`, PID `524d–5251`, never `--all`), removes autostart registry entry, shortcuts, Add/Remove Programs registration, and install files

> `usbip-win2` is a shared system driver and is intentionally left installed on uninstall so other applications relying on it are not broken.

## Silent Install & Uninstall

```powershell
# Silent install (default directory)
.\RustMix-Setup.exe /S

# Silent install (custom directory) — /D= must be last and unquoted
.\RustMix-Setup.exe /S /D=C:\Apps\RustMix

# Silent uninstall
"C:\Program Files\RustMix\Uninstall.exe" /S
```

## Build Locally

Prerequisites:

- NSIS (`winget install NSIS.NSIS`)
- Built release binary with self-contained Windows App SDK runtime:
  `cargo build --release -p rustmix-winui --features self-contained`

Then run:

```powershell
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1 `
  -Version 0.1.0 `
  -ReleaseDir target\release `
  -DownloadUsbipIfMissing
```

Output: `installer\dist\RustMix-Setup.exe`.
