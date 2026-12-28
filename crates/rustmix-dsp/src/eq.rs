//! Multi-band parametric EQ processor and frequency response curve evaluator.
//!
//! Ready to slot into the Phase 2 virtual audio device pipeline, and also used
//! directly to compute the exact ±12 dB visual curve from a [`ParametricEq`].

use rustmix_core::{EQ_MAX_FREQ_HZ, EQ_MIN_FREQ_HZ, FilterKind, ParametricEq};

use crate::DspError;
use crate::biquad::{BiquadCoeffs, BiquadState};

const MACRO_BASS_FREQ_HZ: f64 = 100.0;
const MACRO_VOICE_FREQ_HZ: f64 = 1_200.0;
const MACRO_TREBLE_FREQ_HZ: f64 = 8_000.0;
const MACRO_BASS_SLOT: usize = usize::MAX - 2;
const MACRO_VOICE_SLOT: usize = usize::MAX - 1;
const MACRO_TREBLE_SLOT: usize = usize::MAX;

/// Real-time multi-channel parametric equalizer.
#[derive(Debug, Clone)]
pub struct ParametricEqProcessor {
    sample_rate: u32,
    channels: usize,
    enabled: bool,
    filters: Vec<BiquadCoeffs>,
    /// Logical band/macro identity for each entry in `filters` so state stays
    /// mapped to the same channel and band when unity-gain filters are skipped.
    slot_ids: Vec<usize>,
    /// Flat `[channel * filters.len() + filter_idx]` state buffer.
    states: Vec<BiquadState>,
}

impl ParametricEqProcessor {
    pub fn new(sample_rate: u32, channels: usize) -> Result<Self, DspError> {
        if sample_rate == 0 {
            return Err(DspError::InvalidSampleRate(sample_rate));
        }
        Ok(Self {
            sample_rate,
            channels: channels.max(1),
            enabled: false,
            filters: Vec::new(),
            slot_ids: Vec::new(),
            states: Vec::new(),
        })
    }

    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn update_params(&mut self, eq: &ParametricEq) {
        self.enabled = eq.enabled;
        let sr = f64::from(self.sample_rate);
        let mut coeffs = Vec::with_capacity(eq.bands.len() + 3);
        let mut new_slot_ids = Vec::with_capacity(eq.bands.len() + 3);

        for (slot_id, band) in eq.bands.iter().enumerate() {
            if !band.enabled {
                continue;
            }
            // Skip unity-gain shelves/peaking filters: bit-exact bypass at zero CPU cost.
            if matches!(
                band.kind,
                FilterKind::LowShelf | FilterKind::Peaking | FilterKind::HighShelf
            ) && band.gain_db.abs() < 1e-4
            {
                continue;
            }
            coeffs.push(BiquadCoeffs::from_spec(
                band.kind,
                sr,
                f64::from(band.frequency_hz),
                f64::from(band.q),
                f64::from(band.gain_db),
            ));
            new_slot_ids.push(slot_id);
        }

        // Macro shelves/peaking filters for quick Bass / Voice / Treble tuning.
        if eq.macros.bass_db.abs() > 1e-4 {
            coeffs.push(BiquadCoeffs::from_spec(
                FilterKind::LowShelf,
                sr,
                MACRO_BASS_FREQ_HZ,
                0.707,
                f64::from(eq.macros.bass_db),
            ));
            new_slot_ids.push(MACRO_BASS_SLOT);
        }
        if eq.macros.voice_db.abs() > 1e-4 {
            coeffs.push(BiquadCoeffs::from_spec(
                FilterKind::Peaking,
                sr,
                MACRO_VOICE_FREQ_HZ,
                0.8,
                f64::from(eq.macros.voice_db),
            ));
            new_slot_ids.push(MACRO_VOICE_SLOT);
        }
        if eq.macros.treble_db.abs() > 1e-4 {
            coeffs.push(BiquadCoeffs::from_spec(
                FilterKind::HighShelf,
                sr,
                MACRO_TREBLE_FREQ_HZ,
                0.707,
                f64::from(eq.macros.treble_db),
            ));
            new_slot_ids.push(MACRO_TREBLE_SLOT);
        }

        let old_len = self.slot_ids.len();
        let new_len = new_slot_ids.len();
        if new_slot_ids != self.slot_ids {
            let mut new_states = vec![BiquadState::default(); new_len * self.channels];
            for (new_idx, &slot_id) in new_slot_ids.iter().enumerate() {
                if let Some(old_idx) = self.slot_ids.iter().position(|&id| id == slot_id) {
                    for ch in 0..self.channels {
                        new_states[ch * new_len + new_idx] = self.states[ch * old_len + old_idx];
                    }
                }
            }
            self.states = new_states;
            self.slot_ids = new_slot_ids;
        }
        self.filters = coeffs;
    }

    pub fn reset_state(&mut self) {
        for state in &mut self.states {
            state.reset();
        }
    }

    /// Process interleaved `f32` audio samples in place.
    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        if !self.enabled || self.filters.is_empty() {
            return;
        }
        let num_filters = self.filters.len();
        let channels = self.channels;
        // Fast path for the common stereo case (simple index loop avoids
        // debug-mode iterator overhead while LLVM eliminates bounds checks in release).
        if channels == 2 {
            let filters = &self.filters[..num_filters];
            let (st_l, st_r) = self.states[..num_filters * 2].split_at_mut(num_filters);
            let mut idx = 0;
            let end = samples.len() & !1;
            while idx < end {
                let mut left = samples[idx];
                let mut right = samples[idx + 1];
                let mut fi = 0;
                while fi < num_filters {
                    let coeffs = &filters[fi];
                    left = st_l[fi].process_sample(coeffs, left);
                    right = st_r[fi].process_sample(coeffs, right);
                    fi += 1;
                }
                samples[idx] = left;
                samples[idx + 1] = right;
                idx += 2;
            }
            return;
        }
        for frame in samples.chunks_exact_mut(channels) {
            for (ch, sample) in frame.iter_mut().enumerate() {
                let mut x = *sample;
                let base = ch * num_filters;
                for (coeffs, state) in self
                    .filters
                    .iter()
                    .zip(self.states[base..base + num_filters].iter_mut())
                {
                    x = state.process_sample(coeffs, x);
                }
                *sample = x;
            }
        }
    }

    /// Evaluate the combined EQ magnitude response (dB) across `frequencies_hz`.
    #[allow(clippy::cast_possible_truncation)]
    pub fn response_curve_db(&self, frequencies_hz: &[f32]) -> Vec<f32> {
        if !self.enabled || self.filters.is_empty() {
            return vec![0.0; frequencies_hz.len()];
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
                sum_db as f32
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
    fn disabling_active_band_preserves_channel_and_band_state_identity() {
        let mut proc = ParametricEqProcessor::new(48_000, 2).expect("valid sr");
        let mut eq = ParametricEq::flat();
        eq.enabled = true;
        eq.set_band_gain_db(0, 12.0);
        eq.set_band_gain_db(3, 12.0);
        proc.update_params(&eq);

        // Drive left channel only so right channel filter state stays strictly zero.
        let mut left_only = [1.0_f32, 0.0, 0.5, 0.0, -0.5, 0.0, 0.25, 0.0];
        proc.process_interleaved(&mut left_only);

        // Bypass band 0: band 3's left state must stay on the left channel, never bleed right.
        eq.set_band_gain_db(0, 0.0);
        proc.update_params(&eq);

        let mut silence = [0.0_f32; 8];
        proc.process_interleaved(&mut silence);
        let frames = silence.as_chunks::<2>().0;
        for frame in frames {
            assert_eq!(frame[1], 0.0, "right channel inherited left-channel state");
        }
        assert!(
            frames.iter().any(|f| f[0].abs() > 1e-5),
            "left channel band 3 state should be preserved"
        );
    }
}
