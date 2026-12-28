//! Multi-band parametric EQ processor and frequency response curve evaluator.
//!
//! Ready to slot into the Phase 2 virtual audio device pipeline, and also used
//! directly to compute the exact ±12 dB visual curve from a [`ParametricEq`].

use rustmix_core::{
    EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MIN_FREQ_HZ, EQ_MIN_GAIN_DB, FilterKind, ParametricEq,
};

use crate::DspError;
use crate::biquad::{BiquadCoeffs, BiquadState};

const MACRO_BASS_FREQ_HZ: f64 = 100.0;
const MACRO_VOICE_FREQ_HZ: f64 = 1_200.0;
const MACRO_TREBLE_FREQ_HZ: f64 = 8_000.0;
/// Preallocated capacity for up to 12 parametric bands plus 3 macro filters.
const PREALLOCATED_FILTERS: usize = 12 + 3;

/// Real-time multi-channel parametric equalizer.
#[derive(Debug, Clone)]
pub struct ParametricEqProcessor {
    sample_rate: u32,
    channels: usize,
    enabled: bool,
    preamp_db: f32,
    preamp_linear: f32,
    filters: Vec<BiquadCoeffs>,
    /// Flat `[channel * filters.len() + filter_idx]` state buffer.
    states: Vec<BiquadState>,
}

impl ParametricEqProcessor {
    pub fn new(sample_rate: u32, channels: usize) -> Result<Self, DspError> {
        if sample_rate == 0 {
            return Err(DspError::InvalidSampleRate(sample_rate));
        }
        let channels = channels.max(1);
        Ok(Self {
            sample_rate,
            channels,
            enabled: false,
            preamp_db: 0.0,
            preamp_linear: 1.0,
            filters: Vec::with_capacity(PREALLOCATED_FILTERS),
            states: Vec::with_capacity(PREALLOCATED_FILTERS * channels),
        })
    }

    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn update_params(&mut self, eq: &ParametricEq) {
        self.enabled = eq.enabled;
        self.preamp_db = eq.preamp_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
        self.preamp_linear = if self.preamp_db.abs() < 1e-4 {
            1.0
        } else {
            10.0_f32.powf(self.preamp_db / 20.0)
        };
        let sr = f64::from(self.sample_rate);
        let prev_len = self.filters.len();
        self.filters.clear();

        for band in &eq.bands {
            if !band.enabled {
                continue;
            }
            self.filters.push(BiquadCoeffs::from_spec(
                band.kind,
                sr,
                f64::from(band.frequency_hz),
                f64::from(band.q),
                f64::from(band.gain_db),
            ));
        }

        // Macro shelves/peaking filters for quick Bass / Voice / Treble tuning.
        if eq.macros.bass_db.abs() > 1e-4 {
            self.filters.push(BiquadCoeffs::from_spec(
                FilterKind::LowShelf,
                sr,
                MACRO_BASS_FREQ_HZ,
                0.707,
                f64::from(eq.macros.bass_db),
            ));
        }
        if eq.macros.voice_db.abs() > 1e-4 {
            self.filters.push(BiquadCoeffs::from_spec(
                FilterKind::Peaking,
                sr,
                MACRO_VOICE_FREQ_HZ,
                0.8,
                f64::from(eq.macros.voice_db),
            ));
        }
        if eq.macros.treble_db.abs() > 1e-4 {
            self.filters.push(BiquadCoeffs::from_spec(
                FilterKind::HighShelf,
                sr,
                MACRO_TREBLE_FREQ_HZ,
                0.707,
                f64::from(eq.macros.treble_db),
            ));
        }

        let needed_states = self.filters.len() * self.channels;
        if self.filters.len() != prev_len || self.states.len() != needed_states {
            // Active filter layout changed: clear delay lines so channel histories
            // are never reinterpreted under a different filter-count stride.
            self.states.clear();
            self.states.resize(needed_states, BiquadState::default());
        }
    }

    pub fn reset_state(&mut self) {
        for state in &mut self.states {
            state.reset();
        }
    }

    /// Process interleaved `f32` audio samples in place.
    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        if !self.enabled {
            return;
        }
        let apply_preamp = (self.preamp_linear - 1.0).abs() > 1e-6;
        if self.filters.is_empty() && !apply_preamp {
            return;
        }
        let num_filters = self.filters.len();
        let channels = self.channels;
        let preamp = self.preamp_linear;
        for frame in samples.chunks_exact_mut(channels) {
            for (ch, sample) in frame.iter_mut().enumerate() {
                let mut x = if apply_preamp {
                    *sample * preamp
                } else {
                    *sample
                };
                let base = ch * num_filters;
                for (i, coeffs) in self.filters.iter().enumerate() {
                    x = self.states[base + i].process_sample(coeffs, x);
                }
                *sample = x;
            }
        }
    }

    /// Evaluate the combined EQ magnitude response (dB) across `frequencies_hz`.
    #[allow(clippy::cast_possible_truncation)]
    pub fn response_curve_db(&self, frequencies_hz: &[f32]) -> Vec<f32> {
        if !self.enabled {
            return vec![0.0; frequencies_hz.len()];
        }
        let preamp = f64::from(self.preamp_db);
        if self.filters.is_empty() {
            return vec![self.preamp_db; frequencies_hz.len()];
        }
        let sr = f64::from(self.sample_rate);
        frequencies_hz
            .iter()
            .map(|&freq| {
                let f = f64::from(freq);
                let sum_db: f64 = self
                    .filters
                    .iter()
                    .map(|coeffs| coeffs.magnitude_db(f, sr))
                    .sum();
                (preamp + sum_db) as f32
            })
            .collect()
    }
}

/// Generate `points` logarithmically spaced frequencies from 20 Hz to 20 kHz.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
pub fn log_frequency_axis(points: usize) -> Vec<f32> {
    if points == 0 {
        return Vec::new();
    }
    if points == 1 {
        return vec![EQ_MIN_FREQ_HZ];
    }
    let min_log = f64::from(EQ_MIN_FREQ_HZ).ln();
    let max_log = f64::from(EQ_MAX_FREQ_HZ).ln();
    let denom = (points - 1) as f64;
    (0..points)
        .map(|i| {
            let t = (i as f64) / denom;
            min_log.mul_add(1.0 - t, max_log * t).exp() as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_eq_returns_flat_curve_and_passes_samples_unchanged() {
        let mut proc = ParametricEqProcessor::new(48_000, 2).expect("valid sr");
        let mut eq = ParametricEq::flat();
        eq.set_band_gain_db(3, 6.0);
        eq.enabled = false;
        proc.update_params(&eq);

        let curve = proc.response_curve_db(&[100.0, 1_000.0, 10_000.0]);
        assert!(curve.iter().all(|&db| db.abs() < 1e-6));

        let mut buf = [0.25_f32, -0.5, 0.75, -0.1];
        let original = buf;
        proc.process_interleaved(&mut buf);
        for (a, b) in buf.iter().zip(original.iter()) {
            assert!((a - b).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn enabled_eq_reflects_band_and_macro_gains_in_curve() {
        let mut proc = ParametricEqProcessor::new(48_000, 2).expect("valid sr");
        let mut eq = ParametricEq::flat();
        eq.enabled = true;
        eq.set_band_gain_db(3, 4.0);
        eq.macros.set_voice_db(2.0);
        proc.update_params(&eq);

        let curve = proc.response_curve_db(&[1_000.0]);
        assert!(
            curve[0] > 4.5 && curve[0] < 7.0,
            "expected combined mid boost ~5.9 dB, got {}",
            curve[0]
        );
    }

    #[test]
    fn log_axis_spans_20hz_to_20khz() {
        let axis = log_frequency_axis(129);
        assert_eq!(axis.len(), 129);
        assert!((axis[0] - EQ_MIN_FREQ_HZ).abs() < 0.01);
        assert!((axis[128] - EQ_MAX_FREQ_HZ).abs() < 1.0);
    }

    #[test]
    fn rejects_zero_sample_rate() {
        assert!(ParametricEqProcessor::new(0, 2).is_err());
    }

    #[test]
    fn preamp_and_12_band_eq_shape_audio_and_curve() {
        let mut proc = ParametricEqProcessor::new(48_000, 2).expect("valid sr");
        let mut eq = ParametricEq::flat_12();
        eq.enabled = true;
        eq.set_preamp_db(6.0);
        assert_eq!(eq.bands.len(), 12);
        proc.update_params(&eq);

        let curve = proc.response_curve_db(&[100.0, 1_000.0, 10_000.0]);
        assert!(curve.iter().all(|&db| (db - 6.0).abs() < 0.05));

        let mut buf = [0.1_f32, -0.1, 0.2, -0.2];
        proc.process_interleaved(&mut buf);
        assert!((buf[0] - 0.199_526).abs() < 0.005);

        eq.set_band_gain_db(5, -6.0); // 1 kHz peaking cut cancels +6 dB preamp
        proc.update_params(&eq);
        let cancelled = proc.response_curve_db(&[1_000.0]);
        assert!(
            cancelled[0].abs() < 0.15,
            "expected ~0 dB at 1 kHz, got {}",
            cancelled[0]
        );
    }

    use rustmix_core::{EqBand, EqMacroSliders};

    #[test]
    fn deleting_or_disabling_node_resets_states_without_channel_crosstalk() {
        let mut proc = ParametricEqProcessor::new(48_000, 2).expect("valid sr");
        let mut eq = ParametricEq {
            enabled: true,
            preamp_db: 0.0,
            bands: vec![
                EqBand::new(1, FilterKind::Peaking, 200.0, 0.0, 1.0),
                EqBand::new(2, FilterKind::Peaking, 1_000.0, 12.0, 1.0),
            ],
            macros: EqMacroSliders::default(),
        };
        proc.update_params(&eq);

        // Excite only the left channel.
        let mut impulse = [0.25_f32, 0.0];
        proc.process_interleaved(&mut impulse);

        // Delete the first node (filter count 2 -> 1).
        let mut deleted = eq.clone();
        deleted.bands.remove(0);
        proc.update_params(&deleted);
        let mut silence = [0.0_f32, 0.0];
        proc.process_interleaved(&mut silence);
        assert!(
            silence[1].abs() < f32::EPSILON,
            "right channel leaked left history after delete: {silence:?}"
        );

        // Repeat for disabling the first node (active filter count 2 -> 1).
        proc.update_params(&eq);
        let mut impulse2 = [0.25_f32, 0.0];
        proc.process_interleaved(&mut impulse2);
        eq.bands[0].enabled = false;
        proc.update_params(&eq);
        let mut silence2 = [0.0_f32, 0.0];
        proc.process_interleaved(&mut silence2);
        assert!(
            silence2[1].abs() < f32::EPSILON,
            "right channel leaked left history after disable: {silence2:?}"
        );
    }

    #[test]
    fn preallocates_filter_and_state_buffers_without_reallocating() {
        let mut proc = ParametricEqProcessor::new(48_000, 2).expect("valid sr");
        assert!(proc.filters.capacity() >= PREALLOCATED_FILTERS);
        assert!(proc.states.capacity() >= PREALLOCATED_FILTERS * 2);
        let filters_ptr = proc.filters.as_ptr();
        let states_ptr = proc.states.as_ptr();

        // Populate all 12 bands + 3 active macro filters (15 filters * 2 ch = 30 states).
        let mut eq = ParametricEq::flat_12();
        eq.enabled = true;
        eq.macros = EqMacroSliders::new(2.0, -1.5, 3.0);
        proc.update_params(&eq);
        assert_eq!(proc.filters.len(), PREALLOCATED_FILTERS);
        assert_eq!(proc.states.len(), PREALLOCATED_FILTERS * 2);
        assert_eq!(proc.filters.as_ptr(), filters_ptr);
        assert_eq!(proc.states.as_ptr(), states_ptr);

        // Shrink and mutate without reallocating either backing buffer.
        eq.bands.truncate(3);
        eq.bands[0].enabled = false;
        eq.macros = EqMacroSliders::default();
        proc.update_params(&eq);
        assert_eq!(proc.filters.len(), 2);
        assert_eq!(proc.states.len(), 4);
        assert_eq!(proc.filters.as_ptr(), filters_ptr);
        assert_eq!(proc.states.as_ptr(), states_ptr);
    }
}
