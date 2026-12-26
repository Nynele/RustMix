use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustmix_audio::{
    AudioBackend, AudioCaptureStream, AudioDevice, AudioRenderStream, AudioSession,
    DefaultEndpointStatus, GroupedAppSession, SessionPeak, WasapiThread, clean_display_name,
    group_sessions_by_app, is_system_session, is_virtual_device_name,
    map_session_peaks_to_channels, should_show_session,
};
use rustmix_core::{
    ChannelId, EqBand, FilterKind, ParametricEq, SmartVolume, SpatialAudio, SpatialMode,
    VolumeBoost,
};
use rustmix_dsp::{
    MicDspChain, MicDspConfig, ParametricEqProcessor, SmartVolumeProcessor, SpatialProcessor,
    apply_volume_boost,
};
use rustmix_virtual::{
    ChannelDspHook, HostConfig, MicDspHook, PcmSink, PcmSource, RustMixChannel, VirtualAudioHost,
};

use crate::config::{
    ChannelPageConfig, GpuiConfig, MicPageConfig, SpatialTarget, normalize_app_key,
};

/// Startup linear gain ramp duration so saved volumes never blast on cold start.
pub const STARTUP_RAMP_MS: u64 = 280;
/// Peak-hold duration before a meter's peak indicator starts falling.
const PEAK_HOLD_DURATION: Duration = Duration::from_millis(900);
/// Meter decay rate per second (smooth exponential-ish release).
const METER_DECAY_PER_SEC: f32 = 1.65;
/// Peak-hold fall rate per second after hold expires.
const PEAK_FALL_PER_SEC: f32 = 0.55;

/// Live smoothed meter state for a single mixer channel.
#[derive(Clone, Copy, Debug)]
pub struct MeterState {
    pub raw_target: f32,
    pub display: f32,
    pub peak_hold: f32,
    pub peak_hold_at: Instant,
}

impl Default for MeterState {
    fn default() -> Self {
        Self {
            raw_target: 0.0,
            display: 0.0,
            peak_hold: 0.0,
            peak_hold_at: Instant::now(),
        }
    }
}

impl MeterState {
    /// Steps the smoothed display level and peak-hold bar forward by `dt`.
    pub fn step(&mut self, target: f32, dt: f32, now: Instant) {
        let clamped = if target.is_finite() {
            target.clamp(0.0, 1.5)
        } else {
            0.0
        };
        self.raw_target = clamped;

        if clamped >= self.display {
            // Fast attack for responsive metering.
            let alpha = (dt * 28.0).clamp(0.0, 1.0);
            self.display = (clamped - self.display).mul_add(alpha, self.display);
        } else {
            // Smooth decay so meters glide gracefully.
            self.display = METER_DECAY_PER_SEC.mul_add(-dt, self.display).max(clamped);
        }

        if clamped >= self.peak_hold {
            self.peak_hold = clamped;
            self.peak_hold_at = now;
        } else if now.saturating_duration_since(self.peak_hold_at) > PEAK_HOLD_DURATION {
            self.peak_hold = PEAK_FALL_PER_SEC
                .mul_add(-dt, self.peak_hold)
                .max(self.display);
        }
    }
}

/// Snapshot of the live audio state passed to the UI without blocking.
#[derive(Clone, Debug, Default)]
pub struct LiveAudioState {
    pub connected: bool,
    pub devices: Vec<AudioDevice>,
    pub capture_devices: Vec<AudioDevice>,
    pub defaults: DefaultEndpointStatus,
    pub grouped_apps: Vec<GroupedAppSession>,
    pub sessions: Vec<AudioSession>,
    pub peaks: Vec<SessionPeak>,
    pub last_emitting: HashMap<String, Instant>,
    pub startup_at: Option<Instant>,
}

impl LiveAudioState {
    pub fn new() -> Self {
        Self {
            startup_at: Some(Instant::now()),
            ..Self::default()
        }
    }

    /// Returns the startup ramp factor (`0.0..=1.0`) so initial renders ramp in smoothly.
    pub fn ramp_factor(&self, now: Instant) -> f32 {
        let Some(start) = self.startup_at else {
            return 1.0;
        };
        let elapsed = now.saturating_duration_since(start).as_secs_f32() * 1000.0;
        (elapsed / STARTUP_RAMP_MS as f32).clamp(0.0, 1.0)
    }

    /// Returns active, non-system sessions that are currently emitting audio (with hold timer).
    pub fn filter_emitting_sessions(
        sessions: &[AudioSession],
        peaks: &[SessionPeak],
        last_emitting: &mut HashMap<String, Instant>,
        now: Instant,
    ) -> Vec<AudioSession> {
        let peak_by_id: HashMap<&str, f32> = peaks
            .iter()
            .map(|p| (p.session_id.as_str(), p.peak))
            .collect();
        let mut out = Vec::new();
        for s in sessions {
            if s.pid == std::process::id() || is_system_session(s.pid, &s.app_path, &s.display_name)
            {
                continue;
            }
            let peak = peak_by_id.get(s.id.as_str()).copied();
            if let Some(p) = peak
                && p.is_finite()
                && p > rustmix_audio::ACTIVE_PEAK_THRESHOLD
            {
                last_emitting.insert(s.id.clone(), now);
            }
            let last = last_emitting.get(&s.id).copied();
            if should_show_session(true, peak, last, now) {
                out.push(s.clone());
            }
        }
        // Prune stale hold entries.
        last_emitting.retain(|_, t| {
            now.saturating_duration_since(*t)
                <= Duration::from_millis(rustmix_audio::ACTIVE_HOLD_MS * 2)
        });
        out
    }

    /// Groups emitting sessions by app and attaches their resolved channel assignments.
    pub fn compute_grouped_apps(
        &self,
        assignments: &HashMap<String, ChannelId>,
    ) -> Vec<GroupedAppSession> {
        let mut grouped = group_sessions_by_app(&self.sessions);
        for app in &mut grouped {
            let norm_name = normalize_app_key(&app.display_name);
            let norm_path = normalize_app_key(&app.app_path);
            let assigned = assignments
                .get(&norm_name)
                .or_else(|| assignments.get(&norm_path))
                .or_else(|| assignments.get(&app.app_key))
                .copied()
                .unwrap_or_else(|| classify_app(&app.display_name, &app.app_path));
            app.channel = Some(assigned);
        }
        grouped
    }

    /// Computes instantaneous target peak meters for `[Master, Game, Chat, Media, Aux, Mic]`.
    pub fn compute_channel_targets(
        &self,
        assignments: &HashMap<String, ChannelId>,
        volumes: &HashMap<ChannelId, f32>,
        mutes: &HashMap<ChannelId, bool>,
        chat_mix: f32,
        mic_level: f32,
    ) -> [f32; 6] {
        let mut eff_assignments = HashMap::new();
        for p in &self.peaks {
            let norm = normalize_app_key(&p.app_key);
            let ch = assignments
                .get(&norm)
                .or_else(|| assignments.get(&p.app_key))
                .copied()
                .unwrap_or_else(|| classify_app(&p.app_key, ""));
            eff_assignments.insert(p.app_key.clone(), ch);
        }
        let sub = map_session_peaks_to_channels(&self.peaks, &eff_assignments);
        let master_muted = mutes.get(&ChannelId::Master).copied().unwrap_or(false);
        let master_vol = volumes.get(&ChannelId::Master).copied().unwrap_or(1.0);
        let (game_mix, chat_mix_gain) = rustmix_core::ChatMix::new(chat_mix).gains();

        let scale = |id: ChannelId, raw: f32, mix: f32| {
            let muted = master_muted || mutes.get(&id).copied().unwrap_or(false);
            if muted {
                0.0
            } else {
                let vol = volumes.get(&id).copied().unwrap_or(1.0);
                (raw * vol * mix).clamp(0.0, 1.5)
            }
        };

        let game = scale(ChannelId::Game, sub[0], game_mix);
        let chat = scale(ChannelId::Chat, sub[1], chat_mix_gain);
        let media = scale(ChannelId::Media, sub[2], 1.0);
        let aux = scale(ChannelId::Aux, sub[3], 1.0);
        let master = if master_muted {
            0.0
        } else {
            (game.max(chat).max(media).max(aux) * master_vol).clamp(0.0, 1.5)
        };
        let mic = if mutes.get(&ChannelId::Mic).copied().unwrap_or(false) {
            0.0
        } else {
            let vol = volumes.get(&ChannelId::Mic).copied().unwrap_or(1.0);
            (mic_level * vol).clamp(0.0, 1.5)
        };

        [master, game, chat, media, aux, mic]
    }
}

/// Heuristic default channel classification for a newly seen audio app.
pub fn classify_app(display_name: &str, app_path: &str) -> ChannelId {
    let text = format!("{display_name} {app_path}").to_ascii_lowercase();
    if [
        "discord",
        "teams",
        "zoom",
        "slack",
        "skype",
        "mumble",
        "ventrilo",
        "teamspeak",
    ]
    .iter()
    .any(|k| text.contains(k))
    {
        ChannelId::Chat
    } else if [
        "spotify", "music", "vlc", "chrome", "firefox", "msedge", "edge", "brave", "opera", "mpv",
        "foobar", "tidal", "youtube",
    ]
    .iter()
    .any(|k| text.contains(k))
    {
        ChannelId::Media
    } else if [
        "steam",
        "epic",
        "game",
        "riot",
        "valorant",
        "counter",
        "cs2",
        "minecraft",
    ]
    .iter()
    .any(|k| text.contains(k))
    {
        ChannelId::Game
    } else {
        ChannelId::Aux
    }
}

/// Returns a compact friendly name for a Windows audio endpoint, matching `WinUI`'s naming:
/// `"Headphones (Nothing Headphone (a))"` -> `"Nothing Headphone (a)"`.
pub fn compact_device_name(name: &str) -> String {
    let trimmed = name.trim();
    if let Some((prefix, rest)) = trimmed.split_once(" (") {
        let p = prefix.trim();
        let inside = rest.strip_suffix(')').unwrap_or(rest).trim();
        if matches!(
            p.to_ascii_lowercase().as_str(),
            "speakers" | "headphones" | "headset" | "microphone"
        ) && !inside.is_empty()
        {
            return inside.to_owned();
        }
        if !p.is_empty() {
            return p.to_owned();
        }
    }
    trimmed.to_owned()
}

struct AudioRenderSink(AudioRenderStream);

impl PcmSink for AudioRenderSink {
    fn push_samples(&mut self, samples: &[f32]) -> Result<(), String> {
        self.0.push_samples(samples).map_err(|e| e.to_string())
    }
}

struct AudioCaptureSource(AudioCaptureStream);

impl PcmSource for AudioCaptureSource {
    fn drain_samples(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        self.0.drain_samples(out);
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct LiveDspParams {
    pub playback: [ChannelPageConfig; 4],
    pub mic: MicPageConfig,
    pub revision: u64,
}

/// Shared handle to push live EQ / Spatial / Boost / Smart Volume / Mic DSP updates
/// directly to the real-time audio bridge threads with zero UI blocking.
#[derive(Clone)]
pub struct LiveDspHandle {
    inner: Arc<Mutex<LiveDspParams>>,
}

impl LiveDspHandle {
    pub fn from_config(config: &GpuiConfig) -> Self {
        let params = LiveDspParams {
            playback: [
                config
                    .playback_pages
                    .get(&ChannelId::Game)
                    .cloned()
                    .unwrap_or_default(),
                config
                    .playback_pages
                    .get(&ChannelId::Chat)
                    .cloned()
                    .unwrap_or_default(),
                config
                    .playback_pages
                    .get(&ChannelId::Media)
                    .cloned()
                    .unwrap_or_default(),
                config
                    .playback_pages
                    .get(&ChannelId::Aux)
                    .cloned()
                    .unwrap_or_default(),
            ],
            mic: config.mic_page.clone(),
            revision: 1,
        };
        Self {
            inner: Arc::new(Mutex::new(params)),
        }
    }

    pub fn sync_from_config(&self, config: &GpuiConfig) {
        if let Ok(mut g) = self.inner.lock() {
            g.playback[0] = config
                .playback_pages
                .get(&ChannelId::Game)
                .cloned()
                .unwrap_or_default();
            g.playback[1] = config
                .playback_pages
                .get(&ChannelId::Chat)
                .cloned()
                .unwrap_or_default();
            g.playback[2] = config
                .playback_pages
                .get(&ChannelId::Media)
                .cloned()
                .unwrap_or_default();
            g.playback[3] = config
                .playback_pages
                .get(&ChannelId::Aux)
                .cloned()
                .unwrap_or_default();
            g.mic = config.mic_page.clone();
            g.revision = g.revision.wrapping_add(1);
        }
    }
}

fn to_parametric_eq(cfg: &ChannelPageConfig) -> ParametricEq {
    let mut bands = Vec::with_capacity(5);
    for (i, b) in cfg.bands.iter().enumerate() {
        let kind = match i {
            0 => FilterKind::LowShelf,
            4 => FilterKind::HighShelf,
            _ => FilterKind::Peaking,
        };
        bands.push(EqBand::new(i as u8, kind, b.freq_hz, b.gain_db, b.q));
    }
    ParametricEq {
        enabled: cfg.eq_enabled,
        bands,
        ..ParametricEq::default()
    }
}

fn to_mic_dsp_config(cfg: &MicPageConfig) -> MicDspConfig {
    let mut out = MicDspConfig::default();
    out.noise_cancellation.enabled = cfg.nc_enabled;
    out.noise_cancellation.intensity = cfg.nc_strength;
    out.noise_gate.enabled = cfg.gate_enabled;
    out.noise_gate.threshold_db = cfg.gate_threshold_db;
    out.compressor.enabled = cfg.compressor_enabled;
    out.compressor.threshold_db = -6.0 - cfg.compressor_level.clamp(0.0, 1.0) * 30.0;
    out.compressor.ratio = 1.5 + cfg.compressor_level.clamp(0.0, 1.0) * 6.5;
    out
}

fn make_channel_dsp_hook(handle: LiveDspHandle) -> ChannelDspHook {
    let mut eq_procs = [
        ParametricEqProcessor::new(48_000, 2).ok(),
        ParametricEqProcessor::new(48_000, 2).ok(),
        ParametricEqProcessor::new(48_000, 2).ok(),
        ParametricEqProcessor::new(48_000, 2).ok(),
    ];
    let mut spatial_procs = [
        SpatialProcessor::new(),
        SpatialProcessor::new(),
        SpatialProcessor::new(),
        SpatialProcessor::new(),
    ];
    let mut smart_procs = [
        SmartVolumeProcessor::new(48_000),
        SmartVolumeProcessor::new(48_000),
        SmartVolumeProcessor::new(48_000),
        SmartVolumeProcessor::new(48_000),
    ];
    let mut cached = LiveDspParams::default();
    let mut last_rev = 0_u64;

    Box::new(move |vch: RustMixChannel, samples: &mut [f32]| {
        let slot = match vch {
            RustMixChannel::Game => 0,
            RustMixChannel::Chat => 1,
            RustMixChannel::Media => 2,
            RustMixChannel::Aux => 3,
            RustMixChannel::Mic => return,
        };
        if let Ok(guard) = handle.inner.try_lock()
            && guard.revision != last_rev
        {
            cached = guard.clone();
            last_rev = guard.revision;
            for (i, proc_opt) in eq_procs.iter_mut().enumerate() {
                if let Some(p) = proc_opt.as_mut() {
                    p.update_params(&to_parametric_eq(&cached.playback[i]));
                }
            }
        }
        let cfg = &cached.playback[slot];
        if cfg.eq_enabled
            && let Some(p) = eq_procs[slot].as_mut()
        {
            p.process_interleaved(samples);
        }
        if cfg.spatial_enabled {
            let sp = SpatialAudio {
                enabled: true,
                mode: match cfg.spatial_target {
                    SpatialTarget::Headphones => SpatialMode::Headphone,
                    SpatialTarget::Speakers => SpatialMode::Speaker,
                },
                tuning: cfg.spatial_immersion,
                distance: cfg.spatial_distance,
            };
            spatial_procs[slot].process_stereo(samples, &sp);
        }
        if cfg.boost_enabled && cfg.boost_db > 0.01 {
            let boost = VolumeBoost {
                enabled: true,
                gain_db: cfg.boost_db,
            };
            apply_volume_boost(samples, &boost);
        }
        if cfg.smart_vol_enabled {
            let sv = SmartVolume {
                enabled: true,
                amount: cfg.smart_vol_level,
                ..SmartVolume::default()
            };
            smart_procs[slot].process(samples, &sv);
        }
    })
}

fn make_mic_dsp_hook(handle: LiveDspHandle) -> MicDspHook {
    let mut chain = MicDspChain::new(48_000, &MicDspConfig::default()).ok();
    let mut last_rev = 0_u64;

    Box::new(move |samples: &mut [f32]| {
        if let Ok(guard) = handle.inner.try_lock()
            && guard.revision != last_rev
        {
            last_rev = guard.revision;
            chain = MicDspChain::new(48_000, &to_mic_dsp_config(&guard.mic)).ok();
        }
        if let Some(c) = chain.as_mut() {
            c.process_buffer(samples);
        }
    })
}

/// Starts the loopback USB/IP virtual audio host and attaches the 5 `RustMix` virtual devices
/// (`Game`, `Chat`, `Media`, `Aux`, `Mic`), applying saved gains AND live DSP hooks BEFORE rendering begins.
pub fn start_virtual_host(
    volumes: &HashMap<ChannelId, f32>,
    mutes: &HashMap<ChannelId, bool>,
    chat_mix: f32,
    preferred_output_id: Option<&str>,
    preferred_mic_id: Option<&str>,
    dsp_handle: LiveDspHandle,
) -> Result<VirtualAudioHost, String> {
    let sink = AudioRenderStream::open_physical(preferred_output_id)
        .ok()
        .map(|s| Box::new(AudioRenderSink(s)) as Box<dyn PcmSink>);
    let source = AudioCaptureStream::open(preferred_mic_id)
        .ok()
        .map(|s| Box::new(AudioCaptureSource(s)) as Box<dyn PcmSource>);

    let ch_hook = make_channel_dsp_hook(dsp_handle.clone());
    let mic_hook = make_mic_dsp_hook(dsp_handle);

    let host = VirtualAudioHost::start(
        HostConfig::default(),
        sink,
        source,
        Some(ch_hook),
        Some(mic_hook),
    )
    .map_err(|e| e.to_string())?;
    sync_virtual_host_gains(&host, volumes, mutes, chat_mix);
    Ok(host)
}

/// Pushes current mixer volumes, mutes, and `ChatMix` balance to the live virtual bridge.
pub fn sync_virtual_host_gains(
    host: &VirtualAudioHost,
    volumes: &HashMap<ChannelId, f32>,
    mutes: &HashMap<ChannelId, bool>,
    chat_mix: f32,
) {
    let ctrl = host.controls();
    ctrl.set_master_gain(volumes.get(&ChannelId::Master).copied().unwrap_or(1.0));
    ctrl.set_master_mute(mutes.get(&ChannelId::Master).copied().unwrap_or(false));
    for (id, vch) in [
        (ChannelId::Game, RustMixChannel::Game),
        (ChannelId::Chat, RustMixChannel::Chat),
        (ChannelId::Media, RustMixChannel::Media),
        (ChannelId::Aux, RustMixChannel::Aux),
        (ChannelId::Mic, RustMixChannel::Mic),
    ] {
        ctrl.set_channel_gain(vch, volumes.get(&id).copied().unwrap_or(1.0));
        ctrl.set_channel_mute(vch, mutes.get(&id).copied().unwrap_or(false));
    }
    ctrl.set_chatmix_balance(chat_mix);
}

/// Returns physical (non-virtual) playback devices suitable for channel output dropdowns.
pub fn physical_devices(devices: &[AudioDevice]) -> Vec<AudioDevice> {
    devices
        .iter()
        .filter(|d| !is_virtual_device_name(&d.name))
        .cloned()
        .collect()
}

/// Helper to spawn and initialize the dedicated WASAPI thread.
pub fn spawn_wasapi() -> Result<WasapiThread, String> {
    WasapiThread::spawn().map_err(|e| e.to_string())
}

/// Applies the effective volume/mute for all sessions currently assigned to `channel`.
pub fn apply_channel_to_sessions(
    audio: &WasapiThread,
    channel: ChannelId,
    sessions: &[AudioSession],
    assignments: &HashMap<String, ChannelId>,
    volumes: &HashMap<ChannelId, f32>,
    mutes: &HashMap<ChannelId, bool>,
    chat_mix: f32,
    ramp: f32,
) {
    let master_vol = volumes.get(&ChannelId::Master).copied().unwrap_or(1.0);
    let master_muted = mutes.get(&ChannelId::Master).copied().unwrap_or(false);
    let (game_mix, chat_mix_gain) = rustmix_core::ChatMix::new(chat_mix).gains();

    let targets: &[ChannelId] = if channel == ChannelId::Master {
        &[
            ChannelId::Game,
            ChannelId::Chat,
            ChannelId::Media,
            ChannelId::Aux,
        ]
    } else {
        std::slice::from_ref(&channel)
    };

    for &ch in targets {
        let ch_vol = volumes.get(&ch).copied().unwrap_or(1.0);
        let ch_muted = master_muted || mutes.get(&ch).copied().unwrap_or(false);
        let mix_gain = match ch {
            ChannelId::Game => game_mix,
            ChannelId::Chat => chat_mix_gain,
            _ => 1.0,
        };
        let eff = (ch_vol * master_vol * mix_gain * ramp).clamp(0.0, 1.0);
        let muted = ch_muted || mix_gain <= f32::EPSILON;
        for s in sessions {
            let key = if s.app_path.is_empty() {
                s.display_name.trim().to_ascii_lowercase()
            } else {
                s.app_path.trim().to_ascii_lowercase()
            };
            let assigned = assignments
                .get(&key)
                .copied()
                .or_else(|| {
                    let short = clean_display_name(&s.display_name).to_ascii_lowercase();
                    assignments.get(&short).copied()
                })
                .unwrap_or_else(|| classify_app(&s.display_name, &s.app_path));
            if assigned == ch {
                let _ = audio.set_session_volume(&s.id, eff);
                let _ = audio.set_session_mute(&s.id, muted);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_dsp_hook_measurably_boosts_1khz_sine_when_eq_enabled() {
        let mut cfg = GpuiConfig::default();
        let game = cfg.playback_pages.entry(ChannelId::Game).or_default();
        game.eq_enabled = true;
        game.bands[2].freq_hz = 1_000.0;
        game.bands[2].gain_db = 9.0;
        game.bands[2].q = 1.0;

        let handle = LiveDspHandle::from_config(&cfg);
        let mut hook = make_channel_dsp_hook(handle);

        // Generate 4800 stereo frames (100 ms) of 1 kHz sine at 0.1 amplitude.
        let frames = 4_800_usize;
        let mut dry = vec![0.0_f32; frames * 2];
        for i in 0..frames {
            let s = 0.1 * (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / 48_000.0).sin();
            dry[i * 2] = s;
            dry[i * 2 + 1] = s;
        }
        let mut wet = dry.clone();
        hook(RustMixChannel::Game, &mut wet);

        // Measure steady-state RMS over the second half.
        let rms = |buf: &[f32]| -> f32 {
            let half = &buf[buf.len() / 2..];
            (half.iter().map(|x| x * x).sum::<f32>() / half.len() as f32).sqrt()
        };
        let ratio = rms(&wet) / rms(&dry);
        assert!(
            ratio > 2.2,
            "expected +9 dB EQ boost (~2.8x RMS), got ratio {ratio:.2}x"
        );
    }
}
