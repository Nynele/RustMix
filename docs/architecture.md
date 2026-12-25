# RustMix Architecture Spike (RMX-1)

> Status: decision document (spike). This describes what RustMix can ship on Windows 11, what requires a virtual audio driver, and the trade-offs. It is intentionally honest about platform limits.

## Goal

RustMix is a native Windows per-channel audio mixer in the spirit of SteelSeries Sonar, with less bloat:

- Channels: **Game, Chat, Media, Aux, Mic** (and a mixed "stream" / virtual mic output).
- Per-app routing to a channel.
- Per-channel volume, mute, EQ, and presets.
- **ChatMix**: balance Game vs Chat with one control.
- A virtual microphone that other apps (Discord, games, OBS) can select as an input.

Reference for behavior (functional inspiration only, no assets copied): SteelSeries Sonar's channel/routing model.

## Windows 11 audio primitives we can use (no custom driver)

These are available to a normal user-mode desktop app using WASAPI / Core Audio COM APIs.

| Capability | API | Notes |
|---|---|---|
| Enumerate playback/capture devices | `IMMDeviceEnumerator`, `IMMDevice` | Standard Core Audio. |
| Enumerate active per-app audio sessions | `IAudioSessionManager2::GetSessionEnumerator`, `IAudioSessionControl2` | Gives PID, display name, grouping param, state. |
| Per-session volume/mute | `ISimpleAudioVolume` | This is what the Windows mixer / EarTrumpet use. |
| Per-session peak/meter | `IAudioMeterInformation` | For level meters in the UI. |
| Session create/remove events | `IAudioSessionNotification`, `IAudioSessionEvents` | Needed to keep the app list live. |
| Default device changes | `IMMNotificationClient` | Track device hotplug/default changes. |
| Low-latency shared-mode capture/render | `IAudioClient3` (`InitializeSharedAudioStream`) | Periods down to ~2.5–3 ms depending on endpoint/driver. |
| Per-app endpoint routing (where supported) | Undocumented `IAudioPolicyConfigFactory` (via `AudioPolicyConfigFactory`, `SetPersistedDefaultAudioEndpoint`); distinct from `IPolicyConfig`, which only changes system-default endpoints | Mirrors "Settings > System > Sound > Volume mixer" per-app output/input selection on Windows 10 1803+ / Windows 11, but the interface is **undocumented and version-fragile**. EarTrumpet and similar tools rely on it. |
| Loopback capture of an endpoint/process | `IAudioClient` loopback, `AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS` (Win10 2004+) | Useful for metering/visualization or capture; process loopback is supported but has caveats (DRM/exclusive-mode apps, some system sounds). |

### What "no driver" can realistically deliver (Phase 1)

A useful, shippable mixer **without any custom driver**:

1. **Per-app volume and mute** for every active session (Game/Chat/Media buckets are *logical* groups assigned by the user/rules).
2. **App list with icons, names, live meters**.
3. **Routing apps to physical output devices** (headset vs speakers) via the undocumented policy-config interface, with a clear fallback/error when Windows refuses.
4. **ChatMix as a control** that adjusts the relative volume of two logical groups (e.g. lower "Game" group when "Chat" group is active) - this is just session-volume automation.
5. **Profiles/presets** stored in config (JSON/TOML) and applied to session volumes / device assignments.
6. **Hotkeys** (global) for volume/mute/ChatMix.

This is roughly the "EarTrumpet + profiles + ChatMix" tier. It is valuable, but it is **not** the full Sonar model, because Windows still sees only real physical devices, not "Game/Chat/Media" virtual endpoints.

### Hard limits of the no-driver approach

- **No real virtual channel endpoints.** We cannot make "RustMix Game" appear as a playback device in Discord/Spotify/games unless we install a virtual audio device.
- **No per-channel EQ in the output path.** `ISimpleAudioVolume` is volume/mute only. We cannot insert DSP into another process's shared-mode stream without an APO or a virtual device we own.
- **No virtual microphone.** A mixed mic+apps capture endpoint requires a virtual capture device.
- **Per-app routing is undocumented.** `IPolicyConfig` is not a supported public API; it can break across Windows updates. We must isolate it behind an adapter and detect failure.
- **Some apps are special.** Exclusive-mode streams, some DRM content, system sounds, and apps that pin their own endpoint may not behave.
- **UWP/AppContainer apps** expose sessions differently; PID/display-name resolution needs care.

## What requires virtual devices (Phase 2 / "real Sonar" model)

To match Sonar's core UX, apps must be able to select **RustMix Game / Chat / Media / Aux** as their output device in Windows. That means virtual audio endpoints.

| Capability | Why a driver/virtual device is needed |
|---|---|
| Virtual playback endpoints (Game, Chat, Media, Aux) visible system-wide | Windows only exposes endpoints backed by an audio device/driver. |
| Per-channel EQ/DSP | Audio must flow through a pipeline we control (render to virtual endpoint -> DSP -> render to physical endpoint). |
| Virtual mic / "Stream" mix | A capture endpoint that mixes mic + selected app channels. |
| Reliable routing UX | Users/apps pick the virtual endpoint directly; no undocumented per-app routing hacks needed for the common case. |

### Driver options (and the hard part)

| Option | Pros | Cons |
|---|---|---|
| **Custom AVStream/KS virtual audio driver** (like VB-CABLE/Virtual Audio Cable style) | Full control, minimal dependencies, can expose exactly the endpoints we need. | Kernel-mode development; must be **signed** for Windows 11 (Partner Center attestation signing; EV cert required to enroll; HLK/attestation workflow). Distribution/install is the main product risk. Needs a real install/updater story and Secure Boot compatibility. |
| **SysVAD-based sample-derived driver** | Microsoft sample gives a starting point. | Same signing/distribution burden; sample is not a product. |
| **Existing open virtual driver** (e.g. community Virtual Audio Driver projects) | Faster prototype. | License/maintenance/signing provenance must be audited; still needs a signed build we can distribute. |
| **APO (Audio Processing Object)** on an existing endpoint | In-system DSP running in user mode inside the Windows audio engine (`audiodg.exe`); lower added latency than a separate user-mode hop. | Does not create new virtual endpoints; install/registration/signing is still non-trivial; harder to target "per channel" as separate devices. |
| **User-mode only "virtual device"** | No kernel code. | Not possible for a true system-wide endpoint; Windows does not support user-mode-only virtual audio endpoints. |

**Conclusion:** the "real routing + per-channel EQ + virtual mic" feature set requires a **signed virtual audio driver** (or a bundled, signed third-party driver with a compatible license). This is feasible, but it is an explicit packaging/signing/cost milestone, not "just code".

### Honest recommendation

- **Phase 1 (no driver, ship first):** WASAPI session mixer + per-app endpoint assignment via isolated policy-config adapter + ChatMix + profiles + hotkeys. Market as "per-app mixer/control" honestly.
- **Phase 2 (driver milestone):** introduce a signed virtual-audio driver exposing Game/Chat/Media/Aux render endpoints + a broadcast capture endpoint. Move the DSP/EQ pipeline to user-mode processing between virtual render endpoints and the selected physical endpoint (lower kernel risk than kernel DSP).
- **Do not fake it:** never claim per-channel EQ/routing works if it is only session volume. The UI must reflect the actual capability level.

## Latency and trade-offs

| Path | Expected latency | Notes |
|---|---|---|
| Session volume/mute (Phase 1) | Effectively none added to audio path (control-plane only) | We change volume, not the audio stream. |
| WASAPI shared mode (default) | ~10 ms typical engine period | Stable, compatible. |
| WASAPI shared low-latency (`IAudioClient3`) | ~2.5–10 ms, hardware/driver dependent | Good target for the Phase 2 mixing engine. |
| WASAPI exclusive mode | ~1–10 ms | Lowest, but locks endpoint and breaks sharing; bad default for a mixer. |
| User-mode virtual-device mixing (Phase 2) | physical buffer + virtual buffer + processing, typically **10–30 ms** added; can be tuned lower with small buffers | Acceptable for Game/Chat/Media; must be measured. Risk of glitches if buffers too small. |
| User-mode APO DSP | Lower added latency than a separate user-mode hop (runs inside `audiodg.exe`) | Still requires APO registration/signing and does not create virtual endpoints; not required for v1. |

### Latency budget (Phase 2 target)

- Target: < 20 ms added end-to-end for virtual-channel routing on typical consumer devices.
- Provide a buffer-size/latency setting (safe default, "low latency" advanced option).
- Measure with loopback + timestamped impulses; report numbers in docs, don't guess.

## Proposed crate/workspace layout

The workspace is split so the risky Windows/audio surface is isolated and testable.

```
Cargo.toml                  # workspace
crates/
  rustmix-core/             # pure domain: channels, profiles, routing rules, ChatMix math, config model
  rustmix-audio/            # Windows audio adapter: WASAPI sessions/devices, policy-config routing, meters
  rustmix-dsp/              # DSP pipeline: EQ, gain, mixing graph (no Windows COM)
  rustmix-ui/               # native Windows UI (app shell)
  rustmix-daemon/           # optional background service/agent for hotkeys + session watch (if split)
apps/
  rustmix/                  # main desktop binary (wires UI + audio + core)
docs/
  architecture.md
```

Guidelines:
- `rustmix-core` must not depend on Windows COM; keep it unit-testable on any OS.
- `rustmix-audio` owns all unsafe/COM/Win32 interop behind safe traits.
- `rustmix-dsp` operates on buffers/samples; deterministic tests with no audio device.
- The UI talks to core/audio through traits/messages, not raw COM types.

## Risks / open questions

- **Undocumented routing API stability:** wrap and feature-detect; keep manual fallback.
- **Driver signing & distribution:** budget/cert/Partner Center/SmartScreen reputation.
- **APO vs user-mode DSP:** start user-mode for control; revisit APO only if latency forces it.
- **Process identity:** some sessions have no friendly name/icon; need robust PID -> app resolution.
- **Accessibility & keyboard control:** must not be an afterthought.
- **No bloat:** no web runtime, no always-on telemetry, minimal background footprint.

## Decision

1. Build Phase 1 on supported WASAPI session APIs + an isolated undocumented routing adapter.
2. Design the domain model (channels, routing rules, profiles) now so Phase 2 can slot virtual devices under the same model.
3. Treat the virtual-audio driver as a separate, explicitly-scoped milestone with signing/distribution as first-class work.
4. Keep the code native Rust, workspace-split, and CI-enforced (`fmt`, `clippy -D warnings`, Windows build).
