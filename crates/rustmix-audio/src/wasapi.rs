use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use tracing::warn;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, MAX_PATH, PROPERTYKEY,
};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive,
    AudioSessionStateExpired, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IAudioSessionControl,
    IAudioSessionControl2, IAudioSessionEnumerator, IAudioSessionEvents, IAudioSessionEvents_Impl,
    IAudioSessionManager2, IAudioSessionNotification, IAudioSessionNotification_Impl,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eCapture, eConsole, eMultimedia,
    eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{BOOL, GUID, Interface, PCWSTR, PWSTR, Ref, implement};

use rustmix_core::ChannelId;

use crate::policy_config::{
    ALL_ROLES, set_app_default_endpoint_all_roles, set_default_endpoint_all_roles,
};
use crate::{
    ACTIVE_HOLD_MS, ACTIVE_PEAK_THRESHOLD, AudioBackend, AudioDevice, AudioError, AudioSession,
    DefaultEndpointStatus, SessionEvent, SessionPeak, VIRTUAL_GAME_DEVICE_NAME,
    VIRTUAL_MIC_DEVICE_NAME, channel_endpoint_name, clean_display_name, is_system_session,
    should_show_session,
};

/// Maximum queued live session events before dropping excess notifications.
const EVENT_QUEUE_CAPACITY: usize = 256;

/// `PKEY_Device_FriendlyName` (`{a45c254e-df1c-4efd-8020-67d146a850e0}`, 14).
/// Defined directly to avoid pulling in the `Win32_Devices_FunctionDiscovery` feature.
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c_254e_df1c_4efd_8020_67d1_46a8_50e0),
    pid: 14,
};

thread_local! {
    /// Tracks active [`ComGuard`] MTA acquisitions on the current thread so
    /// multiple backends or recreate sequences balance `CoInitializeEx` /
    /// `CoUninitialize` safely and emit a diagnostic if double-initialized.
    static ACTIVE_MTA_GUARDS: Cell<usize> = const { Cell::new(0) };
}

/// Owns a balanced COM MTA initialization on the constructing thread.
///
/// Must be stored as the **last** field of [`WasapiBackend`] so all COM
/// callbacks are unregistered and all COM interfaces are released before
/// `CoUninitialize` executes.
///
/// Contract:
/// - `S_OK` initializes the current thread as MTA.
/// - `S_FALSE` indicates the current thread is already initialized as MTA
///   (double-init); Windows still increments the per-thread refcount, so
///   `Drop` balances it with a matching `CoUninitialize`.
/// - `RPC_E_CHANGED_MODE` indicates the current thread is already initialized
///   with an incompatible apartment (typically STA, e.g. an `egui`/`winit` UI
///   thread). It is rejected with an explicit error — callers must run
///   `WasapiBackend` on a dedicated MTA thread (or use [`crate::WasapiThread`]).
pub struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    pub fn init_mta() -> Result<Self, AudioError> {
        // RPC_E_CHANGED_MODE (0x80010106) means COM is already initialized on this
        // thread with a different apartment model (typically STA), which is invalid
        // for our MTA Core Audio usage.
        const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32.cast_signed();
        const S_FALSE_CODE: i32 = 1;

        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            let previous = ACTIVE_MTA_GUARDS.with(|c| {
                let prev = c.get();
                c.set(prev.saturating_add(1));
                prev
            });
            if hr.0 == S_FALSE_CODE && previous > 0 {
                warn!(
                    active_guards = previous + 1,
                    "WasapiBackend initialized more than once on the same MTA thread; COM refcount will be balanced on drop"
                );
            }
            Ok(Self { initialized: true })
        } else if hr.0 == RPC_E_CHANGED_MODE {
            Err(AudioError::Backend(
                "COM is already initialized on this thread with a non-MTA apartment (typically STA from the UI thread); run WasapiBackend on a dedicated MTA thread or use WasapiThread::spawn()"
                    .to_owned(),
            ))
        } else {
            Err(AudioError::Backend(format!(
                "CoInitializeEx failed: {hr:?}"
            )))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            ACTIVE_MTA_GUARDS.with(|c| c.set(c.get().saturating_sub(1)));
            unsafe { CoUninitialize() };
        }
    }
}

/// Holds the COM session notification registration for the lifetime of [`WasapiBackend`].
struct SessionNotificationHandle {
    manager: IAudioSessionManager2,
    callback: IAudioSessionNotification,
}

impl Drop for SessionNotificationHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = self.manager.UnregisterSessionNotification(&self.callback);
        }
    }
}

/// Holds a per-session COM events registration.
struct SessionEventsHandle {
    control: IAudioSessionControl,
    events: IAudioSessionEvents,
}

impl Drop for SessionEventsHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .control
                .UnregisterAudioSessionNotification(&self.events);
        }
    }
}

/// WASAPI-backed audio session and endpoint controller.
///
/// - Thread-affine (`!Send + !Sync`) so COM interfaces and `CoUninitialize` always
///   execute on the constructing MTA thread.
/// - `OnSessionCreated` only enqueues a lightweight [`SessionEvent::Created`] signal
///   onto a bounded channel so it never blocks the Windows audio engine. Callers
///   refresh and register new sessions outside the callback via
///   [`WasapiBackend::sync_session_notifications`].
/// - Field declaration order ensures callbacks unregister and COM interfaces drop
///   **before** [`ComGuard`] calls `CoUninitialize`.
pub struct WasapiBackend {
    session_events: Vec<SessionEventsHandle>,
    registered_ids: HashSet<String>,
    last_emitting: RefCell<HashMap<String, Instant>>,
    session_notifications: Vec<SessionNotificationHandle>,
    managers: Vec<IAudioSessionManager2>,
    enumerator: IMMDeviceEnumerator,
    event_tx: SyncSender<SessionEvent>,
    event_rx: Receiver<SessionEvent>,
    _thread_affine: PhantomData<Rc<()>>,
    _com: ComGuard,
}

impl WasapiBackend {
    pub fn new() -> Result<Self, AudioError> {
        let com = ComGuard::init_mta()?;

        let enumerator: IMMDeviceEnumerator = unsafe {
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        }
        .map_err(|e| AudioError::Backend(format!("CoCreateInstance(MMDeviceEnumerator): {e}")))?;

        let (tx, rx) = mpsc::sync_channel::<SessionEvent>(EVENT_QUEUE_CAPACITY);
        let (managers, session_notifications) = activate_all_render_managers(&enumerator, &tx)?;

        let mut backend = Self {
            session_events: Vec::new(),
            registered_ids: HashSet::new(),
            last_emitting: RefCell::new(HashMap::new()),
            session_notifications,
            managers,
            enumerator,
            event_tx: tx,
            event_rx: rx,
            _thread_affine: PhantomData,
            _com: com,
        };

        // Initial scan registers notifications for already-active sessions across all endpoints.
        backend.sync_session_notifications()?;
        Ok(backend)
    }

    /// Checks whether Windows default playback (`RustMix - Game`) and recording
    /// (`RustMix - Mic`) endpoints are configured across all roles.
    pub fn check_rustmix_defaults(&self) -> Result<DefaultEndpointStatus, AudioError> {
        let render_devices = list_endpoints(&self.enumerator, eRender, eMultimedia)?;
        let capture_devices = list_endpoints(&self.enumerator, eCapture, eConsole)?;

        let render_default = render_devices.iter().find(|d| d.is_default);
        let capture_default = capture_devices.iter().find(|d| d.is_default);

        let playback_is_rustmix_game =
            self.all_roles_match_name(eRender, VIRTUAL_GAME_DEVICE_NAME)?;
        let capture_is_rustmix_mic =
            self.all_roles_match_name(eCapture, VIRTUAL_MIC_DEVICE_NAME)?;

        Ok(DefaultEndpointStatus {
            playback_default_id: render_default.map(|d| d.id.clone()),
            playback_default_name: render_default.map(|d| d.name.clone()),
            playback_is_rustmix_game,
            capture_default_id: capture_default.map(|d| d.id.clone()),
            capture_default_name: capture_default.map(|d| d.name.clone()),
            capture_is_rustmix_mic,
        })
    }

    /// Sets `device_id` as the Windows default endpoint for all three roles
    /// (`eConsole`, `eMultimedia`, `eCommunications`).
    pub fn set_default_endpoint(&self, device_id: &str) -> Result<(), AudioError> {
        let _ = &self.enumerator;
        set_default_endpoint_all_roles(device_id)
    }

    /// Reroutes `pid` to the virtual endpoint for `channel` (`RustMix - Game`,
    /// `Chat`, `Media`, `Aux`, or `Mic`) across all three roles via
    /// `IAudioPolicyConfigFactory::SetPersistedDefaultAudioEndpoint`.
    ///
    /// Returns the target endpoint ID on success.
    pub fn route_app_to_channel(&self, pid: u32, channel: ChannelId) -> Result<String, AudioError> {
        let expected_name = channel_endpoint_name(channel).ok_or_else(|| {
            AudioError::Backend(format!(
                "channel {channel:?} does not map to a single virtual endpoint"
            ))
        })?;
        let is_capture = channel == ChannelId::Mic;
        let (flow, default_role) = if is_capture {
            (eCapture, eConsole)
        } else {
            (eRender, eMultimedia)
        };
        let endpoints = list_endpoints(&self.enumerator, flow, default_role)?;
        let target = find_device_by_name(&endpoints, expected_name).ok_or_else(|| {
            AudioError::NotFound(format!(
                "Could not find '{expected_name}' in active Windows audio endpoints"
            ))
        })?;
        set_app_default_endpoint_all_roles(pid, &target.id, flow, is_capture)?;
        Ok(target.id.clone())
    }

    /// Finds `RustMix - Game` (playback) and `RustMix - Mic` (recording), sets
    /// both as Windows defaults across `eConsole`, `eMultimedia`, and
    /// `eCommunications`, and **verifies** that every role actually switched.
    pub fn set_rustmix_defaults(&self) -> Result<DefaultEndpointStatus, AudioError> {
        let render_devices = list_endpoints(&self.enumerator, eRender, eMultimedia)?;
        let capture_devices = list_endpoints(&self.enumerator, eCapture, eConsole)?;

        let game =
            find_device_by_name(&render_devices, VIRTUAL_GAME_DEVICE_NAME).ok_or_else(|| {
                AudioError::NotFound(format!(
                    "Could not find '{VIRTUAL_GAME_DEVICE_NAME}' in Windows playback devices. Start/attach the RustMix virtual audio server or driver, then click Refresh."
                ))
            })?;
        let mic =
            find_device_by_name(&capture_devices, VIRTUAL_MIC_DEVICE_NAME).ok_or_else(|| {
                AudioError::NotFound(format!(
                    "Could not find '{VIRTUAL_MIC_DEVICE_NAME}' in Windows recording devices. Start/attach the RustMix virtual audio server or driver, then click Refresh."
                ))
            })?;

        set_default_endpoint_all_roles(&game.id)?;
        verify_default_all_roles(
            &self.enumerator,
            eRender,
            &game.id,
            VIRTUAL_GAME_DEVICE_NAME,
        )?;

        set_default_endpoint_all_roles(&mic.id)?;
        verify_default_all_roles(&self.enumerator, eCapture, &mic.id, VIRTUAL_MIC_DEVICE_NAME)?;

        self.check_rustmix_defaults()
    }

    fn all_roles_match_name(
        &self,
        flow: EDataFlow,
        expected_name: &str,
    ) -> Result<bool, AudioError> {
        let endpoints = list_endpoints(&self.enumerator, flow, eMultimedia)?;
        for role in ALL_ROLES {
            let Ok(device) = (unsafe { self.enumerator.GetDefaultAudioEndpoint(flow, role) })
            else {
                return Ok(false);
            };
            let Ok(id_raw) = (unsafe { device.GetId() }) else {
                return Ok(false);
            };
            let id = pwstr_to_string_and_free(id_raw);
            let matches = endpoints
                .iter()
                .find(|d| d.id == id)
                .is_some_and(|d| device_name_matches(&d.name, expected_name));
            if !matches {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Reads live instantaneous peak levels (`0.0..=1.0`) for all active non-system
    /// render sessions across all active endpoints (including virtual `RustMix - *`
    /// devices). Callers can pass the result to [`crate::map_session_peaks_to_channels`]
    /// so channel meters follow drag-and-drop assignments instantaneously.
    pub fn list_session_peaks(&self) -> Result<Vec<SessionPeak>, AudioError> {
        let active_managers = enumerate_render_managers(&self.enumerator);
        let managers: &[IAudioSessionManager2] = if active_managers.is_empty() {
            &self.managers
        } else {
            &active_managers
        };

        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for manager in managers {
            let Ok(enumerator) = (unsafe { manager.GetSessionEnumerator() }) else {
                continue;
            };
            let Ok(count) = (unsafe { enumerator.GetCount() }) else {
                continue;
            };
            for i in 0..count {
                let Ok(control) = (unsafe { enumerator.GetSession(i) }) else {
                    continue;
                };
                if let Some(sp) = read_session_peak(&control)
                    && seen.insert(sp.session_id.clone())
                {
                    out.push(sp);
                }
            }
        }
        Ok(out)
    }

    /// Scans active sessions across all active render endpoints and registers
    /// deduplicated per-session callbacks for any session not yet tracked. Call
    /// this outside COM callbacks (e.g. after draining [`SessionEvent::Created`]).
    pub fn sync_session_notifications(&mut self) -> Result<(), AudioError> {
        for manager in &self.managers {
            let enumerator = match unsafe { manager.GetSessionEnumerator() } {
                Ok(e) => e,
                Err(e) => {
                    warn!(error = %e, "GetSessionEnumerator failed for endpoint");
                    continue;
                }
            };
            let count = match unsafe { enumerator.GetCount() } {
                Ok(c) => c,
                Err(e) => {
                    warn!(error = %e, "GetCount failed for endpoint");
                    continue;
                }
            };

            for i in 0..count {
                let Ok(control) = (unsafe { enumerator.GetSession(i) }) else {
                    continue;
                };
                let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if unsafe { control2.GetState() }.ok() == Some(AudioSessionStateExpired) {
                    continue;
                }
                let Ok(id_raw) = (unsafe { control2.GetSessionIdentifier() }) else {
                    continue;
                };
                let session_id = pwstr_to_string_and_free(id_raw);
                if session_id.is_empty() || self.registered_ids.contains(&session_id) {
                    continue;
                }
                let Ok(pid) = (unsafe { control2.GetProcessId() }) else {
                    continue;
                };

                let events: IAudioSessionEvents = SessionEventsCallback {
                    tx: self.event_tx.clone(),
                    session_id: session_id.clone(),
                    pid,
                    removed_emitted: Arc::new(AtomicBool::new(false)),
                }
                .into();

                if let Err(e) = unsafe { control.RegisterAudioSessionNotification(&events) } {
                    warn!(error = %e, session_id = %session_id, "failed to register session events");
                    continue;
                }

                self.registered_ids.insert(session_id);
                self.session_events
                    .push(SessionEventsHandle { control, events });
            }
        }
        Ok(())
    }

    fn with_session<T>(
        &self,
        session_id: &str,
        f: impl FnOnce(&IAudioSessionControl2, &ISimpleAudioVolume) -> Result<T, AudioError>,
    ) -> Result<T, AudioError> {
        let active_managers = enumerate_render_managers(&self.enumerator);
        let managers: &[IAudioSessionManager2] = if active_managers.is_empty() {
            &self.managers
        } else {
            &active_managers
        };
        for manager in managers {
            let Ok(enumerator) = (unsafe { manager.GetSessionEnumerator() }) else {
                continue;
            };
            let Ok(count) = (unsafe { enumerator.GetCount() }) else {
                continue;
            };

            for i in 0..count {
                let Ok(control) = (unsafe { enumerator.GetSession(i) }) else {
                    continue;
                };
                let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let id = pwstr_to_string_lossy(unsafe { control2.GetSessionIdentifier() });
                if id == session_id {
                    let volume: ISimpleAudioVolume = control.cast().map_err(|e| {
                        AudioError::Backend(format!("cast ISimpleAudioVolume: {e}"))
                    })?;
                    return f(&control2, &volume);
                }
            }
        }
        Err(AudioError::NotFound(session_id.to_owned()))
    }
}

impl Drop for WasapiBackend {
    fn drop(&mut self) {
        // Explicit early clear keeps unregistration order obvious even before field drops.
        self.session_events.clear();
        self.registered_ids.clear();
        self.session_notifications.clear();
    }
}

impl AudioBackend for WasapiBackend {
    fn list_devices(&self) -> Result<Vec<AudioDevice>, AudioError> {
        list_endpoints(&self.enumerator, eRender, eMultimedia)
    }

    fn list_capture_devices(&self) -> Result<Vec<AudioDevice>, AudioError> {
        list_endpoints(&self.enumerator, eCapture, eConsole)
    }

    fn list_sessions(&self) -> Result<Vec<AudioSession>, AudioError> {
        // Re-enumerate all active render endpoints each call so virtual devices
        // attached after startup (e.g. RustMix - Game/Media/Chat/Aux) are always included.
        let active_managers = enumerate_render_managers(&self.enumerator);
        let managers: &[IAudioSessionManager2] = if active_managers.is_empty() {
            &self.managers
        } else {
            &active_managers
        };

        let now = Instant::now();
        let mut last_emitting = self.last_emitting.borrow_mut();
        let prune_after = Duration::from_millis(ACTIVE_HOLD_MS.saturating_mul(4));
        last_emitting.retain(|_, t| now.saturating_duration_since(*t) <= prune_after);

        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for manager in managers {
            let enumerator: IAudioSessionEnumerator =
                match unsafe { manager.GetSessionEnumerator() } {
                    Ok(e) => e,
                    Err(e) => {
                        warn!(error = %e, "GetSessionEnumerator failed for endpoint");
                        continue;
                    }
                };
            let count = match unsafe { enumerator.GetCount() } {
                Ok(c) => c,
                Err(e) => {
                    warn!(error = %e, "GetCount failed for endpoint");
                    continue;
                }
            };
            for i in 0..count {
                let Ok(control) = (unsafe { enumerator.GetSession(i) }) else {
                    continue;
                };
                if let Some(session) = read_session(&control, &mut last_emitting, now)
                    && seen.insert(session.id.clone())
                {
                    out.push(session);
                }
            }
        }
        Ok(out)
    }

    fn set_session_volume(&self, session_id: &str, volume: f32) -> Result<(), AudioError> {
        let clamped = if volume.is_nan() {
            0.0
        } else {
            volume.clamp(0.0, 1.0)
        };
        self.with_session(session_id, |_control, simple| {
            unsafe { simple.SetMasterVolume(clamped, std::ptr::null()) }
                .map_err(|e| AudioError::Backend(format!("SetMasterVolume: {e}")))
        })
    }

    fn set_session_mute(&self, session_id: &str, muted: bool) -> Result<(), AudioError> {
        self.with_session(session_id, |_control, simple| {
            unsafe { simple.SetMute(muted, std::ptr::null()) }
                .map_err(|e| AudioError::Backend(format!("SetMute: {e}")))
        })
    }

    fn drain_events(&self) -> Vec<SessionEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

fn read_session_peak(control: &IAudioSessionControl) -> Option<SessionPeak> {
    let control2: IAudioSessionControl2 = control.cast().ok()?;
    let state = unsafe { control2.GetState() }.ok()?;
    if state != AudioSessionStateActive {
        return None;
    }
    let session_id = pwstr_to_string_and_free(unsafe { control2.GetSessionIdentifier() }.ok()?);
    if session_id.is_empty() {
        return None;
    }
    let pid = unsafe { control2.GetProcessId() }.ok()?;
    let display = pwstr_to_string_lossy(unsafe { control.GetDisplayName() });
    let (app_path, display_name) = resolve_identity(pid, &display);
    if is_system_session(pid, &app_path, &display_name) {
        return None;
    }
    let peak = control
        .cast::<IAudioMeterInformation>()
        .ok()
        .and_then(|meter| unsafe { meter.GetPeakValue() }.ok())
        .filter(|p| p.is_finite())
        .map_or(0.0, |p| p.clamp(0.0, 1.0));
    Some(SessionPeak {
        session_id,
        pid,
        app_key: clean_display_name(&display_name).to_ascii_lowercase(),
        peak,
    })
}

fn read_session(
    control: &IAudioSessionControl,
    last_emitting: &mut HashMap<String, Instant>,
    now: Instant,
) -> Option<AudioSession> {
    let control2: IAudioSessionControl2 = control.cast().ok()?;
    let state = unsafe { control2.GetState() }.ok()?;
    let is_active = state == AudioSessionStateActive;
    if !is_active {
        return None;
    }

    let session_id = pwstr_to_string_and_free(unsafe { control2.GetSessionIdentifier() }.ok()?);
    if session_id.is_empty() {
        return None;
    }

    let peak = control
        .cast::<IAudioMeterInformation>()
        .ok()
        .and_then(|meter| unsafe { meter.GetPeakValue() }.ok());
    if let Some(p) = peak
        && p.is_finite()
        && p > ACTIVE_PEAK_THRESHOLD
    {
        last_emitting.insert(session_id.clone(), now);
    }
    let last_seen = last_emitting.get(&session_id).copied();
    if !should_show_session(is_active, peak, last_seen, now) {
        return None;
    }

    let pid = unsafe { control2.GetProcessId() }.ok()?;
    let display = pwstr_to_string_lossy(unsafe { control.GetDisplayName() });
    let (app_path, display_name) = resolve_identity(pid, &display);
    if is_system_session(pid, &app_path, &display_name) {
        return None;
    }

    let simple: ISimpleAudioVolume = control.cast().ok()?;
    let volume = unsafe { simple.GetMasterVolume() }.ok()?;
    let muted = unsafe { simple.GetMute() }.ok()?.as_bool();

    Some(AudioSession {
        id: session_id,
        pid,
        app_path,
        display_name,
        volume,
        muted,
        channel: None,
    })
}

fn resolve_identity(pid: u32, display: &str) -> (String, String) {
    let path = process_path(pid);
    let cleaned_display = clean_display_name(display);
    let display_name = if !cleaned_display.is_empty() {
        cleaned_display
    } else if let Some(p) = &path {
        p.file_name().map_or_else(
            || format!("PID {pid}"),
            |n| clean_display_name(&n.to_string_lossy()),
        )
    } else if pid == 0 {
        "System Sounds".to_owned()
    } else {
        format!("PID {pid}")
    };
    let app_path = path.map_or_else(String::new, |p| p.to_string_lossy().into_owned());
    (app_path, display_name)
}

fn process_path(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    let handle: HANDLE =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;

    let mut capacity = usize::try_from(MAX_PATH).unwrap_or(260);
    let max_capacity = 32_768usize;
    let mut found = None;

    while capacity <= max_capacity {
        let mut buf = vec![0u16; capacity];
        let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let result = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &raw mut len,
            )
        };
        if result.is_ok() && len > 0 {
            buf.truncate(len as usize);
            found = Some(PathBuf::from(OsString::from_wide(&buf)));
            break;
        }
        if let Err(err) = result
            && err.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult()
        {
            capacity = capacity.saturating_mul(2);
            continue;
        }
        break;
    }

    let _ = unsafe { CloseHandle(handle) };
    found
}

fn enumerate_render_managers(enumerator: &IMMDeviceEnumerator) -> Vec<IAudioSessionManager2> {
    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) })
    else {
        return Vec::new();
    };
    let Ok(count) = (unsafe { collection.GetCount() }) else {
        return Vec::new();
    };
    let mut managers = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    for i in 0..count {
        let Ok(device) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        if let Ok(manager) = unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) } {
            managers.push(manager);
        }
    }
    managers
}

fn activate_all_render_managers(
    enumerator: &IMMDeviceEnumerator,
    tx: &SyncSender<SessionEvent>,
) -> Result<(Vec<IAudioSessionManager2>, Vec<SessionNotificationHandle>), AudioError> {
    let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .map_err(|e| AudioError::Backend(format!("EnumAudioEndpoints(eRender): {e}")))?;
    let count = unsafe { collection.GetCount() }
        .map_err(|e| AudioError::Backend(format!("GetCount(render endpoints): {e}")))?;

    let mut managers = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    let mut notifications = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    for i in 0..count {
        let Ok(device) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let manager: IAudioSessionManager2 = match unsafe { device.Activate(CLSCTX_ALL, None) } {
            Ok(m) => m,
            Err(e) => {
                warn!(error = %e, index = i, "failed to activate IAudioSessionManager2");
                continue;
            }
        };
        let callback: IAudioSessionNotification =
            SessionNotificationCallback { tx: tx.clone() }.into();
        if let Err(e) = unsafe { manager.RegisterSessionNotification(&callback) } {
            warn!(error = %e, index = i, "failed to register session notification on endpoint");
            continue;
        }
        notifications.push(SessionNotificationHandle {
            manager: manager.clone(),
            callback,
        });
        managers.push(manager);
    }

    if managers.is_empty() {
        return Err(AudioError::Backend(
            "no active render endpoints available for WASAPI session management".to_owned(),
        ));
    }
    Ok((managers, notifications))
}

fn list_endpoints(
    enumerator: &IMMDeviceEnumerator,
    flow: EDataFlow,
    default_role: ERole,
) -> Result<Vec<AudioDevice>, AudioError> {
    let default_device = unsafe { enumerator.GetDefaultAudioEndpoint(flow, default_role) }
        .map_err(|e| AudioError::Backend(format!("GetDefaultAudioEndpoint: {e}")))?;
    let default_id = pwstr_to_string_and_free(
        unsafe { default_device.GetId() }
            .map_err(|e| AudioError::Backend(format!("GetId(default device): {e}")))?,
    );

    let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }
        .map_err(|e| AudioError::Backend(format!("EnumAudioEndpoints: {e}")))?;

    let count = unsafe { collection.GetCount() }
        .map_err(|e| AudioError::Backend(format!("GetCount(devices): {e}")))?;

    let mut devices = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    for i in 0..count {
        let Ok(device) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let Ok(id_raw) = (unsafe { device.GetId() }) else {
            continue;
        };
        let id = pwstr_to_string_and_free(id_raw);
        let name = unsafe { device.OpenPropertyStore(STGM_READ) }
            .ok()
            .and_then(|store| unsafe { store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) }.ok())
            .map(|prop| {
                let s = unsafe { prop.Anonymous.Anonymous.Anonymous.pwszVal.to_string() }
                    .unwrap_or_default();
                drop(prop);
                s
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
        let is_default = id == default_id;
        devices.push(AudioDevice {
            id,
            name,
            is_default,
        });
    }
    Ok(devices)
}

fn device_name_matches(actual: &str, expected: &str) -> bool {
    actual
        .to_ascii_lowercase()
        .contains(&expected.to_ascii_lowercase())
}

fn find_device_by_name<'a>(devices: &'a [AudioDevice], expected: &str) -> Option<&'a AudioDevice> {
    devices
        .iter()
        .find(|d| device_name_matches(&d.name, expected))
}

fn verify_default_all_roles(
    enumerator: &IMMDeviceEnumerator,
    flow: EDataFlow,
    expected_id: &str,
    label: &str,
) -> Result<(), AudioError> {
    for role in ALL_ROLES {
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }.map_err(|e| {
            AudioError::Backend(format!(
                "failed to verify default endpoint for '{label}' (role={}): {e}",
                role.0
            ))
        })?;
        let actual_id = pwstr_to_string_and_free(unsafe { device.GetId() }.map_err(|e| {
            AudioError::Backend(format!(
                "failed to read verified default endpoint id for '{label}' (role={}): {e}",
                role.0
            ))
        })?);
        if actual_id != expected_id {
            return Err(AudioError::Backend(format!(
                "default endpoint for '{label}' (role={}) did not switch (expected '{expected_id}', got '{actual_id}')",
                role.0
            )));
        }
    }
    Ok(())
}

pub fn pwstr_to_string_and_free(ptr: PWSTR) -> String {
    if ptr.0.is_null() {
        return String::new();
    }
    let text = unsafe { ptr.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
    text
}

fn pwstr_to_string_lossy(value: windows::core::Result<PWSTR>) -> String {
    value.map_or_else(|_| String::new(), pwstr_to_string_and_free)
}

fn emit_event(tx: &SyncSender<SessionEvent>, event: SessionEvent) {
    // Non-blocking bounded send: if the consumer is stalled, drop excess events
    // instead of blocking the audio engine or exhausting memory.
    let _ = tx.try_send(event);
}

#[implement(IAudioSessionNotification)]
struct SessionNotificationCallback {
    tx: SyncSender<SessionEvent>,
}

impl IAudioSessionNotification_Impl for SessionNotificationCallback_Impl {
    fn OnSessionCreated(
        &self,
        _new_session: Ref<'_, IAudioSessionControl>,
    ) -> windows::core::Result<()> {
        // Core Audio prohibits calling methods on the supplied session control
        // inside OnSessionCreated. Emit a lightweight signal so the caller
        // refreshes and registers sessions outside the audio-engine callback.
        emit_event(&self.tx, SessionEvent::Created);
        Ok(())
    }
}

#[implement(IAudioSessionEvents)]
struct SessionEventsCallback {
    tx: SyncSender<SessionEvent>,
    session_id: String,
    pid: u32,
    removed_emitted: Arc<AtomicBool>,
}

impl SessionEventsCallback {
    fn emit_removed_once(&self) {
        if !self.removed_emitted.swap(true, Ordering::AcqRel) {
            emit_event(
                &self.tx,
                SessionEvent::Removed {
                    session_id: self.session_id.clone(),
                    pid: self.pid,
                },
            );
        }
    }
}

impl IAudioSessionEvents_Impl for SessionEventsCallback_Impl {
    fn OnDisplayNameChanged(
        &self,
        _new_display_name: &PCWSTR,
        _event_context: *const GUID,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnIconPathChanged(
        &self,
        _new_icon_path: &PCWSTR,
        _event_context: *const GUID,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnSimpleVolumeChanged(
        &self,
        new_volume: f32,
        new_mute: BOOL,
        _event_context: *const GUID,
    ) -> windows::core::Result<()> {
        emit_event(
            &self.tx,
            SessionEvent::VolumeChanged {
                session_id: self.session_id.clone(),
                volume: new_volume,
                muted: new_mute.as_bool(),
            },
        );
        Ok(())
    }

    fn OnChannelVolumeChanged(
        &self,
        _channel_count: u32,
        _new_channel_volume_array: *const f32,
        _changed_channel: u32,
        _event_context: *const GUID,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnGroupingParamChanged(
        &self,
        _new_grouping_param: *const GUID,
        _event_context: *const GUID,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnStateChanged(&self, new_state: AudioSessionState) -> windows::core::Result<()> {
        if new_state == AudioSessionStateExpired {
            self.emit_removed_once();
        }
        Ok(())
    }

    fn OnSessionDisconnected(
        &self,
        _disconnect_reason: AudioSessionDisconnectReason,
    ) -> windows::core::Result<()> {
        self.emit_removed_once();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WasapiThread;
    use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;

    #[test]
    fn matches_virtual_endpoint_names_case_insensitively() {
        let devices = vec![
            AudioDevice {
                id: "1".to_owned(),
                name: "Speakers (Realtek)".to_owned(),
                is_default: true,
            },
            AudioDevice {
                id: "2".to_owned(),
                name: "rustmix - game (VB-Audio)".to_owned(),
                is_default: false,
            },
        ];
        let found = find_device_by_name(&devices, VIRTUAL_GAME_DEVICE_NAME);
        assert_eq!(found.map(|d| d.id.as_str()), Some("2"));
        assert!(find_device_by_name(&devices, VIRTUAL_MIC_DEVICE_NAME).is_none());

        let status = DefaultEndpointStatus {
            playback_is_rustmix_game: true,
            capture_is_rustmix_mic: false,
            ..DefaultEndpointStatus::default()
        };
        assert!(!status.all_configured());
    }

    #[test]
    fn wasapi_thread_works_from_sta_thread() {
        let handle = std::thread::spawn(|| {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            assert!(hr.is_ok(), "failed to init STA on test thread: {hr:?}");

            // Direct construction on an STA thread must fail with a clear MTA error.
            let Err(direct_err) = WasapiBackend::new() else {
                panic!("WasapiBackend::new() must reject STA threads");
            };
            assert!(
                direct_err.to_string().contains("non-MTA"),
                "unexpected direct error: {direct_err}"
            );

            // Dedicated MTA worker thread must bypass the caller's STA apartment.
            match WasapiThread::spawn() {
                Ok(worker) => {
                    let _ = worker.snapshot();
                    let _ = worker.drain_events();
                }
                Err(err) => {
                    // Headless CI runners may have no active default audio endpoint,
                    // which is acceptable as long as it is not a COM apartment error.
                    assert!(
                        !err.to_string().contains("non-MTA")
                            && !err.to_string().contains("CoInitializeEx"),
                        "unexpected COM apartment error on worker thread: {err}"
                    );
                }
            }

            unsafe { CoUninitialize() };
        });

        handle.join().expect("STA test thread panicked");
    }
}
