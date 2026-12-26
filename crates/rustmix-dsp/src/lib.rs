//! DSP building blocks for `RustMix`.
//!
//! Pure buffer/sample processing with no Windows COM or audio device handles,
//! so algorithms are deterministic and testable on any platform.

use thiserror::Error;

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
