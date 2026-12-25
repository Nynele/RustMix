# RustMix Phase 2: Virtual Audio Driver Decision Document

> Status: decision document. Defines the architecture, driver options, Windows 11 signing reality, development workflow, installer implications, and phased implementation plan for RustMix's **real virtual audio devices**.

## Confirmed Requirement

Each RustMix channel must appear as its **own real, system-wide virtual audio endpoint**, selectable directly in Windows Sound settings, Discord, OBS, and games (like SteelSeries Sonar):

| Endpoint Name | Direction | Role |
| --- | --- | --- |
| `RustMix - Game` | Render (Playback) | Game audio output → DSP/EQ → physical output |
| `RustMix - Chat` | Render (Playback) | Voice chat output (Discord, Teamspeak, etc.) → DSP/EQ → physical output |
| `RustMix - Media` | Render (Playback) | Music/video/browser output → DSP/EQ → physical output |
| `RustMix - Aux` | Render (Playback) | Auxiliary/stream/secondary app output → DSP/EQ → physical output |
| `RustMix - Mic` | Capture (Recording) | Processed virtual microphone (physical mic + RustMix Mic DSP, optionally mixed) |

**Hard rule: No fake devices.** RustMix will never simulate or advertise these endpoints as active devices until a real, properly signed virtual audio driver is installed. In Phase 1 (driverless), RustMix operates honestly as a per-app WASAPI session mixer with logical channel groups.

---

## Options Evaluated

| Option | Can Create System-Wide Virtual Endpoints? | Per-Channel Output EQ & Virtual Mic? | Complexity & Risk | Verdict |
| --- | --- | --- | --- | --- |
| **SYSVAD-based virtual audio driver** (`PortCls` / `WaveRT`, optional KMDF control/IPC) | **Yes** — exposes exact named render & capture endpoints | **Yes** — audio flows into our user-mode Rust DSP/mixing engine | High: C/C++ kernel-mode code, WDK build, driver signing, installer/updater | **Recommended (Phase 2)** |
| **Open-source virtual audio driver base** (e.g., audited community fork of SYSVAD) | **Yes** | **Yes** | Medium–High: saves initial boilerplate, still requires license audit, security review, and **our own signing** | Viable accelerator to evaluate in Milestone 2.0 |
| **Audio Processing Object (APO)** | **No** — attaches only to an existing endpoint | Partial — in-system DSP only, runs in **user mode** inside `audiodg.exe` | Medium: COM registration, signing, hard to map per-app channels without virtual endpoints | **Not sufficient** for the confirmed requirement |
| **User-mode loopback** (`IAudioClient` loopback / `AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS`) | **No** | No output-path EQ interception (only reads audio already sent to an endpoint); no virtual mic | Low: pure user-mode Rust | **Not sufficient** for the confirmed requirement (useful only for metering/recording) |
| **Bundled signed third-party virtual driver** (e.g., commercial license) | **Yes** | **Yes** | Low kernel risk, high licensing/cost/branding risk (especially under PolyForm Noncommercial 1.0.0) | Fallback only if self-signing is deferred |

---

## Recommended Architecture (Phase 2)

Keep **kernel-mode code as small and boring as possible**, and run **all mixing, EQ, and DSP in user-mode Rust**:

```text
Apps (Game / Discord / Spotify / Browser)
  │  (user selects endpoint in Windows / app settings)
  ▼
[ RustMix Virtual Audio Driver (SYSVAD / WaveRT, single .inf package) ]
  ├── Render:  RustMix - Game   ──┐
  ├── Render:  RustMix - Chat   ──┤
  ├── Render:  RustMix - Media  ──┼──► Shared ring buffer / IOCTL IPC
  ├── Render:  RustMix - Aux    ──┤          │
  └── Capture: RustMix - Mic    ◄─┤          ▼
                                  │   [ RustMix Engine (user-mode Rust) ]
                                  │     • Per-channel gain, mute, ChatMix
                                  │     • Per-channel EQ & DSP (`rustmix-dsp`)
                                  │     • Physical mic capture + Mic DSP
                                  │     • IAudioClient3 low-latency output
                                  ▼
                    Physical Output Device (Headset / Speakers)
```

### Why keep DSP in user mode?
- A bug in user-mode Rust crashes or restarts the audio engine process—not a **BSOD**.
- Reuses `rustmix-dsp` and `rustmix-core` directly without porting DSP to C/C++ kernel mode.
- Simplifies testing, profiling, and preset hot-reloading.
- Expected added latency: **~10–30 ms** total (virtual buffer + IPC + physical `IAudioClient3` buffer). Target budget: **< 20 ms** on typical Windows 11 hardware, with user-selectable buffer presets (Safe / Low Latency).

### Key design details
- **Single driver package:** One `.inf` / `.sys` / `.cat` package registering all 5 endpoints (`Game`, `Chat`, `Media`, `Aux`, `Mic`) keeps signing, installation, and uninstall atomic.
- **Minimal kernel surface:** Strip all unused SYSVAD sample topologies (Bluetooth, offload, phone/tablet mocks, wav-file dumps).
- **Safe fallback if user-mode engine stops:** When the RustMix engine is not running, render endpoints silently drain (no audio hang/freeze) and `RustMix - Mic` outputs silence (or optional direct passthrough only if configured).
- **Coexistence with Phase 1:** `rustmix-audio` continues supporting driverless WASAPI session control whenever the virtual driver is not installed.

---

## Driver Signing Reality & Confirmed Economics (Windows 11)

Modern Windows 11 (x64, Secure Boot enabled) **blocks unsigned kernel-mode drivers** by default. There is no free loophole for public end-user distribution of a custom kernel driver.

| Item | Requirement | Confirmed Reality & Cost | Notes |
| --- | --- | --- | --- |
| **EV Code Signing Certificate** | Required to enroll in Microsoft Hardware Dev Center for attestation signing | **Organizations-only**; from **~$349/year + hardware token / Cloud HSM** | Cannot be issued to an individual; requires legal entity identity validation |
| **Azure Artifact Signing** | Cloud signing alternative for apps | **Does NOT cover kernel-mode drivers** | Also **individuals in the EU are ineligible**; useful only for user-mode app binaries where eligible |
| **Microsoft Partner Center / Hardware Dev Center** | Organization registration + identity verification | **~$99 one-time** | Required to submit driver packages for Microsoft signing |
| **Attestation Signing** | Submit `.cab` to Hardware Dev Center for automated checks & Microsoft signature | **$0 additional fee** | Valid for Windows 10/11 client; **fastest path** once you have an org EV cert |
| **HLK / WHQL Certification** | Run full Windows Hardware Lab Kit audio suite (via free Microsoft **VHLK** VM on Hyper-V) | **$0 software fee** (engineering time cost) | Needed only for full WHQL logo / Windows Update catalog distribution |

### Practical Takeaway
- Because **EV certificates are organizations-only (~$349+/yr + token)** and **Azure Artifact Signing does not sign kernel drivers** (and EU individuals are ineligible anyway), an individual maintaining a **PolyForm Noncommercial 1.0.0** project cannot self-sign and ship a public kernel driver for $0.

---

## Free Routes to Per-Channel Virtual Devices ($0 Out-of-Pocket)

Because of the confirmed signing economics above, here are the three honest **$0** routes and their exact trade-offs:

### 1. Test Signing on Your Own PC ($0 — personal/dev use only)
- Enable Windows Test Signing mode and sign local SYSVAD driver builds with a self-signed certificate:
  ```powershell
  bcdedit /set testsigning on
  # reboot required
  ```
- **Pros:** Gives you **all 5 real `RustMix - *` endpoints** at **$0 cost** on your own PC or VM.
- **Trade-offs:**
  - Displays the permanent **"Test Mode"** watermark on the desktop.
  - Relaxes Windows kernel-driver signature enforcement (only install drivers you build/trust).
  - **Incompatible with kernel anti-cheat games** (Riot Vanguard, EasyAntiCheat, BattlEye commonly refuse to launch while `testsigning` is enabled).
  - **Not viable for public end-user distribution** — never ask normal users to disable signature enforcement.

### 2. Integrate Existing Free Virtual Audio Cables — Detect & Guide ($0 — best public route)
Instead of shipping a custom kernel driver, RustMix can act as the **mixer, router, and DSP engine** sitting between virtual cables/VAIO endpoints the user already installed and the physical headset/speakers:
- **Compatible tools:** **VB-CABLE** (and VB-CABLE A+B / C+D), **Voicemeeter** (Standard / Banana / Potato), or any third-party virtual audio cable exposed to Windows.
- **Licensing & redistribution nuances (VB-Audio):**
  | Product | Bundling / Redistribution | Notes |
  | --- | --- | --- |
  | **Voicemeeter Standard / Banana** | Explicit bundle permission exists (*AS IS*, embedded/silent installer) | Requires donationware attribution (`voicemeeter.com` origin + donationware mention); professional-environment licenses apply |
  | **Voicemeeter Potato** | **Cannot be bundled** | Users must download/install directly from VB-Audio |
  | **VB-CABLE (standard)** | **No automatic bundle permission** | Do not assume Voicemeeter Standard/Banana's bundling terms apply to VB-CABLE |
  | **VB-CABLE A+B / C+D** | **Integration/distribution (>10 units) requires VB-Audio agreement** | Shop pages require contacting VB-Audio for a quotation/agreement |
  - **Rule before bundling:** Confirm the exact distribution plan directly with **VB-Audio** before publishing any installer that embeds or silently installs any of their drivers.
- **MVP plan (detect-and-guide, no bundling):**
  1. Detect installed virtual audio devices (cables / VAIO endpoints) automatically via Core Audio enumeration.
  2. Let the user assign detected endpoints to `Game`, `Chat`, `Media`, `Aux`, or `Mic`, and run `rustmix-dsp` between those endpoints and the chosen physical device.
  3. Show a button linking to the official VB-Audio website if no compatible virtual devices are detected.
- **Endpoint-count caveat:** Standard free **VB-CABLE** is **ONE cable**—do **not** promise multiple independent channel outputs from it. Multiple independent virtual endpoints require additional cables (e.g., A+B / C+D), VAIO endpoints from Voicemeeter, or a custom signed driver.

### 3. User-Mode Loopback Without Virtual Devices ($0)
- `IAudioClient` loopback and **`AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS`** (Windows 10 2004+) capture per-process or per-endpoint audio purely in user mode—zero driver, zero test mode, zero watermark.
- **Pros:** Safe for every user, anti-cheat friendly, great for live meters, visualizers, recording, and mic capture/DSP.
- **Hard limits:**
  - Cannot create selectable `RustMix - Game / Chat / Media / Aux / Mic` endpoints in Windows, Discord, or games.
  - Cannot intercept and replace an app's direct output to the speakers/headset (so you cannot insert true per-channel output-path EQ without double audio or muting the original app).
  - Caveats with DRM-protected content and exclusive-mode apps.

---

## Best Free Path Recommendation (PolyForm Noncommercial 1.0.0)

1. **For public users ($0 budget):**
   - Ship **Phase 1 (driverless WASAPI session mixer + ChatMix + profiles + Mic capture/DSP)** as the zero-friction default experience.
   - Add an optional **Bring-Your-Own Virtual Cable** mode (**detect-and-guide**, never bundle) so users who want real selectable channel endpoints can map **VB-CABLE / Voicemeeter / any virtual cable** into RustMix's DSP & mixing engine—100% free, 100% legal, anti-cheat safe, and zero fake devices.
2. **For personal/development use on your own PC ($0):**
   - Run the custom **SYSVAD-based 5-endpoint driver** under **test signing** (preferably on a secondary PC or Hyper-V VM if you play anti-cheat games).
3. **For future public distribution of RustMix's own 5 endpoints:**
   - Only trigger EV cert + Partner Center **attestation signing** (~$349+/yr + token) if RustMix later sets up or partners with a registered organization funded by sponsorships/donations.

---

## Installer, Servicing & Security Implications

A virtual audio driver changes RustMix from a portable `.exe` into a system-level product:

1. **Administrator elevation (UAC):** Installing, upgrading, or removing the driver requires elevation.
2. **Driver installation mechanism:**
   - Package the `.inf`, `.sys`, and `.cat` with the desktop app installer (e.g., **WiX Toolset MSI** or **Inno Setup**).
   - Install/update via `pnputil /add-driver RustMixVAD.inf /install` (or `SetupAPI` / `UpdateDriverForPlugAndPlayDevices`) with structured logging and clear error codes.
3. **Clean uninstall:**
   - Remove the virtual device node(s), delete the driver package from the Driver Store (`pnputil /delete-driver oemXX.inf /uninstall /force`), and ensure no orphaned `RustMix - *` endpoints remain in Windows Sound settings.
4. **Safe upgrades:**
   - Always bump `DriverVer` in `.inf` cleanly.
   - Notify the user if an upgrade requires stopping/restarting active audio streams (so Discord/games reconnect cleanly).
5. **Security posture:**
   - Lock down the driver's custom device object / IOCTL ACLs (restrict to appropriate user/service SIDs, validate every buffer length and pointer strictly, zero kernel panics on malformed user input).
   - Run **Static Driver Verifier (SDV)** and **Driver Verifier** against every driver release candidate.

---

## Phased Plan & Effort Estimates

Estimates assume one developer familiar with Rust and learning/working with WDK/C++.

| Phase / Milestone | Scope | Rough Effort | Deliverable |
| --- | --- | --- | --- |
| **Phase 2.0 — Legal & Signing Readiness** | Decide entity/funding for EV cert + Partner Center; audit SYSVAD vs open-source base license | 1–2 days (+ 1–3 weeks external CA/Microsoft verification) | Approved signing path & repo license confirmation |
| **Phase 2.1 — Minimal SYSVAD Skeleton** | Fork `Windows-driver-samples/audio/sysvad`; strip unused endpoints; expose 5 named endpoints (`Game`, `Chat`, `Media`, `Aux`, `Mic`) with test signing on VM | 1.5–2 weeks | 5 real selectable endpoints visible in Windows Sound (dev VM only) |
| **Phase 2.2 — Kernel ↔ User-Mode IPC** | Implement lock-free ring buffer / IOCTL transport between WaveRT streams and a small Rust test host; pass-through audio with glitch detection & underrun counters | 2–3 weeks | Audio plays from Windows app → `RustMix - Game` → physical headset, and physical mic → `RustMix - Mic` → Discord |
| **Phase 2.3 — Integrate `rustmix-dsp` Engine** | Wire per-channel gain, mute, ChatMix, EQ/effects, and `IAudioClient3` low-latency output; measure real end-to-end latency with loopback impulse test | 2 weeks | Full per-channel DSP + virtual mic working end-to-end (< 20 ms target) |
| **Phase 2.4 — Hardening & Installer** | SDV + Driver Verifier passes, ACL audit, WiX/Inno installer + clean uninstaller, hotplug/sleep/resume tests | 1.5–2 weeks | Reproducible signed-ready installer package |
| **Phase 2.5 — Attestation Signing & Beta** | Submit `.cab` to Hardware Dev Center for attestation signing; test on clean Windows 11 machines with Secure Boot **ON** and anti-cheat games | 3–5 days (+ review wait) | First public Phase 2 `beta` release (`vX.Y.Z-beta.N`) |

**Total engineering effort estimate:** ~8–11 weeks of focused work (excluding external EV/Partner Center verification lead times).

---

## Proposed Linear Issues (`RMX`)

Create the following under the **RMX** team when ready to kick off Phase 2 (no fake devices; Phase 1 ships independently first):

1. **`RMX`: [Phase 2] Driver signing & entity decision (EV cert + Partner Center + Attestation)**
   - Decide ownership/budget for EV cert & Microsoft Partner Center enrollment.
   - Audit license compatibility between PolyForm Noncommercial 1.0.0 and chosen SYSVAD/open-source base.
2. **`RMX`: [Phase 2] Minimal SYSVAD virtual audio driver exposing 5 RustMix endpoints**
   - Strip unused sample code; register `RustMix - Game`, `RustMix - Chat`, `RustMix - Media`, `RustMix - Aux`, and `RustMix - Mic`.
   - Document VM test-signing setup (noting anti-cheat incompatibility).
3. **`RMX`: [Phase 2] Kernel ↔ user-mode IPC ring buffer and Rust host bridge**
   - Define versioned IOCTL/shared-memory contract between driver and `rustmix-audio`.
   - Handle graceful silence/drain when the user-mode engine stops or restarts.
4. **`RMX`: [Phase 2] Integrate `rustmix-dsp` mixing engine & `IAudioClient3` output**
   - Apply per-channel EQ/DSP, ChatMix, and Mic processing in real time.
   - Measure and document actual end-to-end latency (target < 20 ms added).
5. **`RMX`: [Phase 2] Driver security hardening (SDV, Driver Verifier, IOCTL ACLs)**
   - Fuzz/validate all IPC boundaries; pass SDV and Driver Verifier without leaks or faults.
6. **`RMX`: [Phase 2] Elevated installer, upgrade flow, and clean uninstaller**
   - Bundle `.inf`/`.sys`/`.cat`, install via `pnputil`/`SetupAPI`, cleanly remove all endpoints on uninstall.
7. **`RMX`: [Phase 2] Attestation signing & clean Windows 11 Secure Boot verification**
   - Obtain Microsoft attestation-signed package; validate on clean Windows 11 with Secure Boot enabled.
   - Test hotplug, sleep/resume, exclusive-mode apps, Discord, OBS, and anti-cheat games.

---

## Decision Summary

1. **Yes to real virtual devices, zero fake devices.**
2. **Best free public path today (PolyForm Noncommercial 1.0.0):** Ship **Phase 1 (driverless WASAPI mixer)** plus an optional **detect-and-guide BYO virtual cable mode** (VB-CABLE / Voicemeeter / any installed cable—never bundled).
3. **Best free personal/dev path:** Custom **SYSVAD-based 5-endpoint driver** under **test signing** on your own PC (watermark, relaxed driver enforcement, anti-cheat caveat) or a Hyper-V VM.
4. **No to APO-only or loopback-only** as a substitute for selectable per-channel endpoints.
5. **Custom public driver signing (~$349+/yr org EV cert + token + Partner Center attestation)** is deferred until an organization/funding path exists, since Azure Artifact Signing does not cover kernel drivers and EU individuals are ineligible.
