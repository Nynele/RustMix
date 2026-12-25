# RustMix Phase 2: Virtual Audio Devices via `usbip-win2`

> Status: **Implementation scaffold & loopback protocol tests complete. Live Windows kernel-driver enumeration, end-to-end audio capture/render latency, and CPU measurements are pending elevated installation of `usbip-win2` on this PC.**

## Why This Route (Free, No Custom Kernel Driver)

- **$0 signing cost:** Reuses the unmodified, WHLK-signed `usbip-win2` client driver (`BSD-2-Clause`) instead of writing and signing a custom SYSVAD kernel driver (~$349+/yr org EV cert + Partner Center).
- **No Test Signing mode:** Works with standard Windows 11 driver enforcement and Secure Boot ON.
- **Memory-safe user-mode emulation:** `crates/rustmix-virtual` runs in user mode, strictly bound to `127.0.0.1`. Windows automatically binds its built-in inbox `usbaudio.sys` driver.
- **No fake devices:** RustMix never advertises virtual endpoints until they are genuinely enumerated by Windows via `usbip-win2`.

## Crate Layout (`crates/rustmix-virtual`)

| Module | Responsibility |
| --- | --- |
| `protocol.rs` | USB/IP v1.1.1 wire protocol (`OP_REQ/REP_DEVLIST`, `OP_REQ/REP_IMPORT`, `CMD_SUBMIT/RET_SUBMIT`, `CMD_UNLINK/RET_UNLINK`) |
| `uac1.rs` | Full-Speed USB Audio Class 1.0 descriptors (48 kHz / 16-bit / stereo, `wMaxPacketSize = 192` bytes) and EP0 control handler |
| `ring.rs` | Bounded PCM ring buffer (`PcmRingBuffer`) with frame-aligned overrun drop, zero-filled underrun tracking, and `s16le <-> f32` helpers |
| `server.rs` | Loopback-only (`127.0.0.1`) TCP USB/IP server with monotonic 1 ms isochronous pacing and atomic telemetry counters |
| `usbip_cli.rs` | Safe wrapper around `%ProgramFiles%\USBip\usbip.exe` (attaches on RustMix's own port, detaches **only** RustMix's port numbers—never `--all`) |
| `examples/single_endpoint.rs` | Spike CLI to serve `'RustMix - Game'` (or `--all` for all 5 channels), optionally `--attach`, and log live URB/iso/byte counters |

## The 5 Virtual Endpoints

| Channel | Windows Name | Direction | Bus ID | Dev VID:PID* | Serial |
| --- | --- | --- | --- | --- | --- |
| Game | `RustMix - Game` | Render (Playback) | `1-1` | `1209:524D` | `RMX-GAME-0001` |
| Chat | `RustMix - Chat` | Render (Playback) | `1-2` | `1209:524E` | `RMX-CHAT-0001` |
| Media | `RustMix - Media` | Render (Playback) | `1-3` | `1209:524F` | `RMX-MEDIA-0001` |
| Aux | `RustMix - Aux` | Render (Playback) | `1-4` | `1209:5250` | `RMX-AUX-0001` |
| Mic | `RustMix - Mic` | Capture (Recording) | `1-5` | `1209:5251` | `RMX-MIC-0001` |

*\*Note: `0x1209` is the shared `pid.codes` open-source VID. Reserve dedicated PIDs before any public release.*

## Install / Uninstall UX & Sharing Rules

1. **Detect first:** Check `%ProgramFiles%\USBip\usbip.exe` before prompting the user.
2. **Verify checksum:** Download `USBip-0.9.8.1-x64.exe` (or `-arm64.exe` on Windows on ARM64) directly from `vadimgrn/usbip-win2` releases and verify SHA-256:
   - x64: `38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a`
   - arm64: `cab7ff97f79275eeb5c5b8bb2eb3111ff6b6c4eead07d9bec9be5bd1e3a35800`
3. **Silent elevated install (optional guided flow):**
   ```powershell
   Start-Process -FilePath .\USBip-0.9.8.1-x64.exe `
     -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/SP-','/COMPONENTS=main,client' `
     -Verb RunAs -Wait
   ```
4. **Coexistence with other apps:**
   - Bind RustMix's server to an ephemeral loopback port (`127.0.0.1:0`) and pass `--tcp-port <port>` to `usbip.exe`.
   - On exit, detach **only** the port numbers RustMix attached (`usbip detach --port <N>`), never `--all`.
   - On RustMix uninstall, **leave `usbip-win2` installed** (other apps may share it) and provide a link/button for users who wish to uninstall it from Windows Apps & Features.

## Running the 1-Endpoint Spike Locally

After installing `usbip-win2`:

```powershell
# Single endpoint ('RustMix - Game')
cargo run -p rustmix-virtual --example single_endpoint -- --attach --seconds 30

# All 5 simultaneous endpoints
cargo run -p rustmix-virtual --example single_endpoint -- --all --attach --seconds 30
```

## Security, Secure Boot, Anti-Cheat & ARM64 Notes

- **Loopback isolation:** `UsbIpServer` hardcodes `Ipv4Addr::LOCALHOST` (`127.0.0.1`); nothing listens on `0.0.0.0`.
- **Secure Boot:** `usbip-win2` v0.9.8.1 ships Microsoft-signed / WHLK-certified drivers (no test signing required).
- **Anti-cheat (not yet field-tested):** Unlike `testsigning`, WHLK-signed drivers pass standard Windows driver checks, but specific kernel anti-cheats (Vanguard, EAC, BattlEye) must be tested with an active virtual USB hub before claiming compatibility.
- **ARM64:** `vadimgrn/usbip-win2` v0.9.8.1 publishes `USBip-0.9.8.1-arm64.exe` alongside x64.
- **Known `usbip-win2` v0.9.8.1 caveat:** Release notes flag a serial-number bug introduced in v0.9.8.0 (fixed upstream after tag `v.0.9.8.1` by commit `a2a1159`). Verify Windows device naming/persistence once installed.

## Honest Measurement Status (This PC: Windows 11 Pro 10.0.26300 x64)

- **Tested and passing (automated):**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets -- -D warnings` (with `unsafe_code = "forbid"`)
  - `cargo test --all-targets` (7 unit tests + 2 loopback TCP protocol integration tests)
- **Downloaded & verified locally (not installed yet — non-elevated session):**
  - `USBip-0.9.8.1-x64.exe` SHA-256: `38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a` (matches upstream)
  - Authenticode status: **`Valid` (`Signature verified.`)**, signed by `Cloudyne Systems (Scheibling Consulting AB)` via `GlobalSign GCC R45 EV CodeSigning CA 2020` (valid 2026-03-10 to 2027-05-03).
  - `usbip-win2` is **not currently installed** on this PC, and this agent session is non-elevated (`IsAdmin: False`).
  - Live `usbaudio.sys` enumeration, Windows Sound/Discord/OBS device name rendering, end-to-end WASAPI render/capture latency (target `< 20 ms`), CPU usage, sleep/resume, and anti-cheat behavior must be measured once the user runs the verified installer.

## Ready-to-File Linear Issues (`RMX`)

1. **`[Phase 2]` Spike: 1 emulated USB Audio endpoint via `usbip-win2` on loopback** — Run `single_endpoint --attach` after installing `usbip-win2` v0.9.8.1; record real end-to-end latency, jitter, underruns, CPU usage, and Windows/Discord naming.
2. **`[Phase 2]` Multi-endpoint UAC1 validation (5 simultaneous channels)** — Test `--all` attach/detach stability, reboot persistence, and `usbip-win2` serial-number caveat (`a2a1159`).
3. **`[Phase 2]` Wire `rustmix-virtual` ring buffers into `rustmix-dsp` & `IAudioClient3`** — Bridge capture/render rings to the live DSP/ChatMix engine and physical output device.
4. **`[Phase 2]` Installer/uninstall UX & BSD-2 attribution** — Detect/verify `usbip-win2`, guided elevated install, clean detach-on-exit, leave shared driver on uninstall.
5. **`[Phase 2]` Anti-cheat & Secure Boot verification matrix** — Test representative games with Secure Boot ON and `usbip-win2` active.
