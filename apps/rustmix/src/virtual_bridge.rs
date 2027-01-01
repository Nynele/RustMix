//! Connects `rustmix-virtual` (`VirtualAudioHost`) to the single canonical
//! WASAPI streams from `rustmix-audio` (`AudioRenderStream`, `AudioCaptureStream`)
//! and the real DSP processors from `rustmix-dsp` (`ParametricEqProcessor`,
//! `SpatialProcessor`, `apply_volume_boost`, `SmartVolumeProcessor`, `MicDspChain`).
//!
//! Anti-loop guarantee: automatically skips both `RustMix - *` AND `SteelSeries Sonar`
//! virtual devices when choosing physical defaults, and supports live hot-swapping
//! when the user changes the `Master` output or `Mic` capture dropdown.

use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rustmix_audio::{AudioCaptureStream, AudioDevice, AudioRenderStream};
use rustmix_core::{ChannelEffects, ParametricEq};
use rustmix_dsp::{
    MicDspChain, MicDspConfig, MicMeters, MicTestRecorder, ParametricEqProcessor,
    SmartVolumeProcessor, SpatialProcessor, TestLoopbackState, apply_volume_boost,
};
use rustmix_virtual::{
    BridgeControlsState, ChannelDspHook, DEFAULT_SAMPLE_RATE, HostConfig, MicDspHook, PcmSink,
    PcmSource, RustMixChannel, VirtualAudioHost,
};

/// Number of peak samples kept in the live Mic waveform ring buffer.
pub const MIC_WAVEFORM_LEN: usize = 96;

/// Short synthesized test tone injected into a playback channel's live DSP path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelTestKind {
    Bass,
    Voice,
    Ping,
    Sweep,
}

#[derive(Debug, Clone, Copy)]
struct ActiveTestTone {
    channel_idx: usize,
    kind: ChannelTestKind,
    frame: u32,
    total_frames: u32,
}

/// Commands sent from the UI to the live Mic test recorder running in the audio bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MicTestCmd {
    #[default]
    None,
    StartRecord,
    StopRecord,
    StartPlayback,
    StopPlayback,
}

/// Append diagnostic lines to `%LOCALAPPDATA%\RustMix\logs\rustmix-winui.log`
/// so bridge open/fail/recovery events are visible even in `windows_subsystem = "windows"` builds.
fn bridge_log(msg: &str) {
    if std::env::var_os("RUSTMIX_QUIET_STDERR").is_none() {
        eprintln!("{msg}");
    }
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA"));
    let Some(base) = base else {
        return;
    };
    let dir = std::path::PathBuf::from(base).join("RustMix").join("logs");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("rustmix-winui.log"))
    {
        use std::io::Write;
        let _ = writeln!(file, "{msg}");
    }
}

/// Returns `true` if `name` looks like a virtual audio endpoint (`RustMix` or `SteelSeries Sonar`).
pub fn is_virtual_device(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("rustmix - ") || lower.contains("steelseries sonar")
}

/// Pick a real physical playback device from `devices`, never returning a virtual endpoint.
///
/// Prefers explicit `preferred_id` if physical, then non-virtual default, then physical
/// `Headphones`/`Speakers`, then the first active physical endpoint.
pub fn pick_physical_output(
    devices: &[AudioDevice],
    preferred_id: Option<&str>,
) -> Option<(String, String)> {
    if let Some(id) = preferred_id
        && let Some(dev) = devices
            .iter()
            .find(|d| d.id == id && !is_virtual_device(&d.name))
    {
        return Some((dev.id.clone(), dev.name.clone()));
    }
    if let Some(dev) = devices
        .iter()
        .find(|d| d.is_default && !is_virtual_device(&d.name))
    {
        return Some((dev.id.clone(), dev.name.clone()));
    }
    if let Some(dev) = devices.iter().find(|d| {
        !is_virtual_device(&d.name)
            && (d.name.contains("Headphones") || d.name.contains("Speakers"))
            && !d.name.contains("Krom Kapsule")
    }) {
        return Some((dev.id.clone(), dev.name.clone()));
    }
    devices
        .iter()
        .find(|d| !is_virtual_device(&d.name))
        .map(|d| (d.id.clone(), d.name.clone()))
}

/// Pick a real physical capture (microphone) device, never returning a virtual endpoint.
pub fn pick_physical_mic(
    devices: &[AudioDevice],
    preferred_id: Option<&str>,
) -> Option<(String, String)> {
    if let Some(id) = preferred_id
        && let Some(dev) = devices
            .iter()
            .find(|d| d.id == id && !is_virtual_device(&d.name))
    {
        return Some((dev.id.clone(), dev.name.clone()));
    }
    if let Some(dev) = devices
        .iter()
        .find(|d| d.is_default && !is_virtual_device(&d.name))
    {
        return Some((dev.id.clone(), dev.name.clone()));
    }
    if let Some(dev) = devices.iter().find(|d| {
        !is_virtual_device(&d.name) && !d.name.contains("Camo") && !d.name.contains("Iriun")
    }) {
        return Some((dev.id.clone(), dev.name.clone()));
    }
    devices
        .iter()
        .find(|d| !is_virtual_device(&d.name))
        .map(|d| (d.id.clone(), d.name.clone()))
}

struct WasapiSinkAdapter {
    stream: Option<AudioRenderStream>,
    active_id: String,
    active_name: String,
    failed_id: Option<String>,
    failed_attempts: u32,
    failed_output_id: Arc<Mutex<Option<String>>>,
    target: Arc<Mutex<Option<(String, String)>>>,
    target_version: Arc<AtomicU64>,
    seen_version: u64,
    resample_buf: Vec<f32>,
    phase: f64,
    last_retry: std::time::Instant,
}

#[allow(clippy::too_many_arguments)]
fn reconcile_render_switch<S>(
    stream: &mut Option<S>,
    active_id: &mut String,
    active_name: &mut String,
    failed_id: &mut Option<String>,
    failed_attempts: &mut u32,
    seen_version: &mut u64,
    last_retry: &mut std::time::Instant,
    phase: &mut f64,
    ver: u64,
    desired: Option<(String, String)>,
    now: std::time::Instant,
    open: impl FnOnce(&str) -> Result<S, String>,
    format_info: impl FnOnce(&S) -> (u32, u16),
) -> bool {
    let Some((id, name)) = desired else {
        *seen_version = ver;
        *failed_id = None;
        *failed_attempts = 0;
        return false;
    };
    if id == *active_id && stream.is_some() {
        *seen_version = ver;
        *failed_id = None;
        *failed_attempts = 0;
        return false;
    }
    // Exponential backoff avoids hammering WASAPI or burning CPU when an output
    // endpoint is missing or invalidated (e.g. cold boot with headset powered off).
    if failed_id.as_deref() == Some(id.as_str())
        && now.saturating_duration_since(*last_retry) < capture_retry_backoff(*failed_attempts)
    {
        return false;
    }
    *last_retry = now;
    match open(&id) {
        Ok(new_stream) => {
            let (sample_rate, channels) = format_info(&new_stream);
            bridge_log(&format!(
                "[bridge] render -> \"{name}\" ({sample_rate} Hz, {channels} ch, id={id})"
            ));
            *active_id = id;
            *active_name = name;
            *failed_id = None;
            *failed_attempts = 0;
            *seen_version = ver;
            *phase = 0.0;
            *stream = Some(new_stream);
            false
        }
        Err(err) => {
            // Preserve any healthy open stream's identity and keep the target pending
            // so subsequent ticks retry with exponential backoff. Log only on the first
            // failure per target ID to prevent disk/CPU spam.
            let should_log = record_capture_failure(failed_id, failed_attempts, id);
            if should_log {
                bridge_log(&format!("[bridge] failed to open render \"{name}\": {err}"));
            }
            should_log
        }
    }
}

impl WasapiSinkAdapter {
    fn maybe_reopen(&mut self) {
        let ver = self.target_version.load(Ordering::Acquire);
        let stream_unhealthy = self.stream.as_ref().is_some_and(|s| !s.is_healthy());
        if stream_unhealthy {
            bridge_log(&format!(
                "[bridge] render stream invalidated for \"{}\" — reopening",
                self.active_name
            ));
            self.stream = None;
        }
        // Fast path: unchanged target and healthy stream -> 0 mutex locks, 0 String clones.
        if ver == self.seen_version && self.stream.is_some() {
            return;
        }
        let desired = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let prev_failed = self.failed_id.clone();
        reconcile_render_switch(
            &mut self.stream,
            &mut self.active_id,
            &mut self.active_name,
            &mut self.failed_id,
            &mut self.failed_attempts,
            &mut self.seen_version,
            &mut self.last_retry,
            &mut self.phase,
            ver,
            desired,
            std::time::Instant::now(),
            |id| AudioRenderStream::open(Some(id)).map_err(|e| e.to_string()),
            |s| {
                let fmt = s.format();
                (fmt.sample_rate, fmt.channels)
            },
        );
        if self.failed_id != prev_failed {
            *self
                .failed_output_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = self.failed_id.clone();
        }
    }
}

/// Linear-interpolation stereo resampler from 48 kHz to `dst_rate` / `dst_channels`.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn resample_stereo_48k(
    input: &[f32],
    dst_rate: u32,
    dst_channels: u16,
    phase: &mut f64,
    out: &mut Vec<f32>,
) {
    let in_frames = input.len() / 2;
    if in_frames == 0 {
        out.clear();
        return;
    }
    let ch_out = usize::from(dst_channels.max(1));
    if dst_rate == DEFAULT_SAMPLE_RATE && ch_out == 2 {
        out.clear();
        out.extend_from_slice(input);
        return;
    }
    let step = f64::from(DEFAULT_SAMPLE_RATE) / f64::from(dst_rate.max(1));
    out.clear();
    let mut pos = *phase;
    while pos < in_frames as f64 {
        let idx = pos as usize;
        let next = (idx + 1).min(in_frames - 1);
        let frac = (pos - idx as f64) as f32;
        let l = (input[next * 2] - input[idx * 2]).mul_add(frac, input[idx * 2]);
        let r = (input[next * 2 + 1] - input[idx * 2 + 1]).mul_add(frac, input[idx * 2 + 1]);
        if ch_out == 1 {
            out.push(f32::midpoint(l, r));
        } else {
            out.push(l);
            out.push(r);
            for _ in 2..ch_out {
                out.push(0.0);
            }
        }
        pos += step;
    }
    *phase = (pos - in_frames as f64).max(0.0);
}

impl PcmSink for WasapiSinkAdapter {
    fn push_samples(&mut self, samples: &[f32]) -> Result<(), String> {
        self.maybe_reopen();
        let Some(ref stream) = self.stream else {
            return Err("no physical output device open".to_owned());
        };
        let fmt = stream.format();
        if fmt.sample_rate == DEFAULT_SAMPLE_RATE && fmt.channels == 2 {
            return stream.push_samples(samples).map_err(|e| e.to_string());
        }
        resample_stereo_48k(
            samples,
            fmt.sample_rate,
            fmt.channels,
            &mut self.phase,
            &mut self.resample_buf,
        );
        stream
            .push_samples(&self.resample_buf)
            .map_err(|e| e.to_string())
    }

    fn device_name(&self) -> Option<&str> {
        Some(&self.active_name)
    }
}

const CAPTURE_RETRY_BASE_BACKOFF: std::time::Duration = std::time::Duration::from_millis(500);
const CAPTURE_RETRY_MAX_BACKOFF: std::time::Duration = std::time::Duration::from_secs(30);

fn capture_retry_backoff(failed_attempts: u32) -> std::time::Duration {
    if failed_attempts == 0 {
        return std::time::Duration::ZERO;
    }
    let shift = failed_attempts.saturating_sub(1).min(6);
    CAPTURE_RETRY_BASE_BACKOFF
        .saturating_mul(1u32 << shift)
        .min(CAPTURE_RETRY_MAX_BACKOFF)
}

fn record_capture_failure(
    failed_id: &mut Option<String>,
    failed_attempts: &mut u32,
    id: String,
) -> bool {
    if failed_id.as_deref() == Some(id.as_str()) {
        *failed_attempts = failed_attempts.saturating_add(1);
        false
    } else {
        *failed_id = Some(id);
        *failed_attempts = 1;
        true
    }
}

struct WasapiSourceAdapter {
    stream: Option<AudioCaptureStream>,
    active_id: String,
    active_name: String,
    failed_id: Option<String>,
    failed_attempts: u32,
    target: Arc<Mutex<Option<(String, String)>>>,
    target_version: Arc<AtomicU64>,
    seen_version: u64,
    last_retry: std::time::Instant,
}

#[allow(clippy::too_many_arguments)]
fn reconcile_capture_switch<S>(
    stream: &mut Option<S>,
    active_id: &mut String,
    active_name: &mut String,
    failed_id: &mut Option<String>,
    failed_attempts: &mut u32,
    seen_version: &mut u64,
    last_retry: &mut std::time::Instant,
    ver: u64,
    desired: Option<(String, String)>,
    now: std::time::Instant,
    open: impl FnOnce(&str) -> Result<S, String>,
) -> bool {
    let Some((id, name)) = desired else {
        *seen_version = ver;
        *failed_id = None;
        *failed_attempts = 0;
        return false;
    };
    if id == *active_id && stream.is_some() {
        *seen_version = ver;
        *failed_id = None;
        *failed_attempts = 0;
        return false;
    }
    // Exponential backoff prevents hammering WASAPI if a mic stays unavailable.
    if failed_id.as_deref() == Some(id.as_str())
        && now.saturating_duration_since(*last_retry) < capture_retry_backoff(*failed_attempts)
    {
        return false;
    }
    *last_retry = now;
    match open(&id) {
        Ok(new_stream) => {
            bridge_log(&format!("[bridge] capture <- \"{name}\" (id={id})"));
            *active_id = id;
            *active_name = name;
            *failed_id = None;
            *failed_attempts = 0;
            *seen_version = ver;
            *stream = Some(new_stream);
            false
        }
        Err(err) => {
            // Preserve the currently open stream's identity and keep the requested target
            // pending so later ticks retry with exponential backoff. Log only on the first
            // failure per target ID to avoid disk/CPU log spam.
            let should_log = record_capture_failure(failed_id, failed_attempts, id);
            if should_log {
                bridge_log(&format!(
                    "[bridge] failed to open capture \"{name}\": {err}"
                ));
            }
            should_log
        }
    }
}

impl WasapiSourceAdapter {
    fn maybe_reopen(&mut self) {
        let ver = self.target_version.load(Ordering::Acquire);
        let stream_unhealthy = self.stream.as_ref().is_some_and(|s| !s.is_healthy());
        if stream_unhealthy {
            bridge_log(&format!(
                "[bridge] capture stream invalidated for \"{}\" — reopening",
                self.active_name
            ));
            self.stream = None;
        }
        // Fast path: unchanged target and healthy stream -> 0 mutex locks, 0 String clones.
        if ver == self.seen_version && self.stream.is_some() {
            return;
        }
        let desired = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        reconcile_capture_switch(
            &mut self.stream,
            &mut self.active_id,
            &mut self.active_name,
            &mut self.failed_id,
            &mut self.failed_attempts,
            &mut self.seen_version,
            &mut self.last_retry,
            ver,
            desired,
            std::time::Instant::now(),
            |id| AudioCaptureStream::open(Some(id)).map_err(|e| e.to_string()),
        );
    }
}

impl PcmSource for WasapiSourceAdapter {
    fn drain_samples(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        self.maybe_reopen();
        out.clear();
        let Some(ref stream) = self.stream else {
            return Ok(());
        };
        stream.drain_samples(out);
        Ok(())
    }

    fn device_name(&self) -> Option<&str> {
        Some(&self.active_name)
    }
}

/// Shared live handles to per-channel EQ, effects, Mic DSP, waveform, test tones,
/// Mic test loopback, and physical endpoint selections plugged into [`VirtualAudioHost`].
#[derive(Clone)]
pub struct DspHookControls {
    pub channel_eqs: Arc<Mutex<[ParametricEq; 4]>>,
    pub channel_effects: Arc<Mutex<[ChannelEffects; 4]>>,
    pub mic_config: Arc<Mutex<MicDspConfig>>,
    pub mic_waveform: Arc<Mutex<VecDeque<f32>>>,
    pub mic_meters: Arc<Mutex<MicMeters>>,
    pub mic_test_cmd: Arc<Mutex<MicTestCmd>>,
    pub mic_test_state: Arc<Mutex<TestLoopbackState>>,
    pub mic_playback_queue: Arc<Mutex<VecDeque<f32>>>,
    test_tone: Arc<Mutex<Option<ActiveTestTone>>>,
    pub target_output: Arc<Mutex<Option<(String, String)>>>,
    pub failed_output_id: Arc<Mutex<Option<String>>>,
    pub target_mic: Arc<Mutex<Option<(String, String)>>>,
    eq_version: Arc<AtomicU64>,
    fx_version: Arc<AtomicU64>,
    mic_version: Arc<AtomicU64>,
    output_version: Arc<AtomicU64>,
    mic_target_version: Arc<AtomicU64>,
    has_test_tone: Arc<AtomicBool>,
    has_mic_playback: Arc<AtomicBool>,
    has_mic_cmd: Arc<AtomicBool>,
}

impl Default for DspHookControls {
    fn default() -> Self {
        let mut wf = VecDeque::with_capacity(MIC_WAVEFORM_LEN);
        wf.resize(MIC_WAVEFORM_LEN, 0.0);
        Self {
            channel_eqs: Arc::new(Mutex::new([
                ParametricEq::flat(),
                ParametricEq::flat(),
                ParametricEq::flat(),
                ParametricEq::flat(),
            ])),
            channel_effects: Arc::new(Mutex::new([ChannelEffects::default(); 4])),
            mic_config: Arc::new(Mutex::new(MicDspConfig::default())),
            mic_waveform: Arc::new(Mutex::new(wf)),
            mic_meters: Arc::new(Mutex::new(MicMeters::default())),
            mic_test_cmd: Arc::new(Mutex::new(MicTestCmd::None)),
            mic_test_state: Arc::new(Mutex::new(TestLoopbackState::Idle)),
            mic_playback_queue: Arc::new(Mutex::new(VecDeque::with_capacity(48_000))),
            test_tone: Arc::new(Mutex::new(None)),
            target_output: Arc::new(Mutex::new(None)),
            failed_output_id: Arc::new(Mutex::new(None)),
            target_mic: Arc::new(Mutex::new(None)),
            eq_version: Arc::new(AtomicU64::new(0)),
            fx_version: Arc::new(AtomicU64::new(0)),
            mic_version: Arc::new(AtomicU64::new(0)),
            output_version: Arc::new(AtomicU64::new(0)),
            mic_target_version: Arc::new(AtomicU64::new(0)),
            has_test_tone: Arc::new(AtomicBool::new(false)),
            has_mic_playback: Arc::new(AtomicBool::new(false)),
            has_mic_cmd: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl DspHookControls {
    pub fn mark_eq_dirty(&self) {
        self.eq_version.fetch_add(1, Ordering::Release);
    }

    pub fn mark_effects_dirty(&self) {
        self.fx_version.fetch_add(1, Ordering::Release);
    }

    pub fn mark_mic_dirty(&self) {
        self.mic_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_physical_output(&self, id: String, name: String) {
        if is_virtual_device(&name) {
            return;
        }
        *self
            .target_output
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((id, name));
        self.output_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_physical_mic(&self, id: String, name: String) {
        if is_virtual_device(&name) {
            return;
        }
        *self
            .target_mic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((id, name));
        self.mic_target_version.fetch_add(1, Ordering::Release);
    }

    /// Trigger a short synthesized test tone inside `channel_idx`'s live DSP pipeline.
    pub fn trigger_test_tone(&self, channel_idx: usize, kind: ChannelTestKind) {
        if channel_idx >= 4 {
            return;
        }
        let duration_ms = match kind {
            ChannelTestKind::Ping => 450,
            ChannelTestKind::Bass | ChannelTestKind::Voice => 900,
            ChannelTestKind::Sweep => 1_400,
        };
        let total_frames = (DEFAULT_SAMPLE_RATE * duration_ms) / 1_000;
        *self
            .test_tone
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ActiveTestTone {
            channel_idx,
            kind,
            frame: 0,
            total_frames,
        });
        self.has_test_tone.store(true, Ordering::Release);
    }

    pub fn send_mic_test_cmd(&self, cmd: MicTestCmd) {
        *self
            .mic_test_cmd
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = cmd;
        self.has_mic_cmd
            .store(cmd != MicTestCmd::None, Ordering::Release);
    }

    pub fn mic_test_state(&self) -> TestLoopbackState {
        *self
            .mic_test_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn snapshot_waveform(&self) -> Vec<f32> {
        self.mic_waveform
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .copied()
            .collect()
    }

    pub fn snapshot_mic_meters(&self) -> MicMeters {
        *self
            .mic_meters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Synthesize stereo frames of a subtle original test signal into `samples`.
#[allow(clippy::cast_precision_loss)]
fn mix_test_tone(tone: &mut ActiveTestTone, samples: &mut [f32]) {
    let sr = DEFAULT_SAMPLE_RATE as f32;
    let total = tone.total_frames.max(1) as f32;
    for frame in samples.as_chunks_mut::<2>().0 {
        if tone.frame >= tone.total_frames {
            break;
        }
        let n = tone.frame as f32;
        let t = n / sr;
        let progress = n / total;
        // Smooth fade-in / fade-out envelope (no clicks).
        let env = (progress * 14.0).min(1.0) * ((1.0 - progress) * 10.0).min(1.0);
        let (l, r) = match tone.kind {
            ChannelTestKind::Bass => {
                let s = (TAU * 70.0 * t).sin() + 0.35 * (TAU * 140.0 * t).sin();
                (s * 0.24 * env, s * 0.24 * env)
            }
            ChannelTestKind::Voice => {
                let s = 0.55 * (TAU * 320.0 * t).sin()
                    + 0.35 * (TAU * 960.0 * t).sin()
                    + 0.18 * (TAU * 2_100.0 * t).sin();
                (s * 0.22 * env, s * 0.22 * env)
            }
            ChannelTestKind::Ping => {
                // Slight stereo pan so Spatial Audio tuning & distance are clearly audible.
                let s = (TAU * 880.0 * t).sin() * (-6.0 * progress).exp();
                (s * 0.28, s * 0.14)
            }
            ChannelTestKind::Sweep => {
                let freq = (progress * 4.5).exp() * 80.0;
                let phase = TAU * freq * t * 0.5;
                let pan = progress.mul_add(0.6, -0.3);
                let s = phase.sin() * 0.22 * env;
                (s * (1.0 - pan), s * (1.0 + pan))
            }
        };
        frame[0] = (frame[0] + l).clamp(-1.0, 1.0);
        frame[1] = (frame[1] + r).clamp(-1.0, 1.0);
        tone.frame += 1;
    }
}

const fn channel_eq_index(ch: RustMixChannel) -> Option<usize> {
    match ch {
        RustMixChannel::Game => Some(0),
        RustMixChannel::Chat => Some(1),
        RustMixChannel::Media => Some(2),
        RustMixChannel::Aux => Some(3),
        RustMixChannel::Mic => None,
    }
}

/// Start [`VirtualAudioHost`] with canonical `rustmix-audio` streams (strictly
/// bound to real **physical** endpoints, never `RustMix - *` or `SteelSeries Sonar`)
/// and live `rustmix-dsp` hooks (per-channel EQ, Spatial Audio, Volume Boost,
/// Smart Volume, test tone injection, and `MicDspChain` + test loopback).
#[allow(clippy::too_many_lines)]
pub fn start_virtual_host(
    render_devices: &[AudioDevice],
    capture_devices: &[AudioDevice],
) -> Result<(VirtualAudioHost, DspHookControls), String> {
    start_virtual_host_with_prefs(render_devices, capture_devices, None, None)
}

/// Start [`VirtualAudioHost`] honoring persisted physical endpoint IDs so cold
/// starts render to the user's chosen output immediately without toggling devices.
pub fn start_virtual_host_with_prefs(
    render_devices: &[AudioDevice],
    capture_devices: &[AudioDevice],
    preferred_out_id: Option<&str>,
    preferred_mic_id: Option<&str>,
) -> Result<(VirtualAudioHost, DspHookControls), String> {
    start_virtual_host_inner(
        render_devices,
        capture_devices,
        preferred_out_id,
        preferred_mic_id,
        true,
        BridgeControlsState::default(),
        None::<fn(&DspHookControls)>,
    )
}

/// Start [`VirtualAudioHost`] immediately without blocking on `usbip.exe attach`.
/// Call [`VirtualAudioHost::attach_all_in_background`] afterwards to attach the
/// 5 virtual devices asynchronously in parallel.
pub fn start_virtual_host_deferred(
    render_devices: &[AudioDevice],
    capture_devices: &[AudioDevice],
    preferred_out_id: Option<&str>,
    preferred_mic_id: Option<&str>,
) -> Result<(VirtualAudioHost, DspHookControls), String> {
    start_virtual_host_inner(
        render_devices,
        capture_devices,
        preferred_out_id,
        preferred_mic_id,
        false,
        BridgeControlsState::default(),
        None::<fn(&DspHookControls)>,
    )
}

/// Start [`VirtualAudioHost`] immediately (deferred attach) with persisted
/// mixer controls and DSP configuration applied **before** the bridge threads
/// mix their first sample, preventing any initial 100% volume blast.
pub fn start_virtual_host_deferred_with_controls<F>(
    render_devices: &[AudioDevice],
    capture_devices: &[AudioDevice],
    preferred_out_id: Option<&str>,
    preferred_mic_id: Option<&str>,
    initial_controls: BridgeControlsState,
    configure_dsp: F,
) -> Result<(VirtualAudioHost, DspHookControls), String>
where
    F: FnOnce(&DspHookControls),
{
    start_virtual_host_inner(
        render_devices,
        capture_devices,
        preferred_out_id,
        preferred_mic_id,
        false,
        initial_controls,
        Some(configure_dsp),
    )
}

#[allow(clippy::too_many_lines)]
fn start_virtual_host_inner<F>(
    render_devices: &[AudioDevice],
    capture_devices: &[AudioDevice],
    preferred_out_id: Option<&str>,
    preferred_mic_id: Option<&str>,
    auto_attach: bool,
    initial_controls: BridgeControlsState,
    configure_dsp: Option<F>,
) -> Result<(VirtualAudioHost, DspHookControls), String>
where
    F: FnOnce(&DspHookControls),
{
    let dsp_controls = DspHookControls::default();
    if let Some(init) = configure_dsp {
        init(&dsp_controls);
    }

    let picked_out = pick_physical_output(render_devices, preferred_out_id);
    let picked_mic = pick_physical_mic(capture_devices, preferred_mic_id);

    let sink: Option<Box<dyn PcmSink>> = if let Some((id, name)) = picked_out {
        *dsp_controls
            .target_output
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((id.clone(), name.clone()));
        let stream = match AudioRenderStream::open(Some(&id)) {
            Ok(s) => {
                let fmt = s.format();
                let preferred_match = preferred_out_id.is_some_and(|p| p == id);
                bridge_log(&format!(
                    "[bridge] init render -> \"{name}\" ({} Hz, {} ch, preferred_match={preferred_match}, id={id})",
                    fmt.sample_rate, fmt.channels
                ));
                Some(s)
            }
            Err(err) => {
                bridge_log(&format!(
                    "[bridge] init render FAILED for \"{name}\" (id={id}): {err}"
                ));
                None
            }
        };
        let failed_id = stream.is_none().then(|| id.clone());
        let failed_attempts = u32::from(stream.is_none());
        if failed_id.is_some() {
            *dsp_controls
                .failed_output_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = failed_id.clone();
        }
        Some(Box::new(WasapiSinkAdapter {
            stream,
            active_id: id,
            active_name: name,
            failed_id,
            failed_attempts,
            failed_output_id: Arc::clone(&dsp_controls.failed_output_id),
            target: Arc::clone(&dsp_controls.target_output),
            target_version: Arc::clone(&dsp_controls.output_version),
            seen_version: dsp_controls.output_version.load(Ordering::Acquire),
            resample_buf: Vec::with_capacity(2048),
            phase: 0.0,
            last_retry: std::time::Instant::now(),
        }))
    } else {
        // Always attach a live adapter even when zero eligible playback endpoints exist at
        // cold boot; otherwise audio is permanently black-holed when a headset connects later.
        bridge_log("[bridge] init render: NO physical playback endpoint found — awaiting hot-plug");
        Some(Box::new(WasapiSinkAdapter {
            stream: None,
            active_id: String::new(),
            active_name: String::new(),
            failed_id: None,
            failed_attempts: 0,
            failed_output_id: Arc::clone(&dsp_controls.failed_output_id),
            target: Arc::clone(&dsp_controls.target_output),
            target_version: Arc::clone(&dsp_controls.output_version),
            seen_version: 0,
            resample_buf: Vec::with_capacity(2048),
            phase: 0.0,
            last_retry: std::time::Instant::now(),
        }))
    };

    let source: Option<Box<dyn PcmSource>> = if let Some((id, name)) = picked_mic {
        *dsp_controls
            .target_mic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((id.clone(), name.clone()));
        let stream = match AudioCaptureStream::open(Some(&id)) {
            Ok(s) => {
                bridge_log(&format!(
                    "[bridge] init capture <- \"{name}\" (ok=true, id={id})"
                ));
                Some(s)
            }
            Err(err) => {
                bridge_log(&format!(
                    "[bridge] init capture FAILED for \"{name}\" (id={id}): {err}"
                ));
                None
            }
        };
        let failed_id = stream.is_none().then(|| id.clone());
        let failed_attempts = u32::from(stream.is_none());
        Some(Box::new(WasapiSourceAdapter {
            stream,
            active_id: id,
            active_name: name,
            failed_id,
            failed_attempts,
            target: Arc::clone(&dsp_controls.target_mic),
            target_version: Arc::clone(&dsp_controls.mic_target_version),
            seen_version: dsp_controls.mic_target_version.load(Ordering::Acquire),
            last_retry: std::time::Instant::now(),
        }))
    } else {
        // Always attach a live adapter so a microphone plugged in after cold boot recovers.
        bridge_log(
            "[bridge] init capture: NO physical microphone endpoint found — awaiting hot-plug",
        );
        Some(Box::new(WasapiSourceAdapter {
            stream: None,
            active_id: String::new(),
            active_name: String::new(),
            failed_id: None,
            failed_attempts: 0,
            target: Arc::clone(&dsp_controls.target_mic),
            target_version: Arc::clone(&dsp_controls.mic_target_version),
            seen_version: 0,
            last_retry: std::time::Instant::now(),
        }))
    };

    // Per-channel playback DSP processors (48 kHz stereo): EQ + Spatial + Boost + Smart Volume.
    let eq_shared = Arc::clone(&dsp_controls.channel_eqs);
    let fx_shared = Arc::clone(&dsp_controls.channel_effects);
    let tone_shared = Arc::clone(&dsp_controls.test_tone);
    let mic_play_shared = Arc::clone(&dsp_controls.mic_playback_queue);

    let mut eq_procs = [
        ParametricEqProcessor::new(DEFAULT_SAMPLE_RATE, 2).map_err(|e| e.to_string())?,
        ParametricEqProcessor::new(DEFAULT_SAMPLE_RATE, 2).map_err(|e| e.to_string())?,
        ParametricEqProcessor::new(DEFAULT_SAMPLE_RATE, 2).map_err(|e| e.to_string())?,
        ParametricEqProcessor::new(DEFAULT_SAMPLE_RATE, 2).map_err(|e| e.to_string())?,
    ];
    let mut spatial_procs = [
        SpatialProcessor::new(),
        SpatialProcessor::new(),
        SpatialProcessor::new(),
        SpatialProcessor::new(),
    ];
    let mut smart_procs = [
        SmartVolumeProcessor::new(DEFAULT_SAMPLE_RATE),
        SmartVolumeProcessor::new(DEFAULT_SAMPLE_RATE),
        SmartVolumeProcessor::new(DEFAULT_SAMPLE_RATE),
        SmartVolumeProcessor::new(DEFAULT_SAMPLE_RATE),
    ];

    let mut last_eqs = eq_shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let mut last_fxs = *fx_shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (proc, eq) in eq_procs.iter_mut().zip(last_eqs.iter()) {
        proc.update_params(eq);
    }

    let eq_ver_shared = Arc::clone(&dsp_controls.eq_version);
    let fx_ver_shared = Arc::clone(&dsp_controls.fx_version);
    let has_tone_shared = Arc::clone(&dsp_controls.has_test_tone);
    let has_mic_play_shared = Arc::clone(&dsp_controls.has_mic_playback);
    let mut seen_eq_ver = eq_ver_shared.load(Ordering::Acquire);
    let mut seen_fx_ver = fx_ver_shared.load(Ordering::Acquire);

    let channel_dsp: ChannelDspHook = Box::new(move |ch, samples| {
        let Some(idx) = channel_eq_index(ch) else {
            return;
        };

        // Sync live EQ parameters only when UI bumped eq_version (0 locks steady state).
        let eq_ver = eq_ver_shared.load(Ordering::Acquire);
        if eq_ver != seen_eq_ver
            && let Ok(guard) = eq_shared.try_lock()
        {
            for i in 0..4 {
                if guard[i] != last_eqs[i] {
                    last_eqs[i] = guard[i].clone();
                    eq_procs[i].update_params(&last_eqs[i]);
                }
            }
            seen_eq_ver = eq_ver;
        }

        // Sync live effects parameters only when UI bumped fx_version (0 locks steady state).
        let fx_ver = fx_ver_shared.load(Ordering::Acquire);
        if fx_ver != seen_fx_ver
            && let Ok(guard) = fx_shared.try_lock()
        {
            last_fxs = *guard;
            seen_fx_ver = fx_ver;
        }

        // Inject short test tone into this channel before DSP when triggered from UI.
        if has_tone_shared.load(Ordering::Acquire)
            && let Ok(mut guard) = tone_shared.try_lock()
        {
            if let Some(ref mut tone) = *guard {
                if tone.channel_idx == idx {
                    mix_test_tone(tone, samples);
                    if tone.frame >= tone.total_frames {
                        *guard = None;
                        has_tone_shared.store(false, Ordering::Release);
                    }
                }
            } else {
                has_tone_shared.store(false, Ordering::Release);
            }
        }

        // Real-time DSP chain for this playback channel.
        eq_procs[idx].process_interleaved(samples);
        spatial_procs[idx].process_stereo(samples, &last_fxs[idx].spatial);
        apply_volume_boost(samples, &last_fxs[idx].volume_boost);
        smart_procs[idx].process(samples, &last_fxs[idx].smart_volume);

        // Mix Mic test playback queue into the Game output path (index 0) so the
        // user hears the processed microphone recording in their headphones.
        if idx == 0
            && has_mic_play_shared.load(Ordering::Acquire)
            && let Ok(mut queue) = mic_play_shared.try_lock()
        {
            if queue.is_empty() {
                has_mic_play_shared.store(false, Ordering::Release);
            } else {
                for frame in samples.as_chunks_mut::<2>().0 {
                    if let Some(mono) = queue.pop_front() {
                        frame[0] = (frame[0] + mono).clamp(-1.0, 1.0);
                        frame[1] = (frame[1] + mono).clamp(-1.0, 1.0);
                    } else {
                        has_mic_play_shared.store(false, Ordering::Release);
                        break;
                    }
                }
            }
        }
    });

    // MicDspChain hook (mono processing over stereo interleaved frames) + live waveform + loopback.
    let mic_shared = Arc::clone(&dsp_controls.mic_config);
    let wf_shared = Arc::clone(&dsp_controls.mic_waveform);
    let meters_shared = Arc::clone(&dsp_controls.mic_meters);
    let cmd_shared = Arc::clone(&dsp_controls.mic_test_cmd);
    let state_shared = Arc::clone(&dsp_controls.mic_test_state);
    let play_shared = Arc::clone(&dsp_controls.mic_playback_queue);

    let mut last_mic_cfg = mic_shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let mut mic_chain =
        MicDspChain::new(DEFAULT_SAMPLE_RATE, &last_mic_cfg).map_err(|e| e.to_string())?;
    let mut recorder = MicTestRecorder::new(DEFAULT_SAMPLE_RATE, 6);
    let mut mono_scratch = Vec::with_capacity(512);
    let mut raw_mono = Vec::with_capacity(512);

    let mic_ver_shared = Arc::clone(&dsp_controls.mic_version);
    let has_mic_cmd_shared = Arc::clone(&dsp_controls.has_mic_cmd);
    let has_mic_play_flag = Arc::clone(&dsp_controls.has_mic_playback);
    let mut seen_mic_ver = mic_ver_shared.load(Ordering::Acquire);

    let mic_dsp: MicDspHook = Box::new(move |samples| {
        let mic_ver = mic_ver_shared.load(Ordering::Acquire);
        if mic_ver != seen_mic_ver
            && let Ok(guard) = mic_shared.try_lock()
        {
            if *guard != last_mic_cfg {
                last_mic_cfg = guard.clone();
                mic_chain.set_config(&last_mic_cfg);
            }
            seen_mic_ver = mic_ver;
        }

        // Convert stereo interleaved frames to mono.
        let is_recording = recorder.state() == TestLoopbackState::Recording;
        mono_scratch.clear();
        mono_scratch.reserve(samples.len() / 2);
        if is_recording {
            raw_mono.clear();
            raw_mono.reserve(samples.len() / 2);
            for frame in samples.chunks_exact(2) {
                let m = f32::midpoint(frame[0], frame[1]);
                mono_scratch.push(m);
                raw_mono.push(m);
            }
        } else {
            for frame in samples.chunks_exact(2) {
                mono_scratch.push(f32::midpoint(frame[0], frame[1]));
            }
        }

        // Handle UI commands for Mic test record / playback (0 locks when idle).
        if has_mic_cmd_shared.load(Ordering::Acquire)
            && let Ok(mut cmd_guard) = cmd_shared.try_lock()
        {
            let cmd = *cmd_guard;
            *cmd_guard = MicTestCmd::None;
            has_mic_cmd_shared.store(false, Ordering::Release);
            match cmd {
                MicTestCmd::None => {}
                MicTestCmd::StartRecord => {
                    if let Ok(mut q) = play_shared.try_lock() {
                        q.clear();
                    }
                    has_mic_play_flag.store(false, Ordering::Release);
                    recorder.start_recording();
                }
                MicTestCmd::StopRecord => {
                    if let Ok(mut test_chain) = MicDspChain::new(DEFAULT_SAMPLE_RATE, &last_mic_cfg)
                    {
                        recorder.stop_and_process(&mut test_chain);
                    }
                }
                MicTestCmd::StartPlayback => {
                    if recorder.start_playback()
                        && let Ok(mut q) = play_shared.try_lock()
                    {
                        q.clear();
                        q.extend(recorder.processed_samples().iter().copied());
                        has_mic_play_flag.store(!q.is_empty(), Ordering::Release);
                    }
                }
                MicTestCmd::StopPlayback => {
                    recorder.stop_playback();
                    if let Ok(mut q) = play_shared.try_lock() {
                        q.clear();
                    }
                    has_mic_play_flag.store(false, Ordering::Release);
                }
            }
        }

        // Capture raw samples while recording (auto-stops at max duration).
        let now_recording = recorder.state() == TestLoopbackState::Recording;
        if now_recording && !is_recording {
            // Command transitioned into Recording on this callback: copy the current
            // pre-DSP block so stale audio from a previous recording is never pushed.
            raw_mono.clear();
            raw_mono.extend_from_slice(&mono_scratch);
        }
        if now_recording
            && recorder.push_raw_samples(&raw_mono)
            && let Ok(mut test_chain) = MicDspChain::new(DEFAULT_SAMPLE_RATE, &last_mic_cfg)
        {
            recorder.stop_and_process(&mut test_chain);
        }

        // Transition Playing -> Ready once playback queue finishes draining.
        if recorder.state() == TestLoopbackState::Playing
            && let Ok(q) = play_shared.try_lock()
            && q.is_empty()
        {
            recorder.stop_playback();
        }

        if let Ok(mut st) = state_shared.try_lock() {
            *st = recorder.state();
        }

        // Process live virtual mic stream.
        mic_chain.process_buffer(&mut mono_scratch);

        // Update waveform peak sample & meters.
        let peak = mono_scratch
            .iter()
            .fold(0.0_f32, |acc, &s| acc.max(s.abs()));
        if let Ok(mut wf) = wf_shared.try_lock() {
            if wf.len() >= MIC_WAVEFORM_LEN {
                wf.pop_front();
            }
            wf.push_back(peak);
        }
        if let Ok(mut m) = meters_shared.try_lock() {
            *m = mic_chain.meters();
        }

        for (frame, &mono) in samples.chunks_exact_mut(2).zip(mono_scratch.iter()) {
            frame[0] = mono;
            frame[1] = mono;
        }
    });

    let host = VirtualAudioHost::start_with_controls(
        HostConfig {
            auto_attach,
            ..HostConfig::default()
        },
        initial_controls,
        sink,
        source,
        Some(channel_dsp),
        Some(mic_dsp),
    )
    .map_err(|e| e.to_string())?;

    Ok((host, dsp_controls))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_capture_switch_preserves_open_stream_uses_exp_backoff_and_logs_once() {
        assert_eq!(capture_retry_backoff(0), std::time::Duration::ZERO);
        assert_eq!(
            capture_retry_backoff(1),
            std::time::Duration::from_millis(500)
        );
        assert_eq!(capture_retry_backoff(2), std::time::Duration::from_secs(1));
        assert_eq!(capture_retry_backoff(3), std::time::Duration::from_secs(2));
        assert_eq!(capture_retry_backoff(4), std::time::Duration::from_secs(4));
        assert_eq!(capture_retry_backoff(5), std::time::Duration::from_secs(8));
        assert_eq!(capture_retry_backoff(6), std::time::Duration::from_secs(16));
        assert_eq!(capture_retry_backoff(7), std::time::Duration::from_secs(30));
        assert_eq!(
            capture_retry_backoff(99),
            std::time::Duration::from_secs(30)
        );

        let t0 = std::time::Instant::now();
        let mut stream = Some("stream-a");
        let mut active_id = "id-a".to_owned();
        let mut active_name = "Mic A".to_owned();
        let mut failed_id = None;
        let mut failed_attempts = 0u32;
        let mut seen_version = 0u64;
        let mut last_retry = t0;

        // First failure for B: logs once, backoff = 500 ms.
        let logged = reconcile_capture_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            1,
            Some(("id-b".to_owned(), "Mic B".to_owned())),
            t0 + std::time::Duration::from_millis(10),
            |_| Err("unavailable".to_owned()),
        );
        assert!(logged);
        assert_eq!(stream, Some("stream-a"));
        assert_eq!(active_id, "id-a");
        assert_eq!(active_name, "Mic A");
        assert_eq!(failed_id.as_deref(), Some("id-b"));
        assert_eq!(failed_attempts, 1);
        assert_eq!(seen_version, 0);

        // Within 500 ms backoff window, B is not retried.
        let mut retried = false;
        let logged = reconcile_capture_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            1,
            Some(("id-b".to_owned(), "Mic B".to_owned())),
            t0 + std::time::Duration::from_millis(200),
            |_| {
                retried = true;
                Ok("stream-b")
            },
        );
        assert!(!retried);
        assert!(!logged);

        // After 500 ms, second failure for B: does NOT re-log, backoff doubles to 1 s.
        let logged = reconcile_capture_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            1,
            Some(("id-b".to_owned(), "Mic B".to_owned())),
            t0 + std::time::Duration::from_millis(600),
            |_| Err("still unavailable".to_owned()),
        );
        assert!(!logged);
        assert_eq!(failed_attempts, 2);

        // At +700 ms after second failure (< 1 s), B is still backed off.
        let mut retried = false;
        reconcile_capture_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            1,
            Some(("id-b".to_owned(), "Mic B".to_owned())),
            t0 + std::time::Duration::from_millis(1300),
            |_| {
                retried = true;
                Ok("stream-b")
            },
        );
        assert!(!retried);

        // Switching to a different failing target C resets attempts and logs once for C.
        let logged = reconcile_capture_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            2,
            Some(("id-c".to_owned(), "Mic C".to_owned())),
            t0 + std::time::Duration::from_millis(1310),
            |_| Err("c missing".to_owned()),
        );
        assert!(logged);
        assert_eq!(failed_id.as_deref(), Some("id-c"));
        assert_eq!(failed_attempts, 1);

        // After 500 ms backoff for C, retry succeeds and resets failure state.
        reconcile_capture_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            2,
            Some(("id-c".to_owned(), "Mic C".to_owned())),
            t0 + std::time::Duration::from_millis(1900),
            |id| {
                assert_eq!(id, "id-c");
                Ok("stream-c")
            },
        );
        assert_eq!(stream, Some("stream-c"));
        assert_eq!(active_id, "id-c");
        assert_eq!(active_name, "Mic C");
        assert_eq!(failed_id, None);
        assert_eq!(failed_attempts, 0);
        assert_eq!(seen_version, 2);
    }

    #[test]
    fn reselecting_open_stream_clears_pending_failed_switch() {
        let t0 = std::time::Instant::now();
        let mut stream = Some("stream-a");
        let mut active_id = "id-a".to_owned();
        let mut active_name = "Mic A".to_owned();
        let mut failed_id = Some("id-b".to_owned());
        let mut failed_attempts = 3u32;
        let mut seen_version = 0u64;
        let mut last_retry = t0;

        let mut opened = false;
        reconcile_capture_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            2,
            Some(("id-a".to_owned(), "Mic A".to_owned())),
            t0 + std::time::Duration::from_millis(10),
            |_| {
                opened = true;
                Ok("stream-a-2")
            },
        );
        assert!(!opened);
        assert_eq!(failed_id, None);
        assert_eq!(failed_attempts, 0);
        assert_eq!(seen_version, 2);
    }

    #[test]
    fn cold_boot_empty_render_recovers_when_preferred_headset_appears() {
        let t0 = std::time::Instant::now();
        let mut stream: Option<&'static str> = None;
        let mut active_id = String::new();
        let mut active_name = String::new();
        let mut failed_id = None;
        let mut failed_attempts = 0u32;
        let mut seen_version = 0u64;
        let mut last_retry = t0;
        let mut phase = 0.75f64;

        // Cold boot with zero eligible endpoints: stays idle with no error.
        let logged = reconcile_render_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            &mut phase,
            0,
            None,
            t0,
            |_| Err("should not open".to_owned()),
            |_| (48_000, 2),
        );
        assert!(!logged);
        assert_eq!(stream, None);
        assert_eq!(failed_attempts, 0);

        // Preferred headset powers on later: hot-plug bumps target_version and opens immediately.
        reconcile_render_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            &mut phase,
            1,
            Some(("id-headset".to_owned(), "Headphones (Nothing)".to_owned())),
            t0 + std::time::Duration::from_millis(20),
            |id| {
                assert_eq!(id, "id-headset");
                Ok("stream-headset")
            },
            |_| (48_000, 2),
        );
        assert_eq!(stream, Some("stream-headset"));
        assert_eq!(active_id, "id-headset");
        assert_eq!(active_name, "Headphones (Nothing)");
        assert_eq!(failed_id, None);
        assert_eq!(failed_attempts, 0);
        assert_eq!(seen_version, 1);
        assert!((phase - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn cold_boot_render_failure_backs_off_and_recovers_on_retry_or_fallback() {
        let t0 = std::time::Instant::now();
        let mut stream: Option<&'static str> = None;
        let mut active_id = String::new();
        let mut active_name = String::new();
        let mut failed_id = None;
        let mut failed_attempts = 0u32;
        let mut seen_version = 0u64;
        let mut last_retry = t0;
        let mut phase = 0.0f64;

        // First open fails (e.g. 0x88890004 during cold boot): logs once and arms 500ms backoff.
        let logged = reconcile_render_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            &mut phase,
            1,
            Some(("id-headset".to_owned(), "Headphones".to_owned())),
            t0,
            |_| Err("0x88890004".to_owned()),
            |_| (48_000, 2),
        );
        assert!(logged);
        assert_eq!(failed_id.as_deref(), Some("id-headset"));
        assert_eq!(failed_attempts, 1);

        // Inside 500ms backoff window: does not retry or spam WASAPI.
        let mut retried = false;
        reconcile_render_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            &mut phase,
            1,
            Some(("id-headset".to_owned(), "Headphones".to_owned())),
            t0 + std::time::Duration::from_millis(200),
            |_| {
                retried = true;
                Ok("stream-headset")
            },
            |_| (48_000, 2),
        );
        assert!(!retried);

        // Switching to a fallback device bypasses the previous device's backoff immediately.
        reconcile_render_switch(
            &mut stream,
            &mut active_id,
            &mut active_name,
            &mut failed_id,
            &mut failed_attempts,
            &mut seen_version,
            &mut last_retry,
            &mut phase,
            2,
            Some(("id-fallback".to_owned(), "Speakers".to_owned())),
            t0 + std::time::Duration::from_millis(250),
            |id| {
                assert_eq!(id, "id-fallback");
                Ok("stream-fallback")
            },
            |_| (48_000, 2),
        );
        assert_eq!(stream, Some("stream-fallback"));
        assert_eq!(active_id, "id-fallback");
        assert_eq!(failed_id, None);
        assert_eq!(failed_attempts, 0);
        assert_eq!(seen_version, 2);
    }
}
