# WASAPI Per-Application Audio Sessions (RMX-3)

This document summarizes the Windows audio session backend implemented in `crates/rustmix-audio`.

## What It Does

- **Device enumeration (`AudioBackend::list_devices`, `AudioBackend::list_capture_devices`)**
  - Uses `IMMDeviceEnumerator::EnumAudioEndpoints(eRender / eCapture, DEVICE_STATE_ACTIVE)` to list active playback and capture (microphone) endpoints.
  - Marks the default render (`eMultimedia`) and default capture (`eConsole`) endpoints.
  - Reads friendly names via `IPropertyStore::GetValue(&PKEY_DEVICE_FRIENDLY_NAME)`.
- **Session enumeration across ALL active render endpoints (`AudioBackend::list_sessions`)**
  - Activates `IAudioSessionManager2` and registers `IAudioSessionNotification` on **every active render endpoint**, not only the default endpoint.
  - Deduplicates sessions by `session_id` across endpoints, skips expired sessions (`AudioSessionStateExpired`).
  - Resolves process identity using `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `QueryFullProcessImageNameW` (falling back to the display name when unavailable, and `"System Sounds"` for PID `0`).
  - Reads linear master volume and mute state from `ISimpleAudioVolume`.
- **P0 Bridge PCM Stream APIs (`AudioCaptureStream`, `AudioRenderStream`, `PcmFormat`)**
  - `WasapiThread::open_capture_stream(device_id: Option<&str>) -> Result<AudioCaptureStream, AudioError>`
    - Dedicated MTA shared-mode `IAudioCaptureClient` thread yielding interleaved `f32` PCM via `drain_samples(&mut Vec<f32>)`.
  - `WasapiThread::open_render_stream(device_id: Option<&str>) -> Result<AudioRenderStream, AudioError>`
    - Dedicated MTA shared-mode `IAudioRenderClient` thread accepting interleaved `f32` PCM via non-blocking `push_samples(&[f32])`.
  - Both streams use `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY` so callers work exclusively in interleaved `f32` PCM at the endpoint's `PcmFormat { sample_rate, channels }`.
  - Each stream owns its own COM MTA apartment and stops/releases cleanly on `Drop`.
- **Per-session volume & mute control**
  - `set_session_volume` clamps volume to `0.0..=1.0` and applies `ISimpleAudioVolume::SetMasterVolume`.
  - `set_session_mute` applies `ISimpleAudioVolume::SetMute`.
  - Returns `AudioError::NotFound` if the session identifier is no longer active.
- **Live session notifications (`WasapiBackend::drain_events`)**
  - Registers `IAudioSessionNotification` on `IAudioSessionManager2` for new sessions (`SessionEvent::Added`).
  - Registers `IAudioSessionEvents` on existing and newly created sessions for:
    - `OnSimpleVolumeChanged` -> `SessionEvent::VolumeChanged`
    - `OnStateChanged(AudioSessionStateExpired)` / `OnSessionDisconnected` -> `SessionEvent::Removed`
  - Events are forwarded through a thread-safe `std::sync::mpsc` channel for non-blocking polling from the UI or daemon thread.
- **COM hygiene & memory management**
  - Initializes COM as MTA (`COINIT_MULTITHREADED`) and only calls `CoUninitialize` on `Drop` if this instance performed the initialization (handles `RPC_E_CHANGED_MODE` gracefully).
  - Frees every `PWSTR` returned by Core Audio APIs with `CoTaskMemFree`.
  - Unregisters both manager and per-session COM callbacks on `Drop`.
  - Isolates all `unsafe` blocks inside `crates/rustmix-audio/src/wasapi.rs`.
- **Non-Windows fallback**
  - Exposes a stub `WasapiBackend` returning `AudioError::Unimplemented` so the rest of the workspace compiles and tests cleanly on non-Windows targets.

## Dependencies Added

- `windows-core = "0.61"` (required by the `#[implement]` proc macro in `windows 0.61`).
- `Win32_System_Variant` feature on `windows` (required for `IMMDevice::Activate` and `IPropertyStore::GetValue`).
- `PKEY_DEVICE_FRIENDLY_NAME` is defined locally as a `PROPERTYKEY` constant to avoid pulling in `Win32_Devices_FunctionDiscovery`.

## Threading & COM Apartment Requirement (Important)

- `WasapiBackend` is **strictly MTA and thread-affine (`!Send + !Sync`)**.
- UI frameworks such as `egui`/`winit` commonly initialize COM on the main thread as **STA** (`COINIT_APARTMENTTHREADED`). Calling `WasapiBackend::new()` on an STA thread returns `AudioError::Backend` (`RPC_E_CHANGED_MODE`) instead of silently failing inside Core Audio.
- **Recommended usage from UI threads:** spawn **`WasapiThread::spawn()`**, which creates a dedicated `"rustmix-audio"` thread that initializes COM as `COINIT_MULTITHREADED` itself, never touches COM on the UI thread, implements `AudioBackend`, and shuts down cleanly on `Drop`.
  - Public API on `WasapiThread`:
    - `WasapiThread::spawn() -> Result<Self, AudioError>`
    - `snapshot(&self) -> Result<AudioSnapshot, AudioError>` (combined devices + sessions snapshot in one round-trip)
    - `list_devices(&self) -> Result<Vec<AudioDevice>, AudioError>`
    - `list_capture_devices(&self) -> Result<Vec<AudioDevice>, AudioError>`
    - `list_sessions(&self) -> Result<Vec<AudioSession>, AudioError>` (all active render endpoints)
    - `set_session_volume(&self, session_id: &str, volume: f32) -> Result<(), AudioError>`
    - `set_session_mute(&self, session_id: &str, muted: bool) -> Result<(), AudioError>`
    - `drain_events(&self) -> Vec<SessionEvent>`
    - `sync_session_notifications(&self) -> Result<(), AudioError>` (call after receiving `SessionEvent::Created`)
    - `open_capture_stream(&self, device_id: Option<&str>) -> Result<AudioCaptureStream, AudioError>`
    - `open_render_stream(&self, device_id: Option<&str>) -> Result<AudioRenderStream, AudioError>`
    - `check_rustmix_defaults(&self) -> Result<DefaultEndpointStatus, AudioError>` (verifies `eRender` → `RustMix - Game` and `eCapture` → `RustMix - Mic` across all 3 roles)
    - `set_rustmix_defaults(&self) -> Result<DefaultEndpointStatus, AudioError>` (sets both via `IPolicyConfig::SetDefaultEndpoint` for `eConsole`, `eMultimedia`, `eCommunications` and verifies every role switched)
    - `set_default_endpoint(&self, device_id: &str) -> Result<(), AudioError>`
  - All fallible operations surface `Result<_, AudioError>` directly to the caller so the UI can display accurate error states.
- **Double-init guard:** `ComGuard` tracks active MTA acquisitions per thread via a `thread_local!` counter. `S_OK` and `S_FALSE` both increment the COM apartment refcount and are balanced by a matching `CoUninitialize()` on `Drop`, after every callback handle and COM interface has been released. If multiple `WasapiBackend` instances coexist on the same MTA thread, a warning is logged.

## Honest Scope & Limitations

- Targets the **default multimedia playback endpoint** (`eRender`, `eMultimedia`). Multi-endpoint session watching and per-app device routing belong to separate follow-up work.
- Does not create virtual audio devices or require a signed kernel driver.
- Live session hardware tests depend on an active Windows audio endpoint, so unit tests use `StubAudioBackend`.
