use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use tracing::debug;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Foundation::{CloseHandle, HANDLE, MAX_PATH};
use windows::Win32::Media::Audio::{
    AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateExpired, DEVICE_STATE_ACTIVE,
    IAudioSessionControl, IAudioSessionControl2, IAudioSessionEnumerator, IAudioSessionEvents,
    IAudioSessionEvents_Impl, IAudioSessionManager2, IAudioSessionNotification,
    IAudioSessionNotification_Impl, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{BOOL, GUID, Interface, PCWSTR, PWSTR, Ref, implement};

/// `PKEY_Device_FriendlyName` (`{a45c254e-df1c-4efd-8020-67d146a850e0}`, 14).
/// Defined directly to avoid pulling in the `Win32_Devices_FunctionDiscovery` feature.
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c_254e_df1c_4efd_8020_67d1_46a8_50e0),
    pid: 14,
};

use crate::{AudioBackend, AudioDevice, AudioError, AudioSession, SessionEvent};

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
/// - COM is initialized as MTA only when this thread has not already initialized COM.
/// - Live session creation, state expiration, disconnection, and volume/mute changes
///   are forwarded over an `mpsc` channel and read via [`WasapiBackend::drain_events`].
pub struct WasapiBackend {
    enumerator: IMMDeviceEnumerator,
    manager: IAudioSessionManager2,
    _session_notification: SessionNotificationHandle,
    existing_session_events: Mutex<Vec<SessionEventsHandle>>,
    event_rx: Receiver<SessionEvent>,
    com_initialized: bool,
}

impl WasapiBackend {
    pub fn new() -> Result<Self, AudioError> {
        // RPC_E_CHANGED_MODE (0x80010106) means COM is already initialized on this thread
        // in another apartment mode; usable without calling CoUninitialize on Drop.
        const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32.cast_signed();

        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let com_initialized = if hr.is_ok() {
            true
        } else if hr.0 == RPC_E_CHANGED_MODE {
            false
        } else {
            return Err(AudioError::Backend(format!(
                "CoInitializeEx failed: {hr:?}"
            )));
        };

        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|e| {
                if com_initialized {
                    unsafe { CoUninitialize() };
                }
                AudioError::Backend(format!("CoCreateInstance(MMDeviceEnumerator): {e}"))
            })?;

        let device =
            unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }.map_err(|e| {
                if com_initialized {
                    unsafe { CoUninitialize() };
                }
                AudioError::Backend(format!("GetDefaultAudioEndpoint: {e}"))
            })?;

        let manager: IAudioSessionManager2 =
            unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|e| {
                if com_initialized {
                    unsafe { CoUninitialize() };
                }
                AudioError::Backend(format!("Activate(IAudioSessionManager2): {e}"))
            })?;

        let (tx, rx) = mpsc::channel::<SessionEvent>();
        let tx = Arc::new(Mutex::new(tx));

        let callback: IAudioSessionNotification = SessionNotificationCallback {
            tx: Arc::clone(&tx),
        }
        .into();

        if let Err(e) = unsafe { manager.RegisterSessionNotification(&callback) } {
            if com_initialized {
                unsafe { CoUninitialize() };
            }
            return Err(AudioError::Backend(format!(
                "RegisterSessionNotification: {e}"
            )));
        }

        // Register volume/state notifications for sessions that already exist.
        let existing_events = register_existing_sessions(&manager, &tx);

        let notification_handle = SessionNotificationHandle {
            manager: manager.clone(),
            callback,
        };

        Ok(Self {
            enumerator,
            manager,
            _session_notification: notification_handle,
            existing_session_events: Mutex::new(existing_events),
            event_rx: rx,
            com_initialized,
        })
    }

    /// Non-blocking drain of live session events emitted by WASAPI callbacks.
    pub fn drain_events(&self) -> Vec<SessionEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    fn session_enumerator(&self) -> Result<IAudioSessionEnumerator, AudioError> {
        unsafe { self.manager.GetSessionEnumerator() }
            .map_err(|e| AudioError::Backend(format!("GetSessionEnumerator: {e}")))
    }

    fn with_session<T>(
        &self,
        session_id: &str,
        f: impl FnOnce(&IAudioSessionControl2, &ISimpleAudioVolume) -> Result<T, AudioError>,
    ) -> Result<T, AudioError> {
        let enumerator = self.session_enumerator()?;
        let count = unsafe { enumerator.GetCount() }
            .map_err(|e| AudioError::Backend(format!("GetCount: {e}")))?;

        for i in 0..count {
            let control: IAudioSessionControl = unsafe { enumerator.GetSession(i) }
                .map_err(|e| AudioError::Backend(format!("GetSession({i}): {e}")))?;
            let control2: IAudioSessionControl2 = control
                .cast()
                .map_err(|e| AudioError::Backend(format!("cast IAudioSessionControl2: {e}")))?;
            let id = pwstr_to_string_lossy(unsafe { control2.GetSessionIdentifier() });
            if id == session_id {
                let volume: ISimpleAudioVolume = control
                    .cast()
                    .map_err(|e| AudioError::Backend(format!("cast ISimpleAudioVolume: {e}")))?;
                return f(&control2, &volume);
            }
        }
        Err(AudioError::NotFound(session_id.to_owned()))
    }
}

impl Drop for WasapiBackend {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.existing_session_events.lock() {
            guard.clear();
        }
        if self.com_initialized {
            unsafe { CoUninitialize() };
        }
    }
}

impl AudioBackend for WasapiBackend {
    fn list_devices(&self) -> Result<Vec<AudioDevice>, AudioError> {
        let default_id = unsafe {
            self.enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
        }
        .ok()
        .and_then(|d| unsafe { d.GetId() }.ok())
        .map(pwstr_to_string_and_free);

        let collection = unsafe {
            self.enumerator
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
        }
        .map_err(|e| AudioError::Backend(format!("EnumAudioEndpoints: {e}")))?;

        let count = unsafe { collection.GetCount() }
            .map_err(|e| AudioError::Backend(format!("GetCount(devices): {e}")))?;

        let mut devices = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(device) = (unsafe { collection.Item(i) }) else {
                continue;
            };
            let id = pwstr_to_string_lossy(unsafe { device.GetId() });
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
            let is_default = default_id.as_deref() == Some(id.as_str());
            devices.push(AudioDevice {
                id,
                name,
                is_default,
            });
        }
        Ok(devices)
    }

    fn list_sessions(&self) -> Result<Vec<AudioSession>, AudioError> {
        let enumerator = self.session_enumerator()?;
        let count = unsafe { enumerator.GetCount() }
            .map_err(|e| AudioError::Backend(format!("GetCount: {e}")))?;
        let mut out = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
        for i in 0..count {
            let Ok(control) = (unsafe { enumerator.GetSession(i) }) else {
                continue;
            };
            if let Some(session) = read_session(&control) {
                out.push(session);
            }
        }
        Ok(out)
    }

    fn set_session_volume(&self, session_id: &str, volume: f32) -> Result<(), AudioError> {
        let volume = volume.clamp(0.0, 1.0);
        self.with_session(session_id, |_control, simple| {
            unsafe { simple.SetMasterVolume(volume, std::ptr::null()) }
                .map_err(|e| AudioError::Backend(format!("SetMasterVolume: {e}")))
        })
    }

    fn set_session_mute(&self, session_id: &str, muted: bool) -> Result<(), AudioError> {
        self.with_session(session_id, |_control, simple| {
            unsafe { simple.SetMute(muted, std::ptr::null()) }
                .map_err(|e| AudioError::Backend(format!("SetMute: {e}")))
        })
    }
}

fn register_existing_sessions(
    manager: &IAudioSessionManager2,
    tx: &Arc<Mutex<Sender<SessionEvent>>>,
) -> Vec<SessionEventsHandle> {
    let mut handles = Vec::new();
    let Ok(enumerator) = (unsafe { manager.GetSessionEnumerator() }) else {
        return handles;
    };
    let Ok(count) = (unsafe { enumerator.GetCount() }) else {
        return handles;
    };

    for i in 0..count {
        let Ok(control) = (unsafe { enumerator.GetSession(i) }) else {
            continue;
        };
        let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
            continue;
        };
        let session_id = pwstr_to_string_lossy(unsafe { control2.GetSessionIdentifier() });
        let events: IAudioSessionEvents = SessionEventsCallback {
            tx: Arc::clone(tx),
            session_id,
        }
        .into();

        if unsafe { control.RegisterAudioSessionNotification(&events) }.is_ok() {
            handles.push(SessionEventsHandle { control, events });
        }
    }
    handles
}

fn read_session(control: &IAudioSessionControl) -> Option<AudioSession> {
    let control2: IAudioSessionControl2 = control.cast().ok()?;
    let state = unsafe { control2.GetState() }.ok()?;
    if state == AudioSessionStateExpired {
        return None;
    }

    let pid = unsafe { control2.GetProcessId() }.unwrap_or(0);
    let display = pwstr_to_string_lossy(unsafe { control.GetDisplayName() });
    let session_id = pwstr_to_string_lossy(unsafe { control2.GetSessionIdentifier() });
    let (app_path, display_name) = resolve_identity(pid, &display, &session_id);

    let simple: ISimpleAudioVolume = control.cast().ok()?;
    let volume = unsafe { simple.GetMasterVolume() }.unwrap_or(1.0);
    let muted = unsafe { simple.GetMute() }.unwrap_or_default().as_bool();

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

fn resolve_identity(pid: u32, display: &str, session_id: &str) -> (String, String) {
    let path = process_path(pid);
    let display_name = if !display.is_empty() {
        display.to_owned()
    } else if let Some(p) = &path {
        p.file_name().map_or_else(
            || format!("PID {pid}"),
            |n| n.to_string_lossy().into_owned(),
        )
    } else if pid == 0 {
        "System Sounds".to_owned()
    } else {
        format!("PID {pid}")
    };
    let app_path = path.map_or_else(
        || session_id.to_owned(),
        |p| p.to_string_lossy().into_owned(),
    );
    (app_path, display_name)
}

fn process_path(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    let handle: HANDLE =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; MAX_PATH as usize];
    let mut len = u32::try_from(buf.len()).unwrap_or(MAX_PATH);
    let result = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &raw mut len,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    if result.is_err() || len == 0 {
        return None;
    }
    buf.truncate(len as usize);
    Some(PathBuf::from(OsString::from_wide(&buf)))
}

fn pwstr_to_string_and_free(ptr: PWSTR) -> String {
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

fn emit_event(tx: &Arc<Mutex<Sender<SessionEvent>>>, event: SessionEvent) {
    if let Ok(guard) = tx.lock() {
        let _ = guard.send(event);
    }
}

#[implement(IAudioSessionNotification)]
struct SessionNotificationCallback {
    tx: Arc<Mutex<Sender<SessionEvent>>>,
}

impl IAudioSessionNotification_Impl for SessionNotificationCallback_Impl {
    fn OnSessionCreated(
        &self,
        new_session: Ref<'_, IAudioSessionControl>,
    ) -> windows::core::Result<()> {
        let Some(control) = new_session.as_ref() else {
            return Ok(());
        };
        if let Ok(control2) = control.cast::<IAudioSessionControl2>() {
            let session_id = pwstr_to_string_lossy(unsafe { control2.GetSessionIdentifier() });
            let events: IAudioSessionEvents = SessionEventsCallback {
                tx: Arc::clone(&self.tx),
                session_id: session_id.clone(),
            }
            .into();
            // Best-effort registration for live volume/state changes on the new session.
            if let Err(e) = unsafe { control.RegisterAudioSessionNotification(&events) } {
                debug!(error = %e, session_id = %session_id, "failed to register session events");
            }

            let session = read_session(control).unwrap_or_else(|| AudioSession {
                id: session_id.clone(),
                pid: 0,
                app_path: session_id.clone(),
                display_name: session_id,
                volume: 1.0,
                muted: false,
                channel: None,
            });
            emit_event(&self.tx, SessionEvent::Added(session));
        }
        Ok(())
    }
}

#[implement(IAudioSessionEvents)]
struct SessionEventsCallback {
    tx: Arc<Mutex<Sender<SessionEvent>>>,
    session_id: String,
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
            emit_event(
                &self.tx,
                SessionEvent::Removed {
                    session_id: self.session_id.clone(),
                    pid: 0,
                },
            );
        }
        Ok(())
    }

    fn OnSessionDisconnected(
        &self,
        _disconnect_reason: AudioSessionDisconnectReason,
    ) -> windows::core::Result<()> {
        emit_event(
            &self.tx,
            SessionEvent::Removed {
                session_id: self.session_id.clone(),
                pid: 0,
            },
        );
        Ok(())
    }
}
