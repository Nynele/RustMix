//! DSP building blocks for `RustMix`.
//!
//! Pure buffer/sample processing with no Windows COM or audio device handles,
//! so algorithms are deterministic and testable on any platform.

pub mod biquad;
pub mod effects;
pub mod eq;
pub mod hrtf;
pub mod mic;
pub mod mic_preset;

use thiserror::Error;

pub use biquad::{BiquadCoeffs, BiquadState};
pub use effects::{
    SmartVolumeProcessor, SpatialProcessor, apply_volume_boost, db_to_linear, linear_to_db,
};
pub use eq::{ParametricEqProcessor, log_frequency_axis};
pub use hrtf::{
    HRTF_PARTITION_LEN, HrtfDataset, HrtfError, HrtfFilterUpdater, HrtfMetadata,
    HrtfStereoRenderer, MAX_HRTF_DELAY_SECONDS, MAX_HRTF_FILTER_LEN, MAX_SOFA_FILE_BYTES,
    virtual_speaker_azimuth_deg,
};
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
}

/// Apply linear `gain` in-place to a slice of interleaved f32 samples.
pub fn apply_gain(samples: &mut [f32], gain: f32) {
    for sample in samples {
        *sample *= gain;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_gain_scales_samples() {
        let mut buffer = [0.5_f32, -1.0, 0.0, 0.25];
        apply_gain(&mut buffer, 0.5);
        assert!((buffer[0] - 0.25).abs() < f32::EPSILON);
        assert!((buffer[1] + 0.5).abs() < f32::EPSILON);
        assert!(buffer[2].abs() < f32::EPSILON);
        assert!((buffer[3] - 0.125).abs() < f32::EPSILON);
    }
}
