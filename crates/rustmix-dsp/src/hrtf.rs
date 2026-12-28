//! Pure-Rust SOFA/HRTF dataset loading and real-time stereo binaural rendering (RMX-50).
//!
//! Uses [`sofar`] (dual-licensed MIT OR Apache-2.0) to read AES69 `.sofa` files
//! and run uniformly partitioned overlap-save convolution without C dependencies.
//!
//! Bundled datasets (MIT Media Lab KEMAR, Gardner & Martin 1994):
//! - `mit_kemar_normal_pinna.sofa`
//! - `mit_kemar_large_pinna.sofa`
//!
//! Both are provided free with no restrictions on use, provided the original
//! authors are cited (see `THIRD_PARTY_NOTICES.md`). Restricted and `ShareAlike`
//! datasets are never bundled; users may load arbitrary local `.sofa` files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustmix_core::{SpatialAudio, SpatialMode, SpatialPreset};
use sofar::reader::{Filter, OpenOptions, Sofar};
use sofar::render::{FadeCurve, FilterTransition, Renderer, RendererPlan};
use thiserror::Error;

/// Partition size used by the uniformly partitioned FFT convolver.
/// 64 samples @ 48 kHz = 1.33 ms latency.
pub const HRTF_PARTITION_LEN: usize = 64;

/// Crossfade length (in samples) when virtual speaker angles change live.
const HRTF_CROSSFADE_SAMPLES: usize = 256;

/// Embedded MIT KEMAR (normal pinna) dataset — Copyright 1994 MIT Media Laboratory.
static MIT_KEMAR_NORMAL_SOFA: &[u8] =
    include_bytes!("../../../assets/hrtf/mit_kemar_normal_pinna.sofa");

/// Embedded MIT KEMAR (large pinna) dataset — Copyright 1994 MIT Media Laboratory.
static MIT_KEMAR_LARGE_SOFA: &[u8] =
    include_bytes!("../../../assets/hrtf/mit_kemar_large_pinna.sofa");

/// Errors raised when loading or validating a SOFA/HRTF dataset.
#[derive(Debug, Error)]
pub enum HrtfError {
    #[error("classic preset does not use an HRTF dataset")]
    NotAnHrtfPreset,
    #[error("no custom SOFA file path configured")]
    MissingCustomPath,
    #[error("failed to load SOFA file {path}: {source}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid SOFA dataset: {0}")]
    Sofa(#[from] sofar::reader::Error),
    #[error("failed to initialize HRTF renderer: {0}")]
    Render(#[from] sofar::render::Error),
    #[error("SOFA dataset contains zero measurements or filter taps")]
    EmptyDataset,
}

/// Summary metadata for a loaded SOFA/HRTF dataset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HrtfMetadata {
    pub preset: SpatialPreset,
    pub label: String,
    pub source_path: Option<PathBuf>,
    pub sample_rate: u32,
    pub num_measurements: u32,
    pub filter_len: usize,
}

/// Loaded SOFA dataset ready to spawn zero-alloc [`HrtfStereoRenderer`] instances.
#[derive(Clone)]
pub struct HrtfDataset {
    pub metadata: HrtfMetadata,
    sofa: Arc<Sofar>,
    plan: RendererPlan,
}

impl std::fmt::Debug for HrtfDataset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HrtfDataset")
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

impl HrtfDataset {
    /// Load a built-in or user-supplied SOFA preset resampled to `target_sample_rate`.
    pub fn load_preset(
        preset: SpatialPreset,
        custom_path: Option<&Path>,
        target_sample_rate: u32,
    ) -> Result<Self, HrtfError> {
        match preset {
            SpatialPreset::Classic => Err(HrtfError::NotAnHrtfPreset),
            SpatialPreset::MitKemarNormal => Self::from_bytes(
                MIT_KEMAR_NORMAL_SOFA,
                preset,
                preset.label().to_owned(),
                None,
                target_sample_rate,
            ),
            SpatialPreset::MitKemarLarge => Self::from_bytes(
                MIT_KEMAR_LARGE_SOFA,
                preset,
                preset.label().to_owned(),
                None,
                target_sample_rate,
            ),
            SpatialPreset::Custom => {
                let path = custom_path.ok_or(HrtfError::MissingCustomPath)?;
                Self::from_path(path, target_sample_rate)
            }
        }
    }

    /// Load and validate a user-provided `.sofa` file from disk.
    pub fn from_path(path: &Path, target_sample_rate: u32) -> Result<Self, HrtfError> {
        let bytes = std::fs::read(path).map_err(|source| HrtfError::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;
        let label = path.file_name().map_or_else(
            || "Custom SOFA".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        Self::from_bytes(
            &bytes,
            SpatialPreset::Custom,
            label,
            Some(path.to_path_buf()),
            target_sample_rate,
        )
    }

    /// Parse and prepare a SOFA dataset from raw bytes.
    #[allow(clippy::cast_precision_loss)]
    pub fn from_bytes(
        bytes: &[u8],
        preset: SpatialPreset,
        label: String,
        source_path: Option<PathBuf>,
        target_sample_rate: u32,
    ) -> Result<Self, HrtfError> {
        let sr = target_sample_rate.max(8_000);
        let sofa = OpenOptions::new()
            .sample_rate(sr as f32)
            .normalized(true)
            .open_data(bytes)?;

        if sofa.num_measurements() == 0 || sofa.filter_len() == 0 {
            return Err(HrtfError::EmptyDataset);
        }

        let plan = RendererPlan::builder_for(&sofa)
            .with_partition_len(HRTF_PARTITION_LEN)
            .build()?;

        let metadata = HrtfMetadata {
            preset,
            label,
            source_path,
            sample_rate: sr,
            num_measurements: sofa.num_measurements(),
            filter_len: sofa.filter_len(),
        };

        Ok(Self {
            metadata,
            sofa: Arc::new(sofa),
            plan,
        })
    }

    /// Construct a ready-to-run real-time stereo binaural renderer using the initial
    /// spatial parameters. Call this on a worker/UI thread so FFT setup never hits
    /// the audio callback.
    pub fn build_renderer(
        &self,
        initial_params: &SpatialAudio,
    ) -> Result<HrtfStereoRenderer, HrtfError> {
        HrtfStereoRenderer::new(self, initial_params)
    }
}

/// Compute virtual stereo speaker azimuth angle (degrees) for a given mode & tuning.
///
/// Tuning `-1.0` (Performance) produces a tighter front focus (`±22°` headphones),
/// `0.0` is balanced (`±35°`), and `+1.0` (Immersion) widens the stage (`±55°`).
pub const fn virtual_speaker_azimuth_deg(mode: SpatialMode, tuning: f32) -> f32 {
    let t = tuning.clamp(-1.0, 1.0);
    match mode {
        SpatialMode::Headphone => t.mul_add(16.5, 38.5).clamp(22.0, 55.0),
        SpatialMode::Speaker => t.mul_add(10.0, 28.0).clamp(18.0, 38.0),
    }
}

/// Convert azimuth (degrees, positive = left) and distance (meters) into AES69
/// right-handed Cartesian coordinates (`+X` forward, `+Y` left, `+Z` up).
fn azimuth_to_cartesian(azimuth_deg: f32, radius_m: f32) -> (f32, f32, f32) {
    let rad = azimuth_deg.to_radians();
    (radius_m * rad.cos(), radius_m * rad.sin(), 0.0)
}

/// Zero-allocation stereo-to-binaural HRTF renderer backed by two `sofar`
/// partitioned convolvers (one for virtual Left, one for virtual Right).
pub struct HrtfStereoRenderer {
    metadata: HrtfMetadata,
    sofa: Arc<Sofar>,
    left_src: Renderer,
    right_src: Renderer,
    filter_scratch: Filter,
    last_azimuth_deg: f32,
    last_radius_m: f32,
    lp_left: f32,
    lp_right: f32,
    // Fixed-size staging FIFOs so callers can pass arbitrary interleaved frame counts
    // (e.g. 480 frames for 10 ms @ 48 kHz) without heap allocation.
    in_l: [f32; HRTF_PARTITION_LEN],
    in_r: [f32; HRTF_PARTITION_LEN],
    in_pos: usize,
    out_l: [f32; HRTF_PARTITION_LEN],
    out_r: [f32; HRTF_PARTITION_LEN],
    out_pos: usize,
    tmp_ll: [f32; HRTF_PARTITION_LEN],
    tmp_lr: [f32; HRTF_PARTITION_LEN],
    tmp_rl: [f32; HRTF_PARTITION_LEN],
    tmp_rr: [f32; HRTF_PARTITION_LEN],
    has_output: bool,
}

impl std::fmt::Debug for HrtfStereoRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HrtfStereoRenderer")
            .field("metadata", &self.metadata)
            .field("last_azimuth_deg", &self.last_azimuth_deg)
            .finish_non_exhaustive()
    }
}

impl HrtfStereoRenderer {
    fn new(dataset: &HrtfDataset, initial_params: &SpatialAudio) -> Result<Self, HrtfError> {
        let transition = FilterTransition::Crossfade {
            duration_samples: HRTF_CROSSFADE_SAMPLES,
            curve: FadeCurve::CosineSquared,
        };
        let left_src = Renderer::builder(&dataset.plan)
            .with_filter_transition(transition)
            .build()?;
        let right_src = Renderer::builder(&dataset.plan)
            .with_filter_transition(transition)
            .build()?;

        let mut renderer = Self {
            metadata: dataset.metadata.clone(),
            sofa: Arc::clone(&dataset.sofa),
            left_src,
            right_src,
            filter_scratch: dataset.sofa.new_filter(),
            last_azimuth_deg: -1.0,
            last_radius_m: -1.0,
            lp_left: 0.0,
            lp_right: 0.0,
            in_l: [0.0; HRTF_PARTITION_LEN],
            in_r: [0.0; HRTF_PARTITION_LEN],
            in_pos: 0,
            out_l: [0.0; HRTF_PARTITION_LEN],
            out_r: [0.0; HRTF_PARTITION_LEN],
            out_pos: 0,
            tmp_ll: [0.0; HRTF_PARTITION_LEN],
            tmp_lr: [0.0; HRTF_PARTITION_LEN],
            tmp_rl: [0.0; HRTF_PARTITION_LEN],
            tmp_rr: [0.0; HRTF_PARTITION_LEN],
            has_output: false,
        };
        renderer.update_filters(initial_params)?;
        Ok(renderer)
    }

    pub const fn metadata(&self) -> &HrtfMetadata {
        &self.metadata
    }

    pub const fn reset(&mut self) {
        self.lp_left = 0.0;
        self.lp_right = 0.0;
        self.in_l = [0.0; HRTF_PARTITION_LEN];
        self.in_r = [0.0; HRTF_PARTITION_LEN];
        self.in_pos = 0;
        self.out_l = [0.0; HRTF_PARTITION_LEN];
        self.out_r = [0.0; HRTF_PARTITION_LEN];
        self.out_pos = 0;
        self.has_output = false;
    }

    /// Re-query interpolated HRTF filters if azimuth or distance moved significantly.
    /// Zero-allocation (reuses `self.filter_scratch`).
    fn update_filters(&mut self, params: &SpatialAudio) -> Result<(), HrtfError> {
        let az = virtual_speaker_azimuth_deg(params.mode, params.tuning);
        let radius = params.distance.clamp(0.0, 1.0).mul_add(1.4, 0.8);
        if (az - self.last_azimuth_deg).abs() < 0.25 && (radius - self.last_radius_m).abs() < 0.05 {
            return Ok(());
        }

        let (lx, ly, lz) = azimuth_to_cartesian(az, radius);
        self.sofa.filter(lx, ly, lz, &mut self.filter_scratch);
        self.left_src.set_filter(&self.filter_scratch)?;

        let (rx, ry, rz) = azimuth_to_cartesian(-az, radius);
        self.sofa.filter(rx, ry, rz, &mut self.filter_scratch);
        self.right_src.set_filter(&self.filter_scratch)?;

        self.last_azimuth_deg = az;
        self.last_radius_m = radius;
        Ok(())
    }

    /// Convolve the full `HRTF_PARTITION_LEN` staging block in place with zero allocations.
    fn process_partition(&mut self, mode: SpatialMode, distance: f32) {
        let _ = self
            .left_src
            .process_block(&self.in_l, &mut self.tmp_ll, &mut self.tmp_lr);
        let _ = self
            .right_src
            .process_block(&self.in_r, &mut self.tmp_rl, &mut self.tmp_rr);

        // Speakers mode uses lighter HRTF cross-ear depth so it stays natural on speakers.
        let cross_mix = match mode {
            SpatialMode::Headphone => 1.0_f32,
            SpatialMode::Speaker => 0.45_f32,
        };
        let norm = 0.72_f32;
        let lp_mix = (distance * 0.25).clamp(0.0, 0.25);
        let dist_gain = distance.mul_add(-0.18, 1.0).clamp(0.75, 1.0);

        for i in 0..HRTF_PARTITION_LEN {
            let left_sig = self.tmp_rl[i].mul_add(cross_mix, self.tmp_ll[i]) * norm;
            let right_sig = self.tmp_lr[i].mul_add(cross_mix, self.tmp_rr[i]) * norm;

            self.lp_left = (1.0 - lp_mix).mul_add(left_sig - self.lp_left, self.lp_left);
            self.lp_right = (1.0 - lp_mix).mul_add(right_sig - self.lp_right, self.lp_right);

            self.out_l[i] = (self.lp_left * dist_gain).clamp(-1.0, 1.0);
            self.out_r[i] = (self.lp_right * dist_gain).clamp(-1.0, 1.0);
        }
        self.out_pos = 0;
        self.has_output = true;
    }

    /// Process interleaved stereo `[L, R, L, R, ...]` samples in place without allocating.
    pub fn process_stereo(&mut self, samples: &mut [f32], params: &SpatialAudio) {
        let _ = self.update_filters(params);

        for frame in samples.as_chunks_mut::<2>().0 {
            let l_in = frame[0];
            let r_in = frame[1];

            let out_l = if self.has_output {
                self.out_l[self.out_pos]
            } else {
                0.0
            };
            let out_r = if self.has_output {
                self.out_r[self.out_pos]
            } else {
                0.0
            };
            self.out_pos += 1;

            self.in_l[self.in_pos] = l_in;
            self.in_r[self.in_pos] = r_in;
            self.in_pos += 1;

            if self.in_pos == HRTF_PARTITION_LEN {
                self.in_pos = 0;
                self.process_partition(params.mode, params.distance);
            } else if self.out_pos >= HRTF_PARTITION_LEN {
                self.out_pos = 0;
            }

            frame[0] = out_l;
            frame[1] = out_r;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_mit_kemar_datasets_load_and_resample_to_48k() {
        for preset in [SpatialPreset::MitKemarNormal, SpatialPreset::MitKemarLarge] {
            let ds = HrtfDataset::load_preset(preset, None, 48_000)
                .expect("bundled MIT KEMAR dataset must load");
            assert_eq!(ds.metadata.sample_rate, 48_000);
            assert!(ds.metadata.num_measurements >= 700);
            assert!(ds.metadata.filter_len > 0);
        }
    }

    #[test]
    fn hrtf_renderer_preserves_left_right_lateralization() {
        let ds = HrtfDataset::load_preset(SpatialPreset::MitKemarNormal, None, 48_000)
            .expect("load normal pinna");
        let params = SpatialAudio {
            enabled: true,
            mode: SpatialMode::Headphone,
            preset: SpatialPreset::MitKemarNormal,
            tuning: 0.5,
            distance: 0.25,
        };
        let mut renderer = ds.build_renderer(&params).expect("build renderer");

        // Feed a burst on Left input only; Left ear energy must exceed Right ear energy.
        let mut buf = vec![0.0_f32; 480 * 4];
        for i in 0..64_u16 {
            buf[usize::from(i) * 2] = 0.8 * (f32::from(i) * 0.35).sin();
        }
        renderer.process_stereo(&mut buf, &params);

        let mut left_energy = 0.0_f32;
        let mut right_energy = 0.0_f32;
        for frame in buf.as_chunks::<2>().0 {
            left_energy = frame[0].mul_add(frame[0], left_energy);
            right_energy = frame[1].mul_add(frame[1], right_energy);
        }
        assert!(
            left_energy > 0.01,
            "expected audible left output, got {left_energy}"
        );
        assert!(
            left_energy > right_energy * 1.2,
            "expected left ear louder than right ear for left input (L={left_energy}, R={right_energy})"
        );
    }

    #[test]
    fn classic_and_missing_custom_return_honest_errors() {
        assert!(matches!(
            HrtfDataset::load_preset(SpatialPreset::Classic, None, 48_000),
            Err(HrtfError::NotAnHrtfPreset)
        ));
        assert!(matches!(
            HrtfDataset::load_preset(SpatialPreset::Custom, None, 48_000),
            Err(HrtfError::MissingCustomPath)
        ));
        assert!(matches!(
            HrtfDataset::from_path(Path::new("does_not_exist_rustmix.sofa"), 48_000),
            Err(HrtfError::ReadFile { .. })
        ));
    }
}
