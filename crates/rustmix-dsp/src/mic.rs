//! Microphone DSP processing chain for `RustMix` (RMX-6).
//!
//! Pure, deterministic buffer processing with no Windows COM or device handles.
//!
//! Pipeline order:
//! 1. Input gain
//! 2. Noise cancellation (pluggable `NoiseSuppressor`; ships with a real-time
//!    adaptive broadband suppressor ready to be swapped for an `RNNoise` backend)
//! 3. Background noise reduction (stationary noise-floor tracking)
//! 4. Impact / transient noise reduction (sharp click/bump attenuation)
//! 5. Noise gate with optional automatic threshold + hysteresis
//! 6. Voice compressor with soft knee + makeup gain
//! 7. Safety peak limiter (-0.5 dBFS ceiling)
//!
//! Note on virtual microphone output: routing processed audio directly into
//! other Windows apps (Discord, games, etc.) requires a signed virtual audio
//! capture driver, which is Phase 2 per RMX-1. Within Phase 1, the processed
//! signal can be auditioned locally using [`MicTestRecorder`].

use serde::{Deserialize, Serialize};

use crate::DspError;

const MIN_DB: f32 = -96.0;
const SAFETY_CEILING_DB: f32 = -0.5;

/// Convert a linear amplitude to decibels (clamped at [`MIN_DB`]).
pub fn linear_to_db(linear: f32) -> f32 {
    if linear <= 0.0 {
        return MIN_DB;
    }
    (20.0 * linear.log10()).max(MIN_DB)
}

/// Convert decibels to a linear amplitude multiplier.
pub fn db_to_linear(db: f32) -> f32 {
    if db <= MIN_DB {
        return 0.0;
    }
    10.0_f32.powf(db / 20.0)
}

/// One-pole smoothing step using fused multiply-add.
#[inline]
fn smooth(prev: f32, target: f32, coeff: f32) -> f32 {
    (1.0 - coeff).mul_add(target, coeff * prev)
}

/// Compute smoothing coefficient for a one-pole envelope follower.
fn time_coeff(ms: f32, sample_rate: f32) -> f32 {
    if ms <= 0.0 || sample_rate <= 0.0 {
        return 0.0;
    }
    let seconds = ms / 1000.0;
    (-1.0 / (seconds * sample_rate)).exp()
}

/// Settings for the voice noise cancellation stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoiseCancellationConfig {
    pub enabled: bool,
    /// Suppression strength in `0.0..=1.0`.
    pub intensity: f32,
}

impl Default for NoiseCancellationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            intensity: 0.5,
        }
    }
}

/// Settings for stationary background noise reduction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundReductionConfig {
    pub enabled: bool,
    /// Reduction strength in `0.0..=1.0`.
    pub amount: f32,
}

impl Default for BackgroundReductionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            amount: 0.4,
        }
    }
}

/// Settings for transient / impact noise reduction (keyboard clicks, bumps).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImpactReductionConfig {
    pub enabled: bool,
    /// Reduction strength in `0.0..=1.0`.
    pub amount: f32,
    /// Crest sensitivity in `0.0..=1.0` controlling how aggressively spikes trigger reduction.
    pub sensitivity: f32,
}

impl Default for ImpactReductionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            amount: 0.5,
            sensitivity: 0.5,
        }
    }
}

/// Settings for the microphone noise gate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoiseGateConfig {
    pub enabled: bool,
    /// Automatically follow the estimated ambient noise floor.
    pub auto_threshold: bool,
    /// Manual threshold in dBFS (used when `auto_threshold` is `false`).
    pub threshold_db: f32,
    /// Headroom added above the noise floor when `auto_threshold` is `true`.
    pub auto_margin_db: f32,
    /// Close hysteresis below the open threshold, in dB.
    pub hysteresis_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
    /// Maximum attenuation when closed, in negative dB (e.g. `-48.0`).
    pub range_db: f32,
}

impl Default for NoiseGateConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_threshold: true,
            threshold_db: -42.0,
            auto_margin_db: 10.0,
            hysteresis_db: 4.0,
            attack_ms: 4.0,
            hold_ms: 120.0,
            release_ms: 140.0,
            range_db: -48.0,
        }
    }
}

/// Settings for the voice compressor stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompressorConfig {
    pub enabled: bool,
    pub threshold_db: f32,
    /// Compression ratio (e.g. `3.0` for 3:1).
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_gain_db: f32,
}

impl Default for CompressorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_db: -20.0,
            ratio: 3.0,
            knee_db: 6.0,
            attack_ms: 8.0,
            release_ms: 110.0,
            makeup_gain_db: 3.0,
        }
    }
}

/// Complete configuration for the microphone DSP chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicDspConfig {
    /// Pre-processing input gain in dB (`-24.0..=24.0`).
    pub input_gain_db: f32,
    pub muted: bool,
    pub noise_cancellation: NoiseCancellationConfig,
    pub background_reduction: BackgroundReductionConfig,
    pub impact_reduction: ImpactReductionConfig,
    pub noise_gate: NoiseGateConfig,
    pub compressor: CompressorConfig,
}

impl Default for MicDspConfig {
    fn default() -> Self {
        Self {
            input_gain_db: 0.0,
            muted: false,
            noise_cancellation: NoiseCancellationConfig::default(),
            background_reduction: BackgroundReductionConfig::default(),
            impact_reduction: ImpactReductionConfig::default(),
            noise_gate: NoiseGateConfig::default(),
            compressor: CompressorConfig::default(),
        }
    }
}

impl MicDspConfig {
    /// Return a copy with all parameters clamped to safe operational ranges.
    #[must_use]
    pub fn sanitized(&self) -> Self {
        let mut out = self.clone();
        out.input_gain_db = out.input_gain_db.clamp(-24.0, 24.0);
        out.noise_cancellation.intensity = out.noise_cancellation.intensity.clamp(0.0, 1.0);
        out.background_reduction.amount = out.background_reduction.amount.clamp(0.0, 1.0);
        out.impact_reduction.amount = out.impact_reduction.amount.clamp(0.0, 1.0);
        out.impact_reduction.sensitivity = out.impact_reduction.sensitivity.clamp(0.0, 1.0);
        out.noise_gate.threshold_db = out.noise_gate.threshold_db.clamp(-80.0, 0.0);
        out.noise_gate.auto_margin_db = out.noise_gate.auto_margin_db.clamp(0.0, 30.0);
        out.noise_gate.hysteresis_db = out.noise_gate.hysteresis_db.clamp(0.0, 18.0);
        out.noise_gate.attack_ms = out.noise_gate.attack_ms.clamp(0.1, 100.0);
        out.noise_gate.hold_ms = out.noise_gate.hold_ms.clamp(0.0, 1000.0);
        out.noise_gate.release_ms = out.noise_gate.release_ms.clamp(1.0, 1500.0);
        out.noise_gate.range_db = out.noise_gate.range_db.clamp(MIN_DB, 0.0);
        out.compressor.threshold_db = out.compressor.threshold_db.clamp(-60.0, 0.0);
        out.compressor.ratio = out.compressor.ratio.clamp(1.0, 20.0);
        out.compressor.knee_db = out.compressor.knee_db.clamp(0.0, 24.0);
        out.compressor.attack_ms = out.compressor.attack_ms.clamp(0.1, 200.0);
        out.compressor.release_ms = out.compressor.release_ms.clamp(5.0, 2000.0);
        out.compressor.makeup_gain_db = out.compressor.makeup_gain_db.clamp(-12.0, 24.0);
        out
    }
}

/// Real-time telemetry emitted by [`MicDspChain`] for UI meters and diagnostics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicMeters {
    pub input_peak_db: f32,
    pub input_rms_db: f32,
    pub output_peak_db: f32,
    pub output_rms_db: f32,
    pub noise_floor_db: f32,
    pub effective_gate_threshold_db: f32,
    pub gate_open: bool,
    pub compressor_gain_reduction_db: f32,
}

impl Default for MicMeters {
    fn default() -> Self {
        Self {
            input_peak_db: MIN_DB,
            input_rms_db: MIN_DB,
            output_peak_db: MIN_DB,
            output_rms_db: MIN_DB,
            noise_floor_db: -60.0,
            effective_gate_threshold_db: -50.0,
            gate_open: false,
            compressor_gain_reduction_db: 0.0,
        }
    }
}

/// Pluggable noise suppressor interface.
///
/// The default [`AdaptiveNoiseSuppressor`] runs in pure Rust with zero external
/// model dependencies; an `RNNoise`-based implementation (e.g. via `nnnoiseless`)
/// can be plugged in behind this trait without changing the rest of the chain.
pub trait NoiseSuppressor: Send {
    fn process_sample(&mut self, sample: f32, intensity: f32, noise_floor: f32) -> f32;
    fn reset(&mut self);
}

/// Zero-dependency adaptive noise suppressor that tracks short-term energy
/// against the estimated noise floor and smoothly attenuates low-SNR segments.
#[derive(Debug, Default)]
pub struct AdaptiveNoiseSuppressor {
    envelope: f32,
    gain: f32,
}

impl AdaptiveNoiseSuppressor {
    pub const fn new() -> Self {
        Self {
            envelope: 0.0,
            gain: 1.0,
        }
    }
}

impl NoiseSuppressor for AdaptiveNoiseSuppressor {
    fn process_sample(&mut self, sample: f32, intensity: f32, noise_floor: f32) -> f32 {
        let abs = sample.abs();
        let env_coeff = if abs > self.envelope { 0.85 } else { 0.995 };
        self.envelope = smooth(self.envelope, abs, env_coeff);

        let floor = noise_floor.max(1e-5);
        let snr = self.envelope / floor;
        let strength = intensity.clamp(0.0, 1.0);
        // Scale SNR knee with intensity so high strength aggressively attenuates
        // stationary fan/hum noise while keeping clear speech open.
        let knee_low = strength.mul_add(1.4, 1.0);
        let knee_span = strength.mul_add(1.8, 2.5);
        let speech_prob = ((snr - knee_low) / knee_span).clamp(0.0, 1.0);
        let min_gain = 0.97_f32.mul_add(-strength, 1.0);
        let target_gain = (1.0 - min_gain).mul_add(speech_prob, min_gain);
        let c = if target_gain > self.gain { 0.72 } else { 0.992 };
        self.gain = smooth(self.gain, target_gain, c);
        sample * self.gain
    }

    fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain = 1.0;
    }
}

/// Precomputed per-config DSP coefficients so `process_buffer` performs zero
/// `exp()` or `powf()` calls inside the per-sample inner loop.
#[derive(Debug, Clone, Copy)]
struct MicDspCoeffs {
    input_gain: f32,
    ceiling: f32,
    bg_env_c: f32,
    floor_down_c: f32,
    floor_up_c: f32,
    floor_min: f32,
    floor_max: f32,
    bg_att_c: f32,
    bg_rel_c: f32,
    bg_open_low: f32,
    bg_min_gain: f32,
    impact_fast_c: f32,
    impact_slow_c: f32,
    impact_att_c: f32,
    impact_rel_c: f32,
    impact_crest_threshold: f32,
    gate_env_att_c: f32,
    gate_env_rel_c: f32,
    gate_att_c: f32,
    gate_rel_c: f32,
    gate_floor_gain: f32,
    gate_hold_samples: u32,
    comp_att_c: f32,
    comp_rel_c: f32,
    comp_makeup_db: f32,
}

impl MicDspCoeffs {
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn from_config(sample_rate: u32, cfg: &MicDspConfig) -> Self {
        let sr = sample_rate as f32;
        let bg_amt = cfg.background_reduction.amount;
        Self {
            input_gain: db_to_linear(cfg.input_gain_db),
            ceiling: db_to_linear(SAFETY_CEILING_DB),
            bg_env_c: time_coeff(12.0, sr),
            floor_down_c: time_coeff(40.0, sr),
            floor_up_c: time_coeff(900.0, sr),
            floor_min: db_to_linear(-80.0),
            floor_max: db_to_linear(-20.0),
            bg_att_c: time_coeff(6.0, sr),
            bg_rel_c: time_coeff(45.0, sr),
            bg_open_low: bg_amt.mul_add(1.3, 1.15),
            bg_min_gain: 0.94_f32.mul_add(-bg_amt, 1.0),
            impact_fast_c: time_coeff(0.8, sr),
            impact_slow_c: time_coeff(35.0, sr),
            impact_att_c: time_coeff(0.5, sr),
            impact_rel_c: time_coeff(30.0, sr),
            impact_crest_threshold: 2.5_f32.mul_add(-cfg.impact_reduction.sensitivity, 4.5),
            gate_env_att_c: time_coeff(1.0, sr),
            gate_env_rel_c: time_coeff(45.0, sr),
            gate_att_c: time_coeff(cfg.noise_gate.attack_ms, sr),
            gate_rel_c: time_coeff(cfg.noise_gate.release_ms, sr),
            gate_floor_gain: db_to_linear(cfg.noise_gate.range_db),
            gate_hold_samples: (cfg.noise_gate.hold_ms * sr / 1000.0) as u32,
            comp_att_c: time_coeff(cfg.compressor.attack_ms, sr),
            comp_rel_c: time_coeff(cfg.compressor.release_ms, sr),
            comp_makeup_db: cfg.compressor.makeup_gain_db,
        }
    }
}

/// Stateful mono microphone DSP processing chain.
pub struct MicDspChain {
    sample_rate: u32,
    config: MicDspConfig,
    coeffs: MicDspCoeffs,
    noise_suppressor: Box<dyn NoiseSuppressor>,
    bg_env: f32,
    noise_floor: f32,
    bg_gain: f32,
    impact_fast_env: f32,
    impact_slow_env: f32,
    impact_gain: f32,
    gate_env: f32,
    gate_gain: f32,
    gate_hold_remaining: u32,
    gate_open: bool,
    comp_env: f32,
    comp_gain_db: f32,
    meters: MicMeters,
}

impl MicDspChain {
    /// Create a new microphone DSP chain for the given `sample_rate` (Hz).
    pub fn new(sample_rate: u32, config: &MicDspConfig) -> Result<Self, DspError> {
        Self::with_suppressor(
            sample_rate,
            config,
            Box::new(AdaptiveNoiseSuppressor::new()),
        )
    }

    /// Create a chain with a custom [`NoiseSuppressor`] implementation (e.g. `RNNoise`).
    pub fn with_suppressor(
        sample_rate: u32,
        config: &MicDspConfig,
        noise_suppressor: Box<dyn NoiseSuppressor>,
    ) -> Result<Self, DspError> {
        if !(8_000..=192_000).contains(&sample_rate) {
            return Err(DspError::InvalidSampleRate(sample_rate));
        }

        let sanitized = config.sanitized();
        let coeffs = MicDspCoeffs::from_config(sample_rate, &sanitized);
        Ok(Self {
            sample_rate,
            config: sanitized,
            coeffs,
            noise_suppressor,
            bg_env: 0.0,
            noise_floor: db_to_linear(-60.0),
            bg_gain: 1.0,
            impact_fast_env: 0.0,
            impact_slow_env: 0.0,
            impact_gain: 1.0,
            gate_env: 0.0,
            gate_gain: 1.0,
            gate_hold_remaining: 0,
            gate_open: false,
            comp_env: 0.0,
            comp_gain_db: 0.0,
            meters: MicMeters::default(),
        })
    }

    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub const fn config(&self) -> &MicDspConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: &MicDspConfig) {
        self.config = config.sanitized();
        self.coeffs = MicDspCoeffs::from_config(self.sample_rate, &self.config);
    }

    pub const fn meters(&self) -> MicMeters {
        self.meters
    }

    /// Clear all internal envelopes and reset telemetry.
    pub fn reset(&mut self) {
        self.noise_suppressor.reset();
        self.bg_env = 0.0;
        self.noise_floor = db_to_linear(-60.0);
        self.bg_gain = 1.0;
        self.impact_fast_env = 0.0;
        self.impact_slow_env = 0.0;
        self.impact_gain = 1.0;
        self.gate_env = 0.0;
        self.gate_gain = 1.0;
        self.gate_hold_remaining = 0;
        self.gate_open = false;
        self.comp_env = 0.0;
        self.comp_gain_db = 0.0;
        self.meters = MicMeters::default();
    }

    #[inline]
    fn apply_background_reduction(&mut self, x: f32) -> f32 {
        if !self.config.background_reduction.enabled
            || self.config.background_reduction.amount <= 0.0
        {
            return x;
        }
        let floor = self.noise_floor.max(1e-5);
        let ratio = self.bg_env / floor;
        let open_factor = ((ratio - self.coeffs.bg_open_low) / 2.6).clamp(0.0, 1.0);
        let min_gain = self.coeffs.bg_min_gain;
        let target = (1.0 - min_gain).mul_add(open_factor, min_gain);
        let c = if target > self.bg_gain {
            self.coeffs.bg_att_c
        } else {
            self.coeffs.bg_rel_c
        };
        self.bg_gain = smooth(self.bg_gain, target, c);
        x * self.bg_gain
    }

    #[inline]
    fn apply_impact_reduction(&mut self, x: f32) -> f32 {
        if !self.config.impact_reduction.enabled || self.config.impact_reduction.amount <= 0.0 {
            return x;
        }
        let abs_post_bg = x.abs();
        self.impact_fast_env = smooth(self.impact_fast_env, abs_post_bg, self.coeffs.impact_fast_c);
        self.impact_slow_env = smooth(self.impact_slow_env, abs_post_bg, self.coeffs.impact_slow_c);

        let crest_threshold = self.coeffs.impact_crest_threshold;
        let crest = self.impact_fast_env / self.impact_slow_env.max(1e-4);
        let target = if crest > crest_threshold && self.impact_fast_env > 0.05 {
            let excess = ((crest - crest_threshold) / crest_threshold).clamp(0.0, 1.0);
            (excess * self.config.impact_reduction.amount).mul_add(-0.85, 1.0)
        } else {
            1.0
        };
        let c = if target < self.impact_gain {
            self.coeffs.impact_att_c
        } else {
            self.coeffs.impact_rel_c
        };
        self.impact_gain = smooth(self.impact_gain, target, c);
        x * self.impact_gain
    }

    #[inline]
    fn apply_noise_gate(&mut self, x: f32, detect_abs: f32, effective_threshold_db: f32) -> f32 {
        if !self.config.noise_gate.enabled {
            self.gate_open = true;
            self.gate_gain = 1.0;
            return x;
        }
        // Peak-responsive envelope driven by pre-suppression input so speech
        // always opens the gate reliably even when NC is at 100%.
        let gate_env_c = if detect_abs > self.gate_env {
            self.coeffs.gate_env_att_c
        } else {
            self.coeffs.gate_env_rel_c
        };
        self.gate_env = smooth(self.gate_env, detect_abs, gate_env_c);
        let level_db = linear_to_db(self.gate_env);
        let close_db = effective_threshold_db - self.config.noise_gate.hysteresis_db;

        if level_db >= effective_threshold_db {
            self.gate_open = true;
            self.gate_hold_remaining = self.coeffs.gate_hold_samples;
        } else if self.gate_open && level_db < close_db {
            if self.gate_hold_remaining > 0 {
                self.gate_hold_remaining -= 1;
            } else {
                self.gate_open = false;
            }
        }

        let target_gain = if self.gate_open {
            1.0
        } else {
            self.coeffs.gate_floor_gain
        };
        let c = if target_gain > self.gate_gain {
            self.coeffs.gate_att_c
        } else {
            self.coeffs.gate_rel_c
        };
        self.gate_gain = smooth(self.gate_gain, target_gain, c);
        x * self.gate_gain
    }

    #[inline]
    fn apply_compressor(&mut self, x: f32) -> (f32, f32) {
        if !self.config.compressor.enabled {
            self.comp_gain_db = 0.0;
            return (x, 0.0);
        }
        let env_abs = x.abs();
        let c = if env_abs > self.comp_env {
            self.coeffs.comp_att_c
        } else {
            self.coeffs.comp_rel_c
        };
        self.comp_env = smooth(self.comp_env, env_abs, c);

        let level_db = linear_to_db(self.comp_env);
        let target_gr_db = compute_compressor_gain_db(
            level_db,
            self.config.compressor.threshold_db,
            self.config.compressor.ratio,
            self.config.compressor.knee_db,
        );
        self.comp_gain_db = target_gr_db;
        let total_gain = db_to_linear(target_gr_db + self.coeffs.comp_makeup_db);
        (x * total_gain, target_gr_db)
    }

    /// Process a buffer of mono `f32` samples in-place and update [`MicMeters`].
    #[allow(clippy::cast_precision_loss)]
    pub fn process_buffer(&mut self, samples: &mut [f32]) {
        if samples.is_empty() {
            return;
        }

        let input_gain = self.coeffs.input_gain;
        let ceiling = self.coeffs.ceiling;
        let bg_env_c = self.coeffs.bg_env_c;
        let floor_down_c = self.coeffs.floor_down_c;
        let floor_up_c = self.coeffs.floor_up_c;
        let floor_min = self.coeffs.floor_min;
        let floor_max = self.coeffs.floor_max;
        let nc_on = self.config.noise_cancellation.enabled
            && self.config.noise_cancellation.intensity > 0.0;
        let nc_intensity = self.config.noise_cancellation.intensity;

        let mut in_peak = 0.0_f32;
        let mut in_sq_sum = 0.0_f32;
        let mut out_peak = 0.0_f32;
        let mut out_sq_sum = 0.0_f32;
        let mut worst_gr_db = 0.0_f32;

        let effective_threshold_db = if self.config.noise_gate.auto_threshold {
            (linear_to_db(self.noise_floor) + self.config.noise_gate.auto_margin_db)
                .clamp(-75.0, -12.0)
        } else {
            self.config.noise_gate.threshold_db
        };

        if self.config.muted {
            for sample in samples.iter_mut() {
                let raw = *sample;
                in_peak = in_peak.max(raw.abs());
                in_sq_sum = raw.mul_add(raw, in_sq_sum);
                *sample = 0.0;
            }
        } else {
            for sample in samples.iter_mut() {
                let raw = *sample;
                in_peak = in_peak.max(raw.abs());
                in_sq_sum = raw.mul_add(raw, in_sq_sum);

                let mut x = raw * input_gain;
                let pre_suppression_abs = x.abs();
                self.bg_env = smooth(self.bg_env, pre_suppression_abs, bg_env_c);
                let floor_c = if self.bg_env < self.noise_floor {
                    floor_down_c
                } else {
                    floor_up_c
                };
                self.noise_floor =
                    smooth(self.noise_floor, self.bg_env, floor_c).clamp(floor_min, floor_max);

                if nc_on {
                    x = self
                        .noise_suppressor
                        .process_sample(x, nc_intensity, self.noise_floor);
                }

                x = self.apply_background_reduction(x);
                x = self.apply_impact_reduction(x);
                x = self.apply_noise_gate(x, pre_suppression_abs, effective_threshold_db);
                let (compressed, gr_db) = self.apply_compressor(x);
                worst_gr_db = worst_gr_db.min(gr_db);
                x = compressed.clamp(-ceiling, ceiling);

                out_peak = out_peak.max(x.abs());
                out_sq_sum = x.mul_add(x, out_sq_sum);
                *sample = x;
            }
        }

        let len = samples.len() as f32;
        self.meters = MicMeters {
            input_peak_db: linear_to_db(in_peak),
            input_rms_db: linear_to_db((in_sq_sum / len).sqrt()),
            output_peak_db: linear_to_db(out_peak),
            output_rms_db: linear_to_db((out_sq_sum / len).sqrt()),
            noise_floor_db: linear_to_db(self.noise_floor),
            effective_gate_threshold_db: effective_threshold_db,
            gate_open: self.gate_open,
            compressor_gain_reduction_db: worst_gr_db,
        };
    }
}

/// Compute soft-knee compressor gain (always `<= 0.0` dB).
fn compute_compressor_gain_db(level_db: f32, threshold_db: f32, ratio: f32, knee_db: f32) -> f32 {
    let slope = (1.0 / ratio) - 1.0;
    let half_knee = knee_db / 2.0;

    if knee_db <= 0.0 || level_db >= threshold_db + half_knee {
        let over = level_db - threshold_db;
        if over > 0.0 { slope * over } else { 0.0 }
    } else if level_db <= threshold_db - half_knee {
        0.0
    } else {
        let x = level_db - threshold_db + half_knee;
        slope * x * x / (2.0 * knee_db)
    }
}

/// State machine for the microphone **TEST** record-and-playback loopback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestLoopbackState {
    Idle,
    Recording,
    Ready,
    Playing,
}

/// Records raw microphone audio, processes it through [`MicDspChain`], and
/// serves the processed buffer for local playback verification.
pub struct MicTestRecorder {
    max_samples: usize,
    recorded_raw: Vec<f32>,
    processed: Vec<f32>,
    playback_cursor: usize,
    state: TestLoopbackState,
}

impl MicTestRecorder {
    /// Create a recorder capped at `max_duration_secs` for the given `sample_rate`.
    pub const fn new(sample_rate: u32, max_duration_secs: u32) -> Self {
        let max_samples = sample_rate as usize * max_duration_secs as usize;
        Self {
            max_samples,
            recorded_raw: Vec::new(),
            processed: Vec::new(),
            playback_cursor: 0,
            state: TestLoopbackState::Idle,
        }
    }

    pub const fn state(&self) -> TestLoopbackState {
        self.state
    }

    pub const fn recorded_len(&self) -> usize {
        self.recorded_raw.len()
    }

    pub const fn processed_len(&self) -> usize {
        self.processed.len()
    }

    pub fn processed_samples(&self) -> &[f32] {
        &self.processed
    }

    /// Clear previous audio and enter [`TestLoopbackState::Recording`].
    pub fn start_recording(&mut self) {
        self.recorded_raw.clear();
        self.processed.clear();
        self.playback_cursor = 0;
        self.state = TestLoopbackState::Recording;
    }

    /// Push newly captured raw samples while recording.
    ///
    /// Automatically stops and returns `true` when the maximum buffer capacity is reached.
    pub fn push_raw_samples(&mut self, samples: &[f32]) -> bool {
        if self.state != TestLoopbackState::Recording {
            return false;
        }
        let remaining = self.max_samples.saturating_sub(self.recorded_raw.len());
        let to_copy = remaining.min(samples.len());
        self.recorded_raw.extend_from_slice(&samples[..to_copy]);
        self.recorded_raw.len() >= self.max_samples
    }

    /// Finish recording and run the captured audio through `chain`.
    pub fn stop_and_process(&mut self, chain: &mut MicDspChain) {
        if self.state != TestLoopbackState::Recording {
            return;
        }
        self.processed.clone_from(&self.recorded_raw);
        chain.process_buffer(&mut self.processed);
        self.playback_cursor = 0;
        self.state = if self.processed.is_empty() {
            TestLoopbackState::Idle
        } else {
            TestLoopbackState::Ready
        };
    }

    /// Start playing back the processed audio from the beginning.
    pub const fn start_playback(&mut self) -> bool {
        if self.processed.is_empty() {
            return false;
        }
        self.playback_cursor = 0;
        self.state = TestLoopbackState::Playing;
        true
    }

    /// Fill `out` with the next chunk of processed playback samples.
    ///
    /// Returns the number of samples written. When playback reaches the end,
    /// the recorder transitions back to [`TestLoopbackState::Ready`].
    pub fn read_playback(&mut self, out: &mut [f32]) -> usize {
        if self.state != TestLoopbackState::Playing {
            return 0;
        }
        let remaining = self.processed.len().saturating_sub(self.playback_cursor);
        let n = remaining.min(out.len());
        out[..n].copy_from_slice(&self.processed[self.playback_cursor..self.playback_cursor + n]);
        self.playback_cursor += n;
        if self.playback_cursor >= self.processed.len() {
            self.state = TestLoopbackState::Ready;
        }
        n
    }

    pub const fn stop_playback(&mut self) {
        if matches!(self.state, TestLoopbackState::Playing) {
            self.playback_cursor = 0;
            self.state = TestLoopbackState::Ready;
        }
    }

    pub fn reset(&mut self) {
        self.recorded_raw.clear();
        self.processed.clear();
        self.playback_cursor = 0;
        self.state = TestLoopbackState::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_wave(freq: f32, sample_rate: u32, frames: usize, amplitude: f32) -> Vec<f32> {
        #[allow(clippy::cast_precision_loss)]
        (0..frames)
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                (2.0 * std::f32::consts::PI * freq * t).sin() * amplitude
            })
            .collect()
    }

    #[test]
    fn rejects_invalid_sample_rate() {
        let err = MicDspChain::new(0, &MicDspConfig::default());
        assert!(matches!(err, Err(DspError::InvalidSampleRate(0))));
    }

    #[test]
    fn muted_chain_outputs_silence() {
        let cfg = MicDspConfig {
            muted: true,
            ..Default::default()
        };
        let mut chain = MicDspChain::new(48_000, &cfg).expect("chain");
        let mut buf = sine_wave(440.0, 48_000, 1024, 0.5);
        chain.process_buffer(&mut buf);
        assert!(buf.iter().all(|&s| s == 0.0));
        assert!(chain.meters().input_peak_db > -10.0);
    }

    #[test]
    fn noise_gate_closes_on_quiet_noise_and_opens_on_speech() {
        let cfg = MicDspConfig {
            noise_cancellation: NoiseCancellationConfig {
                enabled: false,
                ..Default::default()
            },
            background_reduction: BackgroundReductionConfig {
                enabled: false,
                ..Default::default()
            },
            impact_reduction: ImpactReductionConfig {
                enabled: false,
                ..Default::default()
            },
            noise_gate: NoiseGateConfig {
                enabled: true,
                auto_threshold: false,
                threshold_db: -30.0,
                hold_ms: 10.0,
                release_ms: 15.0,
                attack_ms: 2.0,
                range_db: -48.0,
                ..Default::default()
            },
            compressor: CompressorConfig {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut chain = MicDspChain::new(48_000, &cfg).expect("chain");
        // Settle the gate release envelope over ~600 ms of quiet noise well below -30 dBFS.
        let mut warmup = vec![0.002_f32; 28_000];
        chain.process_buffer(&mut warmup);
        let mut quiet = vec![0.002_f32; 8_000];
        chain.process_buffer(&mut quiet);
        assert!(!chain.meters().gate_open);
        assert!(chain.meters().output_rms_db < chain.meters().input_rms_db - 20.0);

        let mut loud = sine_wave(250.0, 48_000, 4_000, 0.4);
        chain.process_buffer(&mut loud);
        assert!(chain.meters().gate_open);
    }

    #[test]
    fn compressor_applies_gain_reduction_on_loud_signal() {
        let cfg = MicDspConfig {
            noise_cancellation: NoiseCancellationConfig {
                enabled: false,
                ..Default::default()
            },
            background_reduction: BackgroundReductionConfig {
                enabled: false,
                ..Default::default()
            },
            impact_reduction: ImpactReductionConfig {
                enabled: false,
                ..Default::default()
            },
            noise_gate: NoiseGateConfig {
                enabled: false,
                ..Default::default()
            },
            compressor: CompressorConfig {
                enabled: true,
                threshold_db: -24.0,
                ratio: 4.0,
                knee_db: 4.0,
                attack_ms: 2.0,
                release_ms: 50.0,
                makeup_gain_db: 0.0,
            },
            ..Default::default()
        };

        let mut chain = MicDspChain::new(48_000, &cfg).expect("chain");
        let mut buf = sine_wave(300.0, 48_000, 4_096, 0.8);
        chain.process_buffer(&mut buf);
        assert!(chain.meters().compressor_gain_reduction_db < -6.0);
    }

    #[test]
    fn impact_reduction_attenuates_sharp_spike() {
        let cfg = MicDspConfig {
            noise_cancellation: NoiseCancellationConfig {
                enabled: false,
                ..Default::default()
            },
            background_reduction: BackgroundReductionConfig {
                enabled: false,
                ..Default::default()
            },
            impact_reduction: ImpactReductionConfig {
                enabled: true,
                amount: 1.0,
                sensitivity: 0.9,
            },
            noise_gate: NoiseGateConfig {
                enabled: false,
                ..Default::default()
            },
            compressor: CompressorConfig {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut chain = MicDspChain::new(48_000, &cfg).expect("chain");
        let mut buf = vec![0.0_f32; 2_000];
        for sample in &mut buf[1_000..1_080] {
            *sample = 0.95;
        }
        chain.process_buffer(&mut buf);
        // Check the spike body after the sub-millisecond detector attack engages.
        let avg_after = buf[1_020..1_080].iter().copied().map(f32::abs).sum::<f32>() / 60.0;
        assert!(
            avg_after < 0.70,
            "expected transient attenuation, got avg {avg_after}"
        );
    }

    #[test]
    fn test_recorder_roundtrips_processed_audio() {
        let mut chain = MicDspChain::new(48_000, &MicDspConfig::default()).expect("chain");
        let mut recorder = MicTestRecorder::new(48_000, 2);
        assert_eq!(recorder.state(), TestLoopbackState::Idle);

        recorder.start_recording();
        let raw = sine_wave(440.0, 48_000, 512, 0.3);
        assert!(!recorder.push_raw_samples(&raw));
        assert_eq!(recorder.recorded_len(), 512);

        recorder.stop_and_process(&mut chain);
        assert_eq!(recorder.state(), TestLoopbackState::Ready);
        assert_eq!(recorder.processed_len(), 512);

        assert!(recorder.start_playback());
        assert_eq!(recorder.state(), TestLoopbackState::Playing);
        let mut out = vec![0.0_f32; 512];
        let read = recorder.read_playback(&mut out);
        assert_eq!(read, 512);
        assert_eq!(recorder.state(), TestLoopbackState::Ready);
    }

    #[test]
    fn config_roundtrips_through_json() {
        let cfg = MicDspConfig::default();
        let json = serde_json::to_string(&cfg).expect("serialize");
        let decoded: MicDspConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(cfg, decoded);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn measures_gate_compressor_and_nc_attenuation() {
        // 1. Noise gate: quiet -46 dBFS noise vs manual -20 dB threshold, range -80 dB
        let gate_cfg = MicDspConfig {
            noise_cancellation: NoiseCancellationConfig {
                enabled: false,
                ..Default::default()
            },
            background_reduction: BackgroundReductionConfig {
                enabled: false,
                ..Default::default()
            },
            impact_reduction: ImpactReductionConfig {
                enabled: false,
                ..Default::default()
            },
            noise_gate: NoiseGateConfig {
                enabled: true,
                auto_threshold: false,
                threshold_db: -20.0,
                range_db: -80.0,
                hold_ms: 80.0,
                release_ms: 90.0,
                ..Default::default()
            },
            compressor: CompressorConfig {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut gate_chain = MicDspChain::new(48_000, &gate_cfg).expect("gate chain");
        let mut warmup = vec![0.005_f32; 48_000]; // 1s at -46 dBFS
        gate_chain.process_buffer(&mut warmup);
        let mut gate_buf = vec![0.005_f32; 4_800];
        gate_chain.process_buffer(&mut gate_buf);
        let gm = gate_chain.meters();
        let gate_drop = gm.input_rms_db - gm.output_rms_db;
        println!(
            "MEASURE GATE: in={:.1} dBFS, out={:.1} dBFS, drop={:.1} dB, open={}",
            gm.input_rms_db, gm.output_rms_db, gate_drop, gm.gate_open
        );
        assert!(!gm.gate_open);
        assert!(
            gate_drop > 40.0,
            "expected >40 dB gate drop, got {gate_drop}"
        );

        // 2. Compressor: loud -2 dBFS tone with level=1.0 (ratio 12:1, thr -38 dB, makeup 0 dB)
        let comp_cfg = MicDspConfig {
            noise_cancellation: NoiseCancellationConfig {
                enabled: false,
                ..Default::default()
            },
            background_reduction: BackgroundReductionConfig {
                enabled: false,
                ..Default::default()
            },
            impact_reduction: ImpactReductionConfig {
                enabled: false,
                ..Default::default()
            },
            noise_gate: NoiseGateConfig {
                enabled: false,
                ..Default::default()
            },
            compressor: CompressorConfig {
                enabled: true,
                threshold_db: -38.0,
                ratio: 12.0,
                knee_db: 6.0,
                attack_ms: 8.0,
                release_ms: 110.0,
                makeup_gain_db: 0.0,
            },
            ..Default::default()
        };
        let mut comp_chain = MicDspChain::new(48_000, &comp_cfg).expect("comp chain");
        let mut comp_warm = sine_wave(300.0, 48_000, 24_000, 0.8);
        comp_chain.process_buffer(&mut comp_warm);
        let mut comp_buf = sine_wave(300.0, 48_000, 4_800, 0.8);
        comp_chain.process_buffer(&mut comp_buf);
        let cm = comp_chain.meters();
        let comp_drop = cm.input_peak_db - cm.output_peak_db;
        println!(
            "MEASURE COMP: in_peak={:.1} dBFS, out_peak={:.1} dBFS, drop={:.1} dB, gr={:.1} dB",
            cm.input_peak_db, cm.output_peak_db, comp_drop, cm.compressor_gain_reduction_db
        );
        assert!(
            comp_drop > 20.0,
            "expected >20 dB peak drop, got {comp_drop}"
        );

        // 3. Noise cancellation (strength=1.0 driving NC + background + impact)
        let nc_cfg = MicDspConfig {
            noise_cancellation: NoiseCancellationConfig {
                enabled: true,
                intensity: 1.0,
            },
            background_reduction: BackgroundReductionConfig {
                enabled: true,
                amount: 1.0,
            },
            impact_reduction: ImpactReductionConfig {
                enabled: true,
                amount: 1.0,
                sensitivity: 0.5,
            },
            noise_gate: NoiseGateConfig {
                enabled: false,
                ..Default::default()
            },
            compressor: CompressorConfig {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut nc_chain = MicDspChain::new(48_000, &nc_cfg).expect("nc chain");
        // Low-level steady noise at ~-40 dBFS
        let mut nc_warm = sine_wave(120.0, 48_000, 48_000, 0.01);
        nc_chain.process_buffer(&mut nc_warm);
        let mut nc_buf = sine_wave(120.0, 48_000, 4_800, 0.01);
        nc_chain.process_buffer(&mut nc_buf);
        let nm = nc_chain.meters();
        let nc_drop = nm.input_rms_db - nm.output_rms_db;
        println!(
            "MEASURE NC: in={:.1} dBFS, out={:.1} dBFS, drop={:.1} dB, floor={:.1} dBFS",
            nm.input_rms_db, nm.output_rms_db, nc_drop, nm.noise_floor_db
        );
        assert!(nc_drop > 15.0, "expected >15 dB NC drop, got {nc_drop}");
    }

    #[test]
    fn noise_gate_passes_speech_and_gates_silence_with_nc_on() {
        let cfg = MicDspConfig {
            noise_cancellation: NoiseCancellationConfig {
                enabled: true,
                intensity: 1.0,
            },
            background_reduction: BackgroundReductionConfig {
                enabled: true,
                amount: 1.0,
            },
            impact_reduction: ImpactReductionConfig {
                enabled: true,
                amount: 1.0,
                sensitivity: 0.5,
            },
            noise_gate: NoiseGateConfig {
                enabled: true,
                auto_threshold: false,
                threshold_db: -38.0,
                range_db: -80.0,
                hold_ms: 150.0,
                release_ms: 120.0,
                ..Default::default()
            },
            compressor: CompressorConfig {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut chain = MicDspChain::new(48_000, &cfg).expect("chain");
        // 1. Settle on quiet room noise (-55 dBFS) -> gate MUST close
        let mut quiet_warm = vec![0.0018_f32; 48_000];
        chain.process_buffer(&mut quiet_warm);
        let mut quiet = vec![0.0018_f32; 4_800];
        chain.process_buffer(&mut quiet);
        let qm = chain.meters();
        println!(
            "GATE+NC SILENCE: in={:.1} dBFS, out={:.1} dBFS, open={}",
            qm.input_rms_db, qm.output_rms_db, qm.gate_open
        );
        assert!(!qm.gate_open);
        assert!(qm.output_rms_db < -85.0);

        // 2. Normal speech (-22 dBFS peak -> ~-25 dBFS RMS) -> gate MUST open & pass cleanly
        let mut speech = sine_wave(260.0, 48_000, 12_000, 0.08);
        chain.process_buffer(&mut speech);
        let sm = chain.meters();
        println!(
            "GATE+NC SPEECH: in={:.1} dBFS, out={:.1} dBFS, open={}",
            sm.input_rms_db, sm.output_rms_db, sm.gate_open
        );
        assert!(sm.gate_open);
        assert!(
            sm.output_rms_db > -32.0,
            "expected voice to pass cleanly, got {:.1} dBFS",
            sm.output_rms_db
        );
    }
}
