//! Dedicated MTA background thread owning `WasapiBackend`.
//!
//! `eframe`/`winit` initializes COM as STA on the UI thread, while `WasapiBackend`
//! requires an MTA apartment. Running all `rustmix-audio` work on this worker
//! thread keeps COM off the UI thread and prevents stalls during enumeration.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rustmix_audio::{AudioBackend, AudioDevice, AudioSession, SessionEvent, WasapiBackend};

/// Commands sent from the UI thread to the audio worker.
#[derive(Debug)]
pub enum AudioCommand {
    Refresh,
    SetSessionVolume { session_id: String, volume: f32 },
    SetSessionMute { session_id: String, muted: bool },
    Shutdown,
}

/// Non-blocking updates sent from the audio worker back to the UI thread.
#[derive(Debug)]
pub enum AudioUpdate {
    Snapshot {
        devices: Vec<AudioDevice>,
        sessions: Vec<AudioSession>,
        status: String,
    },
    Unavailable {
        reason: String,
    },
    Error(String),
    SessionRemoved {
        session_id: String,
    },
    SessionVolumeChanged {
        session_id: String,
        volume: f32,
        muted: bool,
    },
}

/// Handle to the dedicated audio worker thread.
pub struct AudioWorker {
    cmd_tx: Sender<AudioCommand>,
    update_rx: Receiver<AudioUpdate>,
    join_handle: Option<JoinHandle<()>>,
}

impl AudioWorker {
    /// Spawns the dedicated `rustmix-audio` thread and begins WASAPI initialization.
    pub fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();

        let join_handle = thread::Builder::new()
            .name("rustmix-audio".to_string())
            .spawn(move || run_worker(&cmd_rx, &update_tx))
            .ok();

        Self {
            cmd_tx,
            update_rx,
            join_handle,
        }
    }

    pub fn send(&self, cmd: AudioCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn drain_updates(&self) -> Vec<AudioUpdate> {
        let mut updates = Vec::new();
        while let Ok(update) = self.update_rx.try_recv() {
            updates.push(update);
        }
        updates
    }
}

impl Drop for AudioWorker {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(AudioCommand::Shutdown);
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

fn run_worker(cmd_rx: &Receiver<AudioCommand>, update_tx: &Sender<AudioUpdate>) {
    let backend = match WasapiBackend::new() {
        Ok(b) => b,
        Err(err) => {
            let _ = update_tx.send(AudioUpdate::Unavailable {
                reason: format!("Audio unavailable: {err}"),
            });
            // Keep consuming commands until shutdown so the UI sender stays valid.
            while let Ok(cmd) = cmd_rx.recv() {
                if matches!(cmd, AudioCommand::Shutdown) {
                    break;
                }
            }
            return;
        }
    };

    send_snapshot(&backend, update_tx);

    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(AudioCommand::Refresh) => send_snapshot(&backend, update_tx),
            Ok(AudioCommand::SetSessionVolume { session_id, volume }) => {
                if let Err(err) = backend.set_session_volume(&session_id, volume) {
                    let _ =
                        update_tx.send(AudioUpdate::Error(format!("Volume update failed: {err}")));
                }
            }
            Ok(AudioCommand::SetSessionMute { session_id, muted }) => {
                if let Err(err) = backend.set_session_mute(&session_id, muted) {
                    let _ =
                        update_tx.send(AudioUpdate::Error(format!("Mute update failed: {err}")));
                }
            }
            Ok(AudioCommand::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }

        let events = backend.drain_events();
        let mut needs_snapshot = false;
        for event in events {
            match event {
                SessionEvent::Created => needs_snapshot = true,
                SessionEvent::Removed { session_id, .. } => {
                    let _ = update_tx.send(AudioUpdate::SessionRemoved { session_id });
                }
                SessionEvent::VolumeChanged {
                    session_id,
                    volume,
                    muted,
                } => {
                    let _ = update_tx.send(AudioUpdate::SessionVolumeChanged {
                        session_id,
                        volume,
                        muted,
                    });
                }
            }
        }
        if needs_snapshot {
            send_snapshot(&backend, update_tx);
        }
    }
}

fn send_snapshot(backend: &WasapiBackend, update_tx: &Sender<AudioUpdate>) {
    let devices = match backend.list_devices() {
        Ok(list) => list,
        Err(err) => {
            let _ = update_tx.send(AudioUpdate::Error(format!("Device scan failed: {err}")));
            Vec::new()
        }
    };

    let sessions = match backend.list_sessions() {
        Ok(list) => list,
        Err(err) => {
            let _ = update_tx.send(AudioUpdate::Error(format!("Session scan failed: {err}")));
            Vec::new()
        }
    };

    let count = sessions.len();
    let status = format!(
        "WASAPI live · {count} session{}",
        if count == 1 { "" } else { "s" }
    );

    let _ = update_tx.send(AudioUpdate::Snapshot {
        devices,
        sessions,
        status,
    });
}
