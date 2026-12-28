//! Pure-Rust implementations of per-channel audio effects (RMX-9, RMX-50).
//!
//! These processors operate solely on interleaved `f32` sample slices and carry
//! no Windows COM dependency. [`SpatialProcessor`] supports both the built-in
//! Classic stereo width / crossfeed / distance processor and real-time binaural
//! HRTF convolution via [`crate::hrtf::HrtfStereoRenderer`] (powered by `sofar`).

use rustmix_core::{SmartVolume, SpatialAudio, SpatialMode, VolumeBoost};

use crate::hrtf::HrtfStereoRenderer;

/// Convert decibels to linear amplitude gain.
pub fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// Convert linear amplitude gain to decibels (clamped above `-120 dB`).
pub fn linear_to_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-6).log10()
}

/// Applies makeup gain from [`VolumeBoost`] with a simple safety hard limiter.
pub fn apply_volume_boost(samples: &mut [f32], boost: &VolumeBoost) {
    if !boost.enabled || boost.gain_db <= 0.0 {
        return;
    }
    let gain = db_to_linear(boost.gain_db);
    for sample in samples {
        *sample = (*sample * gain).clamp(-1.0, 1.0);
    }
}

/// Simple envelope-following automatic gain leveler for [`SmartVolume`].
#[derive(Debug, Clone)]
pub struct SmartVolumeProcessor {
    envelope: f32,
    attack: f32,
    release: f32,
}

impl SmartVolumeProcessor {
    #[allow(clippy::cast_precision_loss)]
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(1) as f32;
        Self {
            envelope: 0.0,
            attack: (-1.0 / (0.01 * sr)).exp(),
            release: (-1.0 / (0.25 * sr)).exp(),
        }
    }

    pub const fn reset(&mut self) {
        self.envelope = 0.0;
    }

    pub fn process(&mut self, samples: &mut [f32], params: &SmartVolume) {
        if !params.enabled || params.amount <= 0.0 {
            return;
        }
        let target_lin = db_to_linear(params.normalize_db);
        for sample in samples {
            let abs = sample.abs();
            let coeff = if abs > self.envelope {
                self.attack
            } else {
                self.release
            };
            self.envelope = coeff.mul_add(self.envelope, (1.0 - coeff) * abs);
            if self.envelope > 1e-4 {
                let desired_gain = (target_lin / self.envelope).clamp(0.25, 4.0);
                let blended_gain = params.amount.mul_add(desired_gain - 1.0, 1.0);
                *sample = (*sample * blended_gain).clamp(-1.0, 1.0);
            }
        }
    }
}

/// Spatial processor supporting both Classic stereo width/crossfeed and
/// SOFA/HRTF binaural rendering (when an [`HrtfStereoRenderer`] is installed).
#[derive(Debug, Default)]
pub struct SpatialProcessor {
    lp_left: f32,
    lp_right: f32,
    hrtf: Option<Box<HrtfStereoRenderer>>,
}

impl SpatialProcessor {
    pub const fn new() -> Self {
        Self {
            lp_left: 0.0,
            lp_right: 0.0,
            hrtf: None,
        }
    }

    /// Install or clear an active real-time HRTF renderer (returning the previous one
    /// so the caller can drop it off the audio thread if desired).
    pub const fn set_hrtf_renderer(
        &mut self,
        renderer: Option<Box<HrtfStereoRenderer>>,
    ) -> Option<Box<HrtfStereoRenderer>> {
        std::mem::replace(&mut self.hrtf, renderer)
    }

    pub const fn has_hrtf_renderer(&self) -> bool {
        self.hrtf.is_some()
    }

    pub const fn reset(&mut self) {
        self.lp_left = 0.0;
        self.lp_right = 0.0;
        if let Some(ref mut r) = self.hrtf {
            r.reset();
        }
    }

    /// Process interleaved stereo `[L, R, L, R, ...]` samples in place.
    pub fn process_stereo(&mut self, samples: &mut [f32], params: &SpatialAudio) {
        if !params.enabled {
            return;
        }
        if params.preset.is_hrtf()
            && let Some(ref mut hrtf) = self.hrtf
        {
            hrtf.process_stereo(samples, params);
            return;
        }
        // Classic preset (or fallback while a custom SOFA dataset failed to load).
        // Tuning: -1.0 (Performance, tighter image) -> +1.0 (Immersion, wider image).
        let base_width = match params.mode {
            SpatialMode::Headphone => 1.0,
            SpatialMode::Speaker => 0.85,
        };
        let width = params.tuning.mul_add(0.45, base_width).clamp(0.4, 1.6);
        let crossfeed = match params.mode {
            SpatialMode::Headphone => 0.12 * params.tuning.mul_add(-0.5, 1.0).clamp(0.0, 1.0),
            SpatialMode::Speaker => 0.0,
        };
        // Distance gently rolls off highs and applies slight attenuation.
        let lp_mix = (params.distance * 0.35).clamp(0.0, 0.35);
        let dist_gain = params.distance.mul_add(-0.2, 1.0).clamp(0.7, 1.0);

        for frame in samples.as_chunks_mut::<2>().0 {
            let l_in = frame[0];
            let r_in = frame[1];

            let mid = f32::midpoint(l_in, r_in);
            let side = 0.5 * (l_in - r_in) * width;

            let mut l = mid + side;
            let mut r = mid - side;

            if crossfeed > 0.0 {
                let l_cf = r.mul_add(crossfeed, l);
                let r_cf = l.mul_add(crossfeed, r);
                let norm = 1.0 / (1.0 + crossfeed);
                l = l_cf * norm;
                r = r_cf * norm;
            }

            self.lp_left = (1.0 - lp_mix).mul_add(l - self.lp_left, self.lp_left);
            self.lp_right = (1.0 - lp_mix).mul_add(r - self.lp_right, self.lp_right);

            frame[0] = (self.lp_left * dist_gain).clamp(-1.0, 1.0);
            frame[1] = (self.lp_right * dist_gain).clamp(-1.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_boost_gains_and_clamps() {
        let mut buf = [0.25_f32, -0.8];
        let boost = VolumeBoost {
            enabled: true,
            gain_db: 6.0206, // ~2x
        };
        apply_volume_boost(&mut buf, &boost);
        assert!((buf[0] - 0.5).abs() < 0.01);
        assert!((buf[1] + 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn smart_volume_disabled_is_transparent() {
        let mut proc = SmartVolumeProcessor::new(48_000);
        let mut buf = [0.1_f32, -0.2, 0.3];
        let expected = buf;
        proc.process(&mut buf, &SmartVolume::default());
        for (a, b) in buf.iter().zip(expected.iter()) {
            assert!((a - b).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn spatial_disabled_is_transparent() {
        let mut proc = SpatialProcessor::new();
        let mut buf = [0.2_f32, -0.4, 0.6, -0.8];
        let expected = buf;
        proc.process_stereo(&mut buf, &SpatialAudio::default());
        for (a, b) in buf.iter().zip(expected.iter()) {
            assert!((a - b).abs() < f32::EPSILON);
        }
    }
}
