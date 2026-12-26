//! Real-time DSP building blocks for `RustMix`.
//!
//! Pure buffer/sample processing with no Windows COM or audio device handles,
//! so algorithms are deterministic and testable on any platform.

pub mod biquad;
pub mod effects;
pub mod eq;
pub mod mic;
pub mod mic_preset;

use thiserror::Error;

pub use biquad::{BiquadCoeffs, BiquadState};
pub use effects::{
    SmartVolumeProcessor, SpatialProcessor, apply_volume_boost, db_to_linear, linear_to_db,
};
pub use eq::{ParametricEqProcessor, log_frequency_axis};
pub use mic::{
    AdaptiveNoiseSuppressor, BackgroundReductionConfig, CompressorConfig, ImpactReductionConfig,
    MicDspChain, MicDspConfig, MicMeters, MicTestRecorder, NoiseCancellationConfig,
    NoiseGateConfig, NoiseSuppressor, TestLoopbackState,
};
pub use mic_preset::{MicPreset, MicPresetError, MicPresetStore};

/// Errors raised when validating or applying DSP parameters.
#[derive(Debug, Error)]
pub enum DspError {
    #[error("invalid sample rate: {0}")]
    InvalidSampleRate(u32),
    #[error("parameter out of range: {0}")]
    OutOfRange(&'static str),
}

/// Apply a linear gain factor to an interleaved sample buffer in place.
pub fn apply_gain(samples: &mut [f32], gain: f32) {
    let g = gain.max(0.0);
    for sample in samples {
        *sample *= g;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_gain_scales_samples() {
        let mut buf = [0.5_f32, -1.0, 0.25];
        apply_gain(&mut buf, 0.5);
        assert!((buf[0] - 0.25).abs() < f32::EPSILON);
        assert!((buf[1] + 0.5).abs() < f32::EPSILON);
        assert!((buf[2] - 0.125).abs() < f32::EPSILON);
    }
}
