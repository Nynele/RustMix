//! Dedicated MTA worker thread wrapping [`WasapiBackend`].
//!
//! UI frameworks such as `egui`/`winit` commonly initialize COM on the main
//! thread as STA (`COINIT_APARTMENTTHREADED`), where creating `WasapiBackend`
//! directly fails with `RPC_E_CHANGED_MODE`.
//!
//! [`WasapiThread`] spawns a dedicated `"rustmix-audio"` thread that owns its
//! own MTA COM apartment and communicates with callers through channels, so the
//! UI thread never initializes COM or touches raw audio interfaces.

use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

use rustmix_core::ChannelId;

use crate::{
    AudioBackend, AudioCaptureStream, AudioDevice, AudioError, AudioRenderStream, AudioSession,
    AudioSnapshot, DefaultEndpointStatus, SessionEvent, SessionPeak, WasapiBackend,
};

enum WorkerCommand {
    Snapshot(Sender<Result<AudioSnapshot, AudioError>>),
    CheckRustMixDefaults(Sender<Result<DefaultEndpointStatus, AudioError>>),
    SetRustMixDefaults(Sender<Result<DefaultEndpointStatus, AudioError>>),
    SetDefaultEndpoint {
        device_id: String,
        reply: Sender<Result<(), AudioError>>,
    },
    RouteAppToChannel {
        pid: u32,
        channel: ChannelId,
        reply: Sender<Result<String, AudioError>>,
    },
    ListDevices(Sender<Result<Vec<AudioDevice>, AudioError>>),
    ListCaptureDevices(Sender<Result<Vec<AudioDevice>, AudioError>>),
    ListSessions(Sender<Result<Vec<AudioSession>, AudioError>>),
    ListSessionPeaks(Sender<Result<Vec<SessionPeak>, AudioError>>),
    SetSessionVolume {
        session_id: String,
        volume: f32,
        reply: Sender<Result<(), AudioError>>,
    },
    SetSessionMute {
        session_id: String,
        muted: bool,
        reply: Sender<Result<(), AudioError>>,
    },
    DrainEvents(Sender<Vec<SessionEvent>>),
    SyncSessionNotifications(Sender<Result<(), AudioError>>),
    Shutdown,
}

/// Thread-safe handle to a [`WasapiBackend`] running on a dedicated MTA thread.
///
/// Safe to construct from an STA UI thread and safe to move across threads
/// (`Send`). All COM initialization, calls, notifications, and teardown happen
/// exclusively on the worker thread.
pub struct WasapiThread {
    tx: Sender<WorkerCommand>,
    join: Option<JoinHandle<()>>,
}

impl WasapiThread {
    /// Spawns a dedicated `"rustmix-audio"` MTA thread and initializes
    /// [`WasapiBackend`] on it.
    pub fn spawn() -> Result<Self, AudioError> {
        let (init_tx, init_rx) = mpsc::channel::<Result<(), AudioError>>();
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();

        let join = thread::Builder::new()
            .name("rustmix-audio".to_owned())
            .spawn(move || {
                let mut backend = match WasapiBackend::new() {
                    Ok(backend) => {
                        let _ = init_tx.send(Ok(()));
                        backend
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };

                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        WorkerCommand::Snapshot(reply) => {
                            let snapshot = (|| {
                                Ok(AudioSnapshot {
                                    devices: backend.list_devices()?,
                                    sessions: backend.list_sessions()?,
                                })
                            })();
                            let _ = reply.send(snapshot);
                        }
                        WorkerCommand::CheckRustMixDefaults(reply) => {
                            let _ = reply.send(check_defaults(&backend));
                        }
                        WorkerCommand::SetRustMixDefaults(reply) => {
                            let _ = reply.send(set_defaults(&backend));
                        }
                        WorkerCommand::SetDefaultEndpoint { device_id, reply } => {
                            let _ = reply.send(set_default_endpoint(&backend, &device_id));
                        }
                        WorkerCommand::RouteAppToChannel {
                            pid,
                            channel,
                            reply,
                        } => {
                            let _ = reply.send(route_app_to_channel(&backend, pid, channel));
                        }
                        WorkerCommand::ListDevices(reply) => {
                            let _ = reply.send(backend.list_devices());
                        }
                        WorkerCommand::ListCaptureDevices(reply) => {
                            let _ = reply.send(backend.list_capture_devices());
                        }
                        WorkerCommand::ListSessions(reply) => {
                            let _ = reply.send(backend.list_sessions());
                        }
                        WorkerCommand::ListSessionPeaks(reply) => {
                            let _ = reply.send(list_session_peaks(&backend));
                        }
                        WorkerCommand::SetSessionVolume {
                            session_id,
                            volume,
                            reply,
                        } => {
                            let _ = reply.send(backend.set_session_volume(&session_id, volume));
                        }
                        WorkerCommand::SetSessionMute {
                            session_id,
                            muted,
                            reply,
                        } => {
                            let _ = reply.send(backend.set_session_mute(&session_id, muted));
                        }
                        WorkerCommand::DrainEvents(reply) => {
                            let _ = reply.send(backend.drain_events());
                        }
                        WorkerCommand::SyncSessionNotifications(reply) => {
                            let _ = reply.send(sync_notifications(&mut backend));
                        }
                        WorkerCommand::Shutdown => break,
                    }
                }
                // `backend` drops here on the MTA thread, releasing callbacks and
                // interfaces before `ComGuard` calls `CoUninitialize`.
            })
            .map_err(|e| AudioError::Backend(format!("failed to spawn audio thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                tx: cmd_tx,
                join: Some(join),
            }),
            Ok(Err(err)) => {
                let _ = join.join();
                Err(err)
            }
            Err(_) => {
                let _ = join.join();
                Err(AudioError::Backend(
                    "audio worker thread exited before initialization completed".to_owned(),
                ))
            }
        }
    }

    /// Captures a combined snapshot of active devices and sessions in a single
    /// round-trip on the MTA worker thread.
    pub fn snapshot(&self) -> Result<AudioSnapshot, AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::Snapshot(reply_tx))?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    /// Reads live instantaneous peak levels (`0.0..=1.0`) for all active non-system
    /// render sessions across all active endpoints (including virtual `RustMix - *`
    /// devices). Pair with [`crate::map_session_peaks_to_channels`] so channel meters
    /// follow app drag-and-drop assignments instantaneously.
    pub fn list_session_peaks(&self) -> Result<Vec<SessionPeak>, AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::ListSessionPeaks(reply_tx))?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    /// Reroutes `pid` to the virtual endpoint for `channel` (`RustMix - Game`,
    /// `Chat`, `Media`, `Aux`, or `Mic`) across all three roles so the app's
    /// real rendering endpoint matches its assigned mixer channel.
    pub fn route_app_to_channel(&self, pid: u32, channel: ChannelId) -> Result<String, AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::RouteAppToChannel {
            pid,
            channel,
            reply: reply_tx,
        })?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    /// Opens a dedicated MTA shared-mode microphone capture stream yielding
    /// interleaved `f32` PCM (`None` selects the default capture endpoint).
    pub fn open_capture_stream(
        &self,
        device_id: Option<&str>,
    ) -> Result<AudioCaptureStream, AudioError> {
        AudioCaptureStream::open(device_id)
    }

    /// Opens a dedicated MTA shared-mode render stream writing interleaved `f32`
    /// PCM to a physical playback endpoint (`None` selects the default render endpoint).
    pub fn open_render_stream(
        &self,
        device_id: Option<&str>,
    ) -> Result<AudioRenderStream, AudioError> {
        AudioRenderStream::open(device_id)
    }

    /// Checks whether Windows default playback (`RustMix - Game`) and recording
    /// (`RustMix - Mic`) endpoints are configured across `eConsole`, `eMultimedia`,
    /// and `eCommunications`.
    pub fn check_rustmix_defaults(&self) -> Result<DefaultEndpointStatus, AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::CheckRustMixDefaults(reply_tx))?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    /// Sets `RustMix - Game` (playback) and `RustMix - Mic` (recording) as
    /// Windows defaults across all three roles and verifies they actually switched.
    /// Designed for the UI setup banner click.
    pub fn set_rustmix_defaults(&self) -> Result<DefaultEndpointStatus, AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::SetRustMixDefaults(reply_tx))?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    /// Sets a specific `device_id` as the Windows default endpoint across all
    /// three roles (`eConsole`, `eMultimedia`, `eCommunications`).
    pub fn set_default_endpoint(&self, device_id: &str) -> Result<(), AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::SetDefaultEndpoint {
            device_id: device_id.to_owned(),
            reply: reply_tx,
        })?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    /// Opens a dedicated MTA shared-mode render stream guaranteed NOT to target
    /// a `RustMix` / `SteelSeries Sonar` / virtual loopback endpoint.
    pub fn open_physical_render_stream(
        &self,
        preferred_device_id: Option<&str>,
    ) -> Result<AudioRenderStream, AudioError> {
        AudioRenderStream::open_physical(preferred_device_id)
    }

    /// Refreshes and registers per-session notifications on the MTA thread.
    /// Call after receiving [`SessionEvent::Created`] from [`AudioBackend::drain_events`].
    pub fn sync_session_notifications(&self) -> Result<(), AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::SyncSessionNotifications(reply_tx))?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    fn send(&self, cmd: WorkerCommand) -> Result<(), AudioError> {
        self.tx.send(cmd).map_err(|_| worker_stopped())
    }
}

impl AudioBackend for WasapiThread {
    fn list_devices(&self) -> Result<Vec<AudioDevice>, AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::ListDevices(reply_tx))?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    fn list_capture_devices(&self) -> Result<Vec<AudioDevice>, AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::ListCaptureDevices(reply_tx))?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    fn list_sessions(&self) -> Result<Vec<AudioSession>, AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::ListSessions(reply_tx))?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    fn set_session_volume(&self, session_id: &str, volume: f32) -> Result<(), AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::SetSessionVolume {
            session_id: session_id.to_owned(),
            volume,
            reply: reply_tx,
        })?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    fn set_session_mute(&self, session_id: &str, muted: bool) -> Result<(), AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::SetSessionMute {
            session_id: session_id.to_owned(),
            muted,
            reply: reply_tx,
        })?;
        reply_rx.recv().map_err(|_| worker_stopped())?
    }

    fn drain_events(&self) -> Vec<SessionEvent> {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self.send(WorkerCommand::DrainEvents(reply_tx)).is_err() {
            return Vec::new();
        }
        reply_rx.recv().unwrap_or_default()
    }
}

impl Drop for WasapiThread {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn worker_stopped() -> AudioError {
    AudioError::Backend("audio worker thread stopped unexpectedly".to_owned())
}

#[cfg(windows)]
fn sync_notifications(backend: &mut WasapiBackend) -> Result<(), AudioError> {
    backend.sync_session_notifications()
}

#[cfg(not(windows))]
const fn sync_notifications(_backend: &mut WasapiBackend) -> Result<(), AudioError> {
    Err(AudioError::Unimplemented)
}

#[cfg(windows)]
fn check_defaults(backend: &WasapiBackend) -> Result<DefaultEndpointStatus, AudioError> {
    backend.check_rustmix_defaults()
}

#[cfg(not(windows))]
const fn check_defaults(_backend: &WasapiBackend) -> Result<DefaultEndpointStatus, AudioError> {
    Err(AudioError::Unimplemented)
}

#[cfg(windows)]
fn set_defaults(backend: &WasapiBackend) -> Result<DefaultEndpointStatus, AudioError> {
    backend.set_rustmix_defaults()
}

#[cfg(not(windows))]
const fn set_defaults(_backend: &WasapiBackend) -> Result<DefaultEndpointStatus, AudioError> {
    Err(AudioError::Unimplemented)
}

#[cfg(windows)]
fn set_default_endpoint(backend: &WasapiBackend, device_id: &str) -> Result<(), AudioError> {
    backend.set_default_endpoint(device_id)
}

#[cfg(not(windows))]
const fn set_default_endpoint(
    _backend: &WasapiBackend,
    _device_id: &str,
) -> Result<(), AudioError> {
    Err(AudioError::Unimplemented)
}

#[cfg(windows)]
fn list_session_peaks(backend: &WasapiBackend) -> Result<Vec<SessionPeak>, AudioError> {
    backend.list_session_peaks()
}

#[cfg(not(windows))]
const fn list_session_peaks(_backend: &WasapiBackend) -> Result<Vec<SessionPeak>, AudioError> {
    Err(AudioError::Unimplemented)
}

#[cfg(windows)]
fn route_app_to_channel(
    backend: &WasapiBackend,
    pid: u32,
    channel: ChannelId,
) -> Result<String, AudioError> {
    backend.route_app_to_channel(pid, channel)
}

#[cfg(not(windows))]
const fn route_app_to_channel(
    _backend: &WasapiBackend,
    _pid: u32,
    _channel: ChannelId,
) -> Result<String, AudioError> {
    Err(AudioError::Unimplemented)
}
