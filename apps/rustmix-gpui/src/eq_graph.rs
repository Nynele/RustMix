use std::f32::consts::PI;

use rustmix_dsp::BiquadCoeffs;

use crate::config::EqBandConfig;

pub const EQ_MIN_FREQ: f32 = 20.0;
pub const EQ_MAX_FREQ: f32 = 20_000.0;
pub const EQ_MIN_DB: f32 = -12.0;
pub const EQ_MAX_DB: f32 = 12.0;
pub const EQ_SAMPLE_RATE: f32 = 48_000.0;

/// Maps frequency (Hz) logarithmically to normalized `[0.0, 1.0]`.
pub fn freq_to_norm(freq_hz: f32) -> f32 {
    let f = freq_hz.clamp(EQ_MIN_FREQ, EQ_MAX_FREQ);
    (f / EQ_MIN_FREQ).log(EQ_MAX_FREQ / EQ_MIN_FREQ)
}

/// Maps normalized `[0.0, 1.0]` back to frequency (Hz) logarithmically.
pub fn norm_to_freq(norm: f32) -> f32 {
    let t = norm.clamp(0.0, 1.0);
    EQ_MIN_FREQ * (EQ_MAX_FREQ / EQ_MIN_FREQ).powf(t)
}

/// Maps gain in dB (`-12..=+12`) to normalized vertical `[0.0, 1.0]` (0.0 = top/+12 dB, 1.0 = bottom/-12 dB).
pub fn db_to_norm_y(db: f32) -> f32 {
    let g = db.clamp(EQ_MIN_DB, EQ_MAX_DB);
    (EQ_MAX_DB - g) / (EQ_MAX_DB - EQ_MIN_DB)
}

/// Maps normalized vertical `[0.0, 1.0]` back to gain in dB (`-12..=+12`).
pub fn norm_y_to_db(norm_y: f32) -> f32 {
    let y = norm_y.clamp(0.0, 1.0);
    y.mul_add(-(EQ_MAX_DB - EQ_MIN_DB), EQ_MAX_DB)
}

/// Evaluates the combined magnitude response (in dB) of the 5 parametric peaking EQ bands at `freq_hz`.
pub fn eval_eq_response_db(bands: &[EqBandConfig; 5], freq_hz: f32) -> f32 {
    let omega = 2.0 * PI * freq_hz.clamp(EQ_MIN_FREQ, EQ_MAX_FREQ) / EQ_SAMPLE_RATE;
    let cos_w = omega.cos();
    let sin_w = omega.sin();
    let cos_2w = (2.0 * omega).cos();
    let sin_2w = (2.0 * omega).sin();

    let mut total_db = 0.0_f32;
    for band in bands {
        if band.gain_db.abs() < 0.01 {
            continue;
        }
        let c = BiquadCoeffs::peaking(
            f64::from(EQ_SAMPLE_RATE),
            f64::from(band.freq_hz.clamp(EQ_MIN_FREQ, EQ_MAX_FREQ)),
            f64::from(band.q.clamp(0.3, 10.0)),
            f64::from(band.gain_db.clamp(EQ_MIN_DB, EQ_MAX_DB)),
        );
        // Evaluate H(e^{jω}) = (b0 + b1*e^{-jω} + b2*e^{-2jω}) / (1 + a1*e^{-jω} + a2*e^{-2jω})
        let cw = f64::from(cos_w);
        let sw = f64::from(sin_w);
        let c2w = f64::from(cos_2w);
        let s2w = f64::from(sin_2w);
        let num_re = c.b2.mul_add(c2w, c.b1.mul_add(cw, c.b0));
        let num_im = -c.b2.mul_add(s2w, c.b1 * sw);
        let den_re = c.a2.mul_add(c2w, c.a1.mul_add(cw, 1.0));
        let den_im = -c.a2.mul_add(s2w, c.a1 * sw);
        let num_mag_sq = num_im.mul_add(num_im, num_re * num_re);
        let den_mag_sq = den_im.mul_add(den_im, den_re * den_re).max(1e-12);
        let mag_db = 10.0 * (num_mag_sq / den_mag_sq).max(1e-12).log10();
        total_db += mag_db as f32;
    }

    total_db.clamp(EQ_MIN_DB - 3.0, EQ_MAX_DB + 3.0)
}

/// Formats a frequency cleanly (`80 Hz`, `1.2 kHz`, `12 kHz`).
pub fn format_freq(freq_hz: f32) -> String {
    if freq_hz >= 1000.0 {
        let khz = freq_hz / 1000.0;
        if khz >= 10.0 || (khz - khz.round()).abs() < 0.05 {
            format!("{khz:.0} kHz")
        } else {
            format!("{khz:.1} kHz")
        }
    } else {
        format!("{freq_hz:.0} Hz")
    }
}

/// Formats dB cleanly (`+3.5 dB`, `-2.0 dB`, `0.0 dB`).
pub fn format_db(db: f32) -> String {
    if db.abs() < 0.05 {
        "0.0 dB".to_owned()
    } else {
        format!("{db:+.1} dB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_eq_bands;

    #[test]
    fn flat_eq_has_zero_response() {
        let bands = default_eq_bands();
        for f in [50.0, 200.0, 1000.0, 4000.0, 12000.0] {
            assert!(eval_eq_response_db(&bands, f).abs() < 1e-4);
        }
    }

    #[test]
    fn boost_band_peaks_at_center_freq() {
        let mut bands = default_eq_bands();
        bands[2].freq_hz = 1000.0;
        bands[2].gain_db = 6.0;
        let at_center = eval_eq_response_db(&bands, 1000.0);
        assert!((at_center - 6.0).abs() < 0.25, "got {at_center}");
        let far_low = eval_eq_response_db(&bands, 60.0);
        assert!(far_low.abs() < 0.5, "got {far_low}");
    }

    #[test]
    fn freq_and_db_conversions_roundtrip() {
        for f in [20.0, 80.0, 500.0, 1000.0, 4000.0, 20000.0] {
            let rt = norm_to_freq(freq_to_norm(f));
            assert!((rt - f).abs() / f < 1e-4);
        }
        for db in [-12.0, -6.0, 0.0, 3.5, 12.0] {
            let rt = norm_y_to_db(db_to_norm_y(db));
            assert!((rt - db).abs() < 1e-4);
        }
    }
}
