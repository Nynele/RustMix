//! RBJ Audio EQ Cookbook biquad filter coefficients and state.
//!
//! Pure f64 coefficient computation with f32 sample processing so the filter
//! remains numerically stable at low frequencies (e.g. 20–40 Hz @ 48 kHz).

use std::f64::consts::TAU;

use rustmix_core::FilterKind;

/// Normalized second-order IIR filter coefficients (`a0 == 1.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self::bypass()
    }
}

impl BiquadCoeffs {
    /// Unity pass-through filter.
    pub const fn bypass() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }

    fn normalize(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        let inv_a0 = 1.0 / a0;
        Self {
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
        }
    }

    /// Build coefficients for any [`FilterKind`].
    pub fn from_spec(
        kind: FilterKind,
        sample_rate: f64,
        freq_hz: f64,
        q: f64,
        gain_db: f64,
    ) -> Self {
        let safe_freq = freq_hz.clamp(10.0, (sample_rate * 0.49).max(10.0));
        let safe_q = q.max(0.05);
        match kind {
            FilterKind::LowShelf => Self::low_shelf(sample_rate, safe_freq, safe_q, gain_db),
            FilterKind::Peaking => Self::peaking(sample_rate, safe_freq, safe_q, gain_db),
            FilterKind::HighShelf => Self::high_shelf(sample_rate, safe_freq, safe_q, gain_db),
            FilterKind::HighPass => Self::high_pass(sample_rate, safe_freq, safe_q),
            FilterKind::LowPass => Self::low_pass(sample_rate, safe_freq, safe_q),
        }
    }

    pub fn peaking(sample_rate: f64, freq_hz: f64, q: f64, gain_db: f64) -> Self {
        if gain_db.abs() < 1e-4 {
            return Self::bypass();
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = TAU * freq_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        Self::normalize(
            alpha.mul_add(a, 1.0),
            -2.0 * cos_w0,
            alpha.mul_add(-a, 1.0),
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        )
    }

    pub fn low_shelf(sample_rate: f64, freq_hz: f64, q: f64, gain_db: f64) -> Self {
        if gain_db.abs() < 1e-4 {
            return Self::bypass();
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = TAU * freq_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        Self::normalize(
            a.mul_add(two_sqrt_a_alpha, a * (a - 1.0).mul_add(-cos_w0, a + 1.0)),
            2.0 * a * (a + 1.0).mul_add(-cos_w0, a - 1.0),
            a.mul_add(-two_sqrt_a_alpha, a * (a - 1.0).mul_add(-cos_w0, a + 1.0)),
            (a - 1.0).mul_add(cos_w0, a + 1.0) + two_sqrt_a_alpha,
            -2.0 * (a + 1.0).mul_add(cos_w0, a - 1.0),
            (a - 1.0).mul_add(cos_w0, a + 1.0) - two_sqrt_a_alpha,
        )
    }

    pub fn high_shelf(sample_rate: f64, freq_hz: f64, q: f64, gain_db: f64) -> Self {
        if gain_db.abs() < 1e-4 {
            return Self::bypass();
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = TAU * freq_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        Self::normalize(
            a.mul_add(two_sqrt_a_alpha, a * (a - 1.0).mul_add(cos_w0, a + 1.0)),
            -2.0 * a * (a + 1.0).mul_add(cos_w0, a - 1.0),
            a.mul_add(-two_sqrt_a_alpha, a * (a - 1.0).mul_add(cos_w0, a + 1.0)),
            (a - 1.0).mul_add(-cos_w0, a + 1.0) + two_sqrt_a_alpha,
            2.0 * (a + 1.0).mul_add(-cos_w0, a - 1.0),
            (a - 1.0).mul_add(-cos_w0, a + 1.0) - two_sqrt_a_alpha,
        )
    }

    pub fn high_pass(sample_rate: f64, freq_hz: f64, q: f64) -> Self {
        let w0 = TAU * freq_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        Self::normalize(
            f64::midpoint(1.0, cos_w0),
            -(1.0 + cos_w0),
            f64::midpoint(1.0, cos_w0),
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        )
    }

    pub fn low_pass(sample_rate: f64, freq_hz: f64, q: f64) -> Self {
        let w0 = TAU * freq_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        Self::normalize(
            (1.0 - cos_w0) * 0.5,
            1.0 - cos_w0,
            (1.0 - cos_w0) * 0.5,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        )
    }

    /// Exact magnitude response $|H(e^{j\omega})|$ in dB at `freq_hz`.
    pub fn magnitude_db(&self, freq_hz: f64, sample_rate: f64) -> f64 {
        let w = TAU * freq_hz / sample_rate;
        let cos1 = w.cos();
        let sin1 = w.sin();
        let cos2 = (2.0 * w).cos();
        let sin2 = (2.0 * w).sin();

        let num_re = self.b2.mul_add(cos2, self.b1.mul_add(cos1, self.b0));
        let num_im = self.b2.mul_add(-sin2, -(self.b1 * sin1));
        let den_re = self.a2.mul_add(cos2, self.a1.mul_add(cos1, 1.0));
        let den_im = self.a2.mul_add(-sin2, -(self.a1 * sin1));

        let num_sq = num_re.mul_add(num_re, num_im * num_im);
        let den_sq = den_re.mul_add(den_re, den_im * den_im).max(1e-24);
        10.0 * (num_sq / den_sq).max(1e-24).log10()
    }
}

/// Direct Form II transposed delay state for a single audio channel.
#[derive(Debug, Clone, Copy, Default)]
pub struct BiquadState {
    z1: f64,
    z2: f64,
}

impl BiquadState {
    pub const fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[allow(clippy::cast_possible_truncation)]
    pub fn process_sample(&mut self, coeffs: &BiquadCoeffs, input: f32) -> f32 {
        let x = f64::from(input);
        let y = coeffs.b0.mul_add(x, self.z1);
        self.z1 = coeffs.a1.mul_add(-y, coeffs.b1.mul_add(x, self.z2));
        self.z2 = coeffs.a2.mul_add(-y, coeffs.b2 * x);
        y as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaking_filter_hits_target_gain_at_center_frequency() {
        let coeffs = BiquadCoeffs::peaking(48_000.0, 1_000.0, 1.0, 6.0);
        let db = coeffs.magnitude_db(1_000.0, 48_000.0);
        assert!((db - 6.0).abs() < 0.05, "expected ~6 dB, got {db}");
    }

    #[test]
    fn bypass_filter_is_flat_and_transparent() {
        let coeffs = BiquadCoeffs::bypass();
        assert!(coeffs.magnitude_db(100.0, 48_000.0).abs() < 1e-6);
        let mut state = BiquadState::default();
        assert!((state.process_sample(&coeffs, 0.42) - 0.42).abs() < 1e-6);
    }
}
