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
    HrtfStereoRenderer, MicDspChain, MicDspConfig, MicMeters, MicTestRecorder,
    ParametricEqProcessor, SmartVolumeProcessor, SpatialProcessor, TestLoopbackState,
    apply_volume_boost,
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
    eprintln!("{msg}");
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
    target: Arc<Mutex<Option<(String, String)>>>,
    resample_buf: Vec<f32>,
    phase: f64,
    last_retry: std::time::Instant,
}

impl WasapiSinkAdapter {
    fn maybe_reopen(&mut self) {
        let desired = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some((id, name)) = desired else {
            return;
        };
        let stream_unhealthy = self.stream.as_ref().is_some_and(|s| !s.is_healthy());
        if stream_unhealthy {
            bridge_log(&format!(
                "[bridge] render stream invalidated for \"{}\" — reopening",
                self.active_name
            ));
            self.stream = None;
        }
        if id == self.active_id && self.stream.is_some() {
            return;
        }
        // Avoid hammering WASAPI every 2ms if an endpoint is temporarily unavailable at cold start.
        if self.stream.is_none()
            && id == self.active_id
            && self.last_retry.elapsed() < std::time::Duration::from_millis(500)
        {
            return;
        }
        self.last_retry = std::time::Instant::now();
        match AudioRenderStream::open(Some(&id)) {
            Ok(stream) => {
                let fmt = stream.format();
                bridge_log(&format!(
                    "[bridge] render -> \"{name}\" ({} Hz, {} ch, id={id})",
                    fmt.sample_rate, fmt.channels
                ));
                self.active_id = id;
                self.active_name = name;
                self.phase = 0.0;
                self.stream = Some(stream);
            }
            Err(err) => {
                self.active_id = id;
                self.active_name = name.clone();
                bridge_log(&format!("[bridge] failed to open render \"{name}\": {err}"));
            }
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

struct WasapiSourceAdapter {
    stream: Option<AudioCaptureStream>,
    active_id: String,
    active_name: String,
    target: Arc<Mutex<Option<(String, String)>>>,
}

impl WasapiSourceAdapter {
    fn maybe_reopen(&mut self) {
        let desired = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some((id, name)) = desired else {
            return;
        };
        let stream_unhealthy = self.stream.as_ref().is_some_and(|s| !s.is_healthy());
        if stream_unhealthy {
            bridge_log(&format!(
                "[bridge] capture stream invalidated for \"{}\" — reopening",
                self.active_name
            ));
            self.stream = None;
        }
        if id == self.active_id && self.stream.is_some() {
            return;
        }
        match AudioCaptureStream::open(Some(&id)) {
            Ok(stream) => {
                bridge_log(&format!("[bridge] capture <- \"{name}\" (id={id})"));
                self.active_id = id;
                self.active_name = name;
                self.stream = Some(stream);
            }
            Err(err) => {
                bridge_log(&format!(
                    "[bridge] failed to open capture \"{name}\": {err}"
                ));
            }
        }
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

/// Maximum number of retired HRTF renderers buffered before off-thread reclamation.
pub const HRTF_RETIRED_CAPACITY: usize = 16;

/// Pending swap command for a channel's real-time HRTF renderer.
///
/// Built entirely off the audio thread; `renderer: Some(r)` installs a new SOFA/HRTF
/// renderer tagged with `generation`, and `renderer: None` reverts the channel to Classic.
pub struct HrtfRendererUpdate {
    pub generation: u64,
    pub renderer: Option<Box<HrtfStereoRenderer>>,
}

/// Shared live handles to per-channel EQ, effects, HRTF renderers, Mic DSP, waveform,
/// test tones, Mic test loopback, and physical endpoint selections plugged into [`VirtualAudioHost`].
#[derive(Clone)]
pub struct DspHookControls {
    pub channel_eqs: Arc<Mutex<[ParametricEq; 4]>>,
    pub channel_effects: Arc<Mutex<[ChannelEffects; 4]>>,
    pub channel_hrtf_updates: Arc<Mutex<[Option<HrtfRendererUpdate>; 4]>>,
    // Store Boxed renderers so retiring moves a single pointer on the audio thread
    // instead of copying the entire renderer state struct.
    #[allow(clippy::vec_box)]
    pub channel_hrtf_retired: Arc<Mutex<Vec<Box<HrtfStereoRenderer>>>>,
    pub channel_hrtf_expected_gen: Arc<[AtomicU64; 4]>,
    pub channel_hrtf_active_gen: Arc<[AtomicU64; 4]>,
    pub channel_hrtf_retired_pending: Arc<AtomicBool>,
    pub mic_config: Arc<Mutex<MicDspConfig>>,
    pub mic_waveform: Arc<Mutex<VecDeque<f32>>>,
    pub mic_meters: Arc<Mutex<MicMeters>>,
    pub mic_test_cmd: Arc<Mutex<MicTestCmd>>,
    pub mic_test_state: Arc<Mutex<TestLoopbackState>>,
    pub mic_playback_queue: Arc<Mutex<VecDeque<f32>>>,
    test_tone: Arc<Mutex<Option<ActiveTestTone>>>,
    pub target_output: Arc<Mutex<Option<(String, String)>>>,
    pub target_mic: Arc<Mutex<Option<(String, String)>>>,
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
            channel_hrtf_updates: Arc::new(Mutex::new([None, None, None, None])),
            channel_hrtf_retired: Arc::new(Mutex::new(Vec::with_capacity(HRTF_RETIRED_CAPACITY))),
            channel_hrtf_expected_gen: Arc::new([
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
            ]),
            channel_hrtf_active_gen: Arc::new([
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
            ]),
            channel_hrtf_retired_pending: Arc::new(AtomicBool::new(false)),
            mic_config: Arc::new(Mutex::new(MicDspConfig::default())),
            mic_waveform: Arc::new(Mutex::new(wf)),
            mic_meters: Arc::new(Mutex::new(MicMeters::default())),
            mic_test_cmd: Arc::new(Mutex::new(MicTestCmd::None)),
            mic_test_state: Arc::new(Mutex::new(TestLoopbackState::Idle)),
            mic_playback_queue: Arc::new(Mutex::new(VecDeque::with_capacity(48_000))),
            test_tone: Arc::new(Mutex::new(None)),
            target_output: Arc::new(Mutex::new(None)),
            target_mic: Arc::new(Mutex::new(None)),
        }
    }
}

impl DspHookControls {
    /// Set the expected HRTF generation for `channel_idx` so the audio thread
    /// falls back to Classic immediately when a preset/path switch is pending.
    pub fn set_channel_hrtf_expected_gen(&self, channel_idx: usize, generation: u64) {
        if channel_idx >= 4 {
            return;
        }
        self.channel_hrtf_expected_gen[channel_idx].store(generation, Ordering::Release);
    }

    pub fn channel_hrtf_expected_gen(&self, channel_idx: usize) -> u64 {
        if channel_idx >= 4 {
            return 0;
        }
        self.channel_hrtf_expected_gen[channel_idx].load(Ordering::Acquire)
    }

    pub fn channel_hrtf_active_gen(&self, channel_idx: usize) -> u64 {
        if channel_idx >= 4 {
            return 0;
        }
        self.channel_hrtf_active_gen[channel_idx].load(Ordering::Acquire)
    }

    /// Return whether retired HRTF renderers are waiting to be destroyed off-thread.
    pub fn has_retired_hrtf(&self) -> bool {
        self.channel_hrtf_retired_pending.load(Ordering::Acquire)
    }

    /// Drain and destroy retired HRTF renderers on a worker or UI thread without
    /// shrinking the preallocated retirement buffer.
    pub fn drain_retired_hrtf(&self) -> usize {
        self.channel_hrtf_retired_pending
            .store(false, Ordering::Release);
        let mut to_drop = Vec::new();
        if let Ok(mut guard) = self.channel_hrtf_retired.lock() {
            to_drop.extend(guard.drain(..));
        }
        let count = to_drop.len();
        drop(to_drop);
        count
    }

    /// Queue a pre-built HRTF renderer (or `None` to revert to Classic) tagged with
    /// `generation` for `channel_idx`. Safe to call from UI/worker threads; the audio
    /// thread swaps via non-blocking `try_lock` and retires the old renderer off-thread.
    pub fn set_channel_hrtf_with_gen(
        &self,
        channel_idx: usize,
        generation: u64,
        renderer: Option<Box<HrtfStereoRenderer>>,
    ) {
        if channel_idx >= 4 {
            return;
        }
        let _ = self.drain_retired_hrtf();
        let expected = self.channel_hrtf_expected_gen[channel_idx].load(Ordering::Acquire);
        if generation != 0 && generation < expected {
            drop(renderer);
            return;
        }
        let replaced = if let Ok(mut guard) = self.channel_hrtf_updates.lock() {
            guard[channel_idx].replace(HrtfRendererUpdate {
                generation,
                renderer,
            })
        } else {
            None
        };
        drop(replaced);
    }

    /// Queue a pre-built HRTF renderer (or `None` to revert to Classic) for `channel_idx`
    /// using the channel's current expected generation.
    pub fn set_channel_hrtf(&self, channel_idx: usize, renderer: Option<Box<HrtfStereoRenderer>>) {
        let expected = self.channel_hrtf_expected_gen(channel_idx);
        self.set_channel_hrtf_with_gen(channel_idx, expected, renderer);
    }

    pub fn set_physical_output(&self, id: String, name: String) {
        if is_virtual_device(&name) {
            return;
        }
        *self
            .target_output
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((id, name));
    }

    pub fn set_physical_mic(&self, id: String, name: String) {
        if is_virtual_device(&name) {
            return;
        }
        *self
            .target_mic
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((id, name));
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
    }

    pub fn send_mic_test_cmd(&self, cmd: MicTestCmd) {
        *self
            .mic_test_cmd
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = cmd;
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
        Some(Box::new(WasapiSinkAdapter {
            stream,
            active_id: id,
            active_name: name,
            target: Arc::clone(&dsp_controls.target_output),
            resample_buf: Vec::with_capacity(2048),
            phase: 0.0,
            last_retry: std::time::Instant::now(),
        }))
    } else {
        bridge_log("[bridge] init render: NO physical playback endpoint found!");
        None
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
        Some(Box::new(WasapiSourceAdapter {
            stream,
            active_id: id,
            active_name: name,
            target: Arc::clone(&dsp_controls.target_mic),
        }))
    } else {
        bridge_log("[bridge] init capture: NO physical microphone endpoint found!");
        None
    };

    // Per-channel playback DSP processors (48 kHz stereo): EQ + Spatial + Boost + Smart Volume.
    let eq_shared = Arc::clone(&dsp_controls.channel_eqs);
    let fx_shared = Arc::clone(&dsp_controls.channel_effects);
    let hrtf_shared = Arc::clone(&dsp_controls.channel_hrtf_updates);
    let hrtf_retired_shared = Arc::clone(&dsp_controls.channel_hrtf_retired);
    let hrtf_expected_shared = Arc::clone(&dsp_controls.channel_hrtf_expected_gen);
    let hrtf_active_shared = Arc::clone(&dsp_controls.channel_hrtf_active_gen);
    let hrtf_retired_pending = Arc::clone(&dsp_controls.channel_hrtf_retired_pending);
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

    let channel_dsp: ChannelDspHook = Box::new(move |ch, samples| {
        let Some(idx) = channel_eq_index(ch) else {
            return;
        };

        // Sync live EQ parameters.
        if let Ok(guard) = eq_shared.try_lock()
            && guard[idx] != last_eqs[idx]
        {
            last_eqs[idx] = guard[idx].clone();
            eq_procs[idx].update_params(&last_eqs[idx]);
        }

        // Sync live effects parameters.
        if let Ok(guard) = fx_shared.try_lock() {
            last_fxs[idx] = guard[idx];
        }

        // Swap in any newly prepared SOFA/HRTF renderer without blocking, allocating,
        // or dropping boxed renderers on the audio thread.
        let expected_gen = hrtf_expected_shared[idx].load(Ordering::Acquire);
        if let Ok(mut guard) = hrtf_shared.try_lock()
            && guard[idx].is_some()
            && let Ok(mut retired) = hrtf_retired_shared.try_lock()
            && retired.len() < retired.capacity()
            && let Some(update) = guard[idx].take()
        {
            if update.generation == 0 || update.generation >= expected_gen {
                if let Some(old) = spatial_procs[idx]
                    .set_hrtf_renderer_with_gen(update.renderer, update.generation)
                {
                    retired.push(old);
                    hrtf_retired_pending.store(true, Ordering::Release);
                }
                hrtf_active_shared[idx].store(update.generation, Ordering::Release);
            } else if let Some(stale) = update.renderer {
                retired.push(stale);
                hrtf_retired_pending.store(true, Ordering::Release);
            }
        }

        // Inject short test tone into this channel before DSP when triggered from UI.
        if let Ok(mut guard) = tone_shared.try_lock()
            && let Some(ref mut tone) = *guard
            && tone.channel_idx == idx
        {
            mix_test_tone(tone, samples);
            if tone.frame >= tone.total_frames {
                *guard = None;
            }
        }

        // Real-time DSP chain for this playback channel.
        eq_procs[idx].process_interleaved(samples);
        spatial_procs[idx].process_stereo_paired(samples, &last_fxs[idx].spatial, expected_gen);
        apply_volume_boost(samples, &last_fxs[idx].volume_boost);
        smart_procs[idx].process(samples, &last_fxs[idx].smart_volume);

        // Mix Mic test playback queue into the Game output path (index 0) so the
        // user hears the processed microphone recording in their headphones.
        if idx == 0
            && let Ok(mut queue) = mic_play_shared.try_lock()
            && !queue.is_empty()
        {
            for frame in samples.as_chunks_mut::<2>().0 {
                if let Some(mono) = queue.pop_front() {
                    frame[0] = (frame[0] + mono).clamp(-1.0, 1.0);
                    frame[1] = (frame[1] + mono).clamp(-1.0, 1.0);
                } else {
                    break;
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

    let mic_dsp: MicDspHook = Box::new(move |samples| {
        if let Ok(guard) = mic_shared.try_lock()
            && *guard != last_mic_cfg
        {
            last_mic_cfg = guard.clone();
            mic_chain.set_config(&last_mic_cfg);
        }

        // Convert stereo interleaved frames to mono.
        mono_scratch.clear();
        raw_mono.clear();
        mono_scratch.reserve(samples.len() / 2);
        raw_mono.reserve(samples.len() / 2);
        for frame in samples.chunks_exact(2) {
            let m = f32::midpoint(frame[0], frame[1]);
            mono_scratch.push(m);
            raw_mono.push(m);
        }

        // Handle UI commands for Mic test record / playback.
        if let Ok(mut cmd_guard) = cmd_shared.try_lock() {
            let cmd = *cmd_guard;
            *cmd_guard = MicTestCmd::None;
            match cmd {
                MicTestCmd::None => {}
                MicTestCmd::StartRecord => {
                    if let Ok(mut q) = play_shared.try_lock() {
                        q.clear();
                    }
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
                    }
                }
                MicTestCmd::StopPlayback => {
                    recorder.stop_playback();
                    if let Ok(mut q) = play_shared.try_lock() {
                        q.clear();
                    }
                }
            }
        }

        // Capture raw samples while recording (auto-stops at max duration).
        if recorder.state() == TestLoopbackState::Recording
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
    use rustmix_core::{SpatialAudio, SpatialMode, SpatialPreset};
    use rustmix_dsp::HrtfDataset;

    #[test]
    fn retired_hrtf_queue_drains_and_preserves_capacity() {
        let controls = DspHookControls::default();
        let ds = HrtfDataset::load_preset(SpatialPreset::MitKemarNormal, None, 48_000)
            .expect("load normal pinna");
        let params = SpatialAudio {
            enabled: true,
            mode: SpatialMode::Headphone,
            preset: SpatialPreset::MitKemarNormal,
            ..Default::default()
        };
        let renderer = Box::new(ds.build_renderer(&params).expect("build renderer"));

        {
            let mut retired = controls.channel_hrtf_retired.lock().expect("lock");
            assert!(retired.capacity() >= HRTF_RETIRED_CAPACITY);
            retired.push(renderer);
            drop(retired);
            controls
                .channel_hrtf_retired_pending
                .store(true, Ordering::Release);
        }

        assert!(controls.has_retired_hrtf());
        assert_eq!(controls.drain_retired_hrtf(), 1);
        assert!(!controls.has_retired_hrtf());
        let retired = controls.channel_hrtf_retired.lock().expect("lock");
        assert!(retired.is_empty());
        assert!(retired.capacity() >= HRTF_RETIRED_CAPACITY);
        drop(retired);
    }

    #[test]
    fn stale_hrtf_generation_is_rejected() {
        let controls = DspHookControls::default();
        controls.set_channel_hrtf_expected_gen(0, 5);
        controls.set_channel_hrtf_with_gen(0, 3, None);
        let guard = controls.channel_hrtf_updates.lock().expect("lock");
        assert!(guard[0].is_none());
        drop(guard);

        controls.set_channel_hrtf_with_gen(0, 5, None);
        let guard = controls.channel_hrtf_updates.lock().expect("lock");
        assert_eq!(guard[0].as_ref().map(|u| u.generation), Some(5));
    }
}
