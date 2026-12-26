# RustMix Phase 2: Virtual Audio Device Decision Document

> Status: **DECIDED**. Approved route: **`usbip-win2` (BSD-2, unmodified WHLK-signed driver) + user-mode Rust USB/IP UAC1 server on loopback** (**$0**, implemented in [PR #12](https://github.com/Nynele/RustMix/pull/12), live enumeration confirmed). Custom **SYSVAD + EV signing is rejected due to cost**. Alternatives below are documented for reference only.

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

| Option | Can Create System-Wide Virtual Endpoints? | Per-Channel Output EQ & Virtual Mic? | Signing & Cost | Verdict |
| --- | --- | --- | --- | --- |
| **`usbip-win2` (BSD-2) + user-mode USB/IP Audio Class server** | **Yes** — Windows binds built-in `usbaudio.sys` / `usbaudio2.sys` to emulated USB Audio devices | **Yes** — audio flows into our user-mode Rust DSP/mixing engine | **$0** — bundles unmodified Microsoft-signed / WHLK `usbip-win2` installer (+ BSD-2 notices); **no EV cert, no test signing** | **Recommended & Chosen Route** ([PR #12](https://github.com/Nynele/RustMix/pull/12), live enumeration confirmed) |
| **SYSVAD-based virtual audio driver** (`PortCls` / `WaveRT`, optional KMDF control/IPC) | **Yes** — exposes exact named render & capture endpoints | **Yes** — shared-memory WaveRT buffer into user-mode Rust | **~$349+/yr org EV cert + token** + ~$99 Partner Center (attestation); high C/C++ WDK burden | **Rejected (cost)** — documented for reference only |
| **Open-source virtual audio driver base** (e.g., audited community fork of SYSVAD) | **Yes** | **Yes** | Same **org EV cert + signing** burden as SYSVAD | **Rejected (cost)** — documented for reference only |
| **Existing third-party cables** (`VB-CABLE`, `Voicemeeter`, `VAC Lite`) | Partial (depends on tool; standard free `VB-CABLE` and `VAC Lite` = **1 cable**) | **Yes** (if mapped as user-provided endpoints) | **$0** with detect-and-guide (see licensing matrix below) | **Complementary BYO option** |
| **Audio Processing Object (APO)** | **No** — attaches only to an existing endpoint | Partial — in-system DSP only, runs in **user mode** inside `audiodg.exe` | Medium: COM registration & signing | **Not sufficient** for the confirmed requirement |
| **User-mode loopback** (`IAudioClient` loopback / `AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS`) | **No** | No output-path EQ interception; no virtual mic | **$0** (pure user-mode Rust) | **Not sufficient** (meters/recording only) |

---

## Chosen Phase 2 Architecture: `usbip-win2` + User-Mode USB Audio Emulation

**Status: Selected & live enumeration confirmed in [PR #12](https://github.com/Nynele/RustMix/pull/12) (`nynele/rmx-phase2-usbip-virtual-devices`).**

Instead of writing and signing a custom kernel audio driver, RustMix reuses **`usbip-win2`** (BSD-2-Clause), which ships **Microsoft-signed / WHLK drivers** (signed via the Open Source Codesigning Initiative), and runs a **user-mode Rust USB/IP server bound strictly to loopback (`127.0.0.1`)**:

```text
Apps (Game / Discord / Spotify / Browser)
  │  (user selects endpoint in Windows / app settings)
  ▼
[ Windows built-in usbaudio.sys / usbaudio2.sys ]   ◄── Inbox Microsoft driver
  ▲
  │  (virtual USB Audio Class descriptors & isochronous audio frames)
[ usbip-win2 Virtual USB Controller ]               ◄── Unmodified WHLK-signed driver (BSD-2)
  ▲
  │  (USB/IP over TCP loopback, 127.0.0.1 only)
[ RustMix USB/IP Audio Server (user-mode Rust) ]
  ├── RustMix - Game   (render)  ──┐
  ├── RustMix - Chat   (render)  ──┤
  ├── RustMix - Media  (render)  ──┼──► rustmix-dsp (gain, mute, ChatMix, EQ)
  ├── RustMix - Aux    (render)  ──┤          │
  └── RustMix - Mic    (capture) ◄─┤          ▼
                                   │   IAudioClient3 low-latency output
                                   ▼
                     Physical Output Device (Headset / Speakers)
```

### Real-World Precedents
- **`tarekwasfy01/Virtual-Cables`** — user-mode USB/IP server exporting up to **32 UAC1 devices** (48 kHz / 16-bit / stereo), currently **experimental**, bundles `usbip-win2` (a paid Microsoft Store edition also exists). **Must audit its license, stability, maintenance, and packaging before reusing anything**—default stance is that **RustMix implements its own Rust UAC server**, reusing code only if the license clearly permits it.
- **Faderust** (Rust) — virtual USB audio cable using `usbip-win2`
- **Muxella**
- **PadSense**

### Advantages
- **$0 signing cost:** No EV certificate, no Partner Center submission, no test signing, works with **Secure Boot ON**.
- **No custom kernel code:** All USB Audio Class (UAC) emulation, buffering, mixing, and DSP stay in memory-safe user-mode Rust—a bug cannot BSOD Windows.
- **License-friendly:** `usbip-win2` is **BSD-2-Clause**; distribute the **unmodified signed installer** with proper BSD-2 attribution notices.

### Spike Validation Checklist (Required Before Full Build)
Do not assume every edge case works until measured in a real 1-endpoint prototype:
1. **End-to-end single endpoint:** Enumerate one emulated USB Audio render endpoint in Windows, play audio into it, capture frames in RustMix, and render to a physical headset.
2. **Latency, jitter & CPU:** Measure real end-to-end latency, dropout/underrun behavior, and CPU overhead of isochronous USB/IP over TCP loopback (compare against the **< 20 ms** target).
3. **Device naming:** Verify how Windows renders USB string descriptors (`RustMix - Game`, etc.) in Sound settings, Discord, and OBS—and whether names persist cleanly across reboots/reconnects.
4. **Multiple simultaneous devices:** Test **5 separate virtual USB devices** vs **1 composite USB Audio device** exposing 5 interfaces (`Game`, `Chat`, `Media`, `Aux`, `Mic`).
5. **Install / uninstall UX:** Test bundling the **unmodified signed `usbip-win2` installer** (+ BSD-2 notices), silent/guided install flow, and clean removal with zero orphaned endpoints.
6. **Anti-cheat & Secure Boot:** Verify behavior with **Secure Boot ON** and representative kernel anti-cheat games (since `usbip-win2` is WHLK-signed, Secure Boot passes, but anti-cheat tolerance for virtual USB controllers must be tested explicitly).
7. **ARM64 support:** Confirm whether signed `usbip-win2` driver binaries exist and install cleanly on Windows on ARM64.
8. **Security & lifecycle:** Bind USB/IP server strictly to `127.0.0.1`, handle sleep/resume, and detach/reattach cleanly when RustMix restarts.

---

## Rejected Alternative (Documented Only): SYSVAD Virtual Audio Driver

**Status: REJECTED for cost.** Documented for historical/reference context only.

A minimal **SYSVAD-based WaveRT/PortCls** driver would require:

- Single `.inf` / `.sys` / `.cat` package exposing `RustMix - Game`, `Chat`, `Media`, `Aux`, and `Mic`.
- Minimal kernel surface (strip unused sample topologies); ring-buffer/IOCTL IPC to user-mode Rust (`rustmix-dsp` + `IAudioClient3`).
- Lower potential latency than TCP loopback, but carries full WDK/C++ maintenance, SDV/Driver Verifier hardening, and **EV cert + attestation signing** costs.

---

## Driver Signing Reality & Confirmed Economics (Windows 11)

Modern Windows 11 (x64, Secure Boot enabled) **blocks unsigned kernel-mode drivers** by default. There is no free loophole for public end-user distribution of a custom kernel driver.

| Item | Requirement | Confirmed Reality & Cost | Notes |
| --- | --- | --- | --- |
| **EV Code Signing Certificate** | Required to enroll in Microsoft Hardware Dev Center for attestation signing | **Organizations-only**; from **~$349/year + hardware token / Cloud HSM** | Cannot be issued to an individual; requires legal entity identity validation |
| **Azure Artifact Signing** | Cloud signing alternative for apps | **Does NOT cover kernel-mode drivers** | Also **individuals in the EU are ineligible**; useful only for user-mode app binaries where eligible |
| **OSSign (Open Source Codesigning Initiative)** | Free signing for eligible OSS projects | **Not available to RustMix today** | Requires an **OSI-approved license** + **6 months of activity**, and **applications are currently suspended**; **PolyForm Noncommercial 1.0.0 does not qualify** |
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
  | **VAC Lite (Virtual Audio Cable Lite)** | **Freely distributable unmodified** (home/non-commercial only) | **1 cable only** — cannot provide 5 independent channels on its own |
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

1. **Primary Phase 2 route ($0, real `RustMix - *` endpoints, no test signing):**
   - Run a **time-boxed spike** evaluating **`usbip-win2` (unmodified WHLK-signed installer, BSD-2 notices) + user-mode Rust USB/IP Audio Class server on `127.0.0.1`**.
   - If the spike passes latency, device naming, multi-device, Secure Boot/anti-cheat, and uninstall checks, adopt it as RustMix's **primary Phase 2 virtual device backend**.
2. **Phase 1 ships first ($0, zero extra driver):**
   - Ship the driverless WASAPI session mixer + ChatMix + profiles + Mic capture/DSP as the default zero-friction experience.
3. **Optional BYO virtual cable support ($0):**
   - Keep **detect-and-guide** mapping for users who already use **VB-CABLE / Voicemeeter / VAC Lite** (never bundle without written VB-Audio permission; remember standard VB-CABLE and VAC Lite are **1 cable only**).
4. **Deferred Plan B (custom SYSVAD WaveRT driver):**
   - Test signing on a dev VM / own PC only (watermark, anti-cheat caveat); public signing (~$349+/yr org EV cert + token + Partner Center attestation) deferred unless funded/organized.

---

## Phased Plan & Effort Estimates (`usbip-win2` Primary Path)

| Phase / Milestone | Scope | Rough Effort | Deliverable |
| --- | --- | --- | --- |
| **Phase 2.0 — 1-Endpoint `usbip-win2` Spike** | Emulate ONE USB Audio render endpoint over loopback (`127.0.0.1`), play audio into it, capture in RustMix, render to headset. Measure latency/jitter/CPU; check device naming, Secure Boot, anti-cheat, ARM64 | 1–1.5 weeks | Go/No-Go report with measured numbers |
| **Phase 2.1 — Multi-Endpoint Emulation (5 Channels)** | Expose `RustMix - Game`, `Chat`, `Media`, `Aux`, and `Mic` (evaluate 5 separate devices vs 1 composite USB Audio device) | 1.5–2 weeks | All 5 real selectable endpoints in Windows, Discord, OBS, games |
| **Phase 2.2 — Integrate `rustmix-dsp` & `IAudioClient3`** | Wire per-channel gain, mute, ChatMix, EQ/effects, physical mic capture + Mic DSP, and sleep/resume/restart handling | 1.5–2 weeks | Full per-channel DSP + virtual mic end-to-end (< 20 ms target) |
| **Phase 2.3 — Installer, BSD Notices & Hardening** | Bundle unmodified signed `usbip-win2` installer + BSD-2 license notices; clean uninstall check; bind strictly to `127.0.0.1` | 1 week | Reproducible Phase 2 `beta` release (`vX.Y.Z-beta.N`) |

**Total estimated effort (if spike passes):** **~5–6.5 engineering weeks** (vs ~8–11 weeks + ~$349+/yr EV cert for SYSVAD).

---

## Proposed Linear Issues (`RMX`)

Create these under the **RMX** team when ready to kick off Phase 2 (no fake devices):

1. **`RMX`: [Phase 2] Spike: 1 emulated USB Audio endpoint via `usbip-win2` on loopback**
   - Prototype one render endpoint end-to-end (Windows playback → RustMix capture → physical output).
   - Measure latency, jitter, underruns, and CPU usage; test device naming persistence, Secure Boot, anti-cheat, and ARM64 availability.
   - Produce a Go/No-Go decision before investing in all 5 endpoints.
2. **`RMX`: [Phase 2] Multi-endpoint USB Audio Class server (`Game`, `Chat`, `Media`, `Aux`, `Mic`)**
   - Compare 5 separate emulated USB devices vs 1 composite USB Audio device.
   - Ensure stable friendly names across reboots and engine restarts.
3. **`RMX`: [Phase 2] Integrate `rustmix-dsp` mixing engine & `IAudioClient3` low-latency output**
   - Connect emulated endpoints to per-channel gain, mute, ChatMix, EQ/effects, and physical mic capture.
   - Handle standby/sleep/resume and graceful audio drain when the engine stops.
4. **`RMX`: [Phase 2] Bundle unmodified signed `usbip-win2` installer, BSD-2 notices & clean uninstall**
   - Guided/elevated install flow using the unmodified WHLK-signed `usbip-win2` installer.
   - Verify clean uninstall leaves no orphaned endpoints; restrict USB/IP listener strictly to `127.0.0.1`.
5. **`RMX`: [Phase 2 / Optional] Detect-and-guide BYO virtual cable mapping (`VB-CABLE` / `Voicemeeter` / `VAC Lite`)**
   - Auto-detect installed cables/VAIO endpoints; link to official sites if missing; never bundle third-party drivers without written agreement.
6. **`RMX`: [Phase 2 / Plan B — Deferred] SYSVAD WaveRT driver + EV attestation signing**
   - Keep parked unless the `usbip-win2` spike fails hard requirements and an organization/funding path exists.

---

## Decision Summary

1. **Recommended & chosen route (free):** **`usbip-win2` (BSD-2, unmodified WHLK-signed installer) + user-mode Rust USB/IP UAC1 server on `127.0.0.1`** — **$0 signing cost, no custom kernel driver, no test signing, Secure Boot ON**. Implemented in **[PR #12](https://github.com/Nynele/RustMix/pull/12)** with **live enumeration confirmed**.
2. **SYSVAD + EV attestation signing: REJECTED for cost** (~$349+/yr org EV cert + token + Partner Center); documented as a reference alternative only.
3. **OSSign free signing is NOT viable for RustMix today** (requires OSI license + 6 months activity; applications currently suspended; PolyForm Noncommercial 1.0.0 does not qualify).
4. **BYO virtual cables** remain an optional **$0 detect-and-guide** integration (VB-Audio licensing matrix respected; `VAC Lite` is 1 cable home/non-commercial only, freely distributable unmodified).
5. **No fake devices.** Continue validating remaining spike items (sustained latency/CPU, 5-device naming persistence, anti-cheat, ARM64, clean install/uninstall) on top of PR #12.
