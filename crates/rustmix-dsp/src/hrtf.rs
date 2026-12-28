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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rustmix_core::{SpatialAudio, SpatialMode, SpatialPreset};
use sofar::reader::{Filter, OpenOptions, Sofar};
use sofar::render::{
    FadeCurve, FilterTransform, FilterTransition, PreparedFilter, Renderer, RendererPlan,
};
use thiserror::Error;

/// Partition size used by the uniformly partitioned FFT convolver.
/// 64 samples @ 48 kHz = 1.33 ms latency.
pub const HRTF_PARTITION_LEN: usize = 64;

/// Maximum allowed `.sofa` file size in bytes (64 MiB) to bound memory usage.
pub const MAX_SOFA_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum allowed FIR filter length per ear (4096 taps ≈ 85 ms @ 48 kHz).
pub const MAX_HRTF_FILTER_LEN: usize = 4_096;

/// Maximum allowed per-ear SOFA delay in seconds (250 ms) to bound delay lines.
pub const MAX_HRTF_DELAY_SECONDS: f32 = 0.25;

/// Crossfade length (in samples) when virtual speaker angles change live.
const HRTF_CROSSFADE_SAMPLES: usize = 256;

/// Preallocated return-queue capacity for retired stereo `PreparedFilter` handles.
const STEREO_FILTER_RETURN_CAPACITY: usize = 16;

/// Embedded MIT KEMAR (normal pinna) dataset — Copyright 1994 MIT Media Laboratory.
static MIT_KEMAR_NORMAL_SOFA: &[u8] =
    include_bytes!("../../../assets/hrtf/mit_kemar_normal_pinna.sofa");

/// Embedded MIT KEMAR (large pinna) dataset — Copyright 1994 MIT Media Laboratory.
static MIT_KEMAR_LARGE_SOFA: &[u8] =
    include_bytes!("../../../assets/hrtf/mit_kemar_large_pinna.sofa");

/// Errors raised when loading, validating, or updating a SOFA/HRTF dataset.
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
    #[error("SOFA file {path} is too large ({size_bytes} bytes; max {max_bytes} bytes)")]
    FileTooLarge {
        path: PathBuf,
        size_bytes: u64,
        max_bytes: u64,
    },
    #[error("SOFA buffer is too large ({size_bytes} bytes; max {max_bytes} bytes)")]
    BufferTooLarge { size_bytes: usize, max_bytes: u64 },
    #[error("invalid SOFA dataset: {0}")]
    Sofa(#[from] sofar::reader::Error),
    #[error("failed to initialize or update HRTF renderer: {0}")]
    Render(#[from] sofar::render::Error),
    #[error("SOFA dataset contains zero measurements or filter taps")]
    EmptyDataset,
    #[error("SOFA filter length ({filter_len} taps) exceeds maximum ({max_filter_len} taps)")]
    FilterTooLong {
        filter_len: usize,
        max_filter_len: usize,
    },
    #[error("SOFA dataset contains unsupported delay value ({value} samples)")]
    InvalidDelay { value: f32 },
    #[error("SOFA delay ({delay_seconds:.4} s) exceeds maximum ({max_delay_seconds:.4} s)")]
    DelayTooLarge {
        delay_seconds: f32,
        max_delay_seconds: f32,
    },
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
    max_delay_seconds: f32,
    max_delay_samples: usize,
    estimated_bytes: usize,
}

impl std::fmt::Debug for HrtfDataset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HrtfDataset")
            .field("metadata", &self.metadata)
            .field("max_delay_seconds", &self.max_delay_seconds)
            .field("estimated_bytes", &self.estimated_bytes)
            .finish_non_exhaustive()
    }
}

/// Validate all `Data.Delay` entries (in samples) and return the bounded max delay in seconds
/// and samples.
///
/// Rejects negative, non-finite, and excessively large delays explicitly instead of
/// silently discarding or clamping them.
fn validate_sofa_max_delay(
    delay_values: &[f32],
    sample_rate: f32,
) -> Result<(f32, usize), HrtfError> {
    let mut max_samples = 0.0_f32;
    for &value in delay_values {
        if !value.is_finite() || value < 0.0 {
            return Err(HrtfError::InvalidDelay { value });
        }
        if value > max_samples {
            max_samples = value;
        }
    }
    let sr = sample_rate.max(1.0);
    let max_delay_seconds = max_samples / sr;
    if !max_delay_seconds.is_finite() || max_delay_seconds > MAX_HRTF_DELAY_SECONDS {
        return Err(HrtfError::DelayTooLarge {
            delay_seconds: max_delay_seconds,
            max_delay_seconds: MAX_HRTF_DELAY_SECONDS,
        });
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let max_delay_samples = max_samples.ceil() as usize;
    Ok((max_delay_seconds, max_delay_samples))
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

    /// Load and validate a user-provided `.sofa` file from disk, checking the file size
    /// budget before reading it into memory.
    pub fn from_path(path: &Path, target_sample_rate: u32) -> Result<Self, HrtfError> {
        let meta = std::fs::metadata(path).map_err(|source| HrtfError::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;
        if meta.len() > MAX_SOFA_FILE_BYTES {
            return Err(HrtfError::FileTooLarge {
                path: path.to_path_buf(),
                size_bytes: meta.len(),
                max_bytes: MAX_SOFA_FILE_BYTES,
            });
        }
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
        if (bytes.len() as u64) > MAX_SOFA_FILE_BYTES {
            return Err(HrtfError::BufferTooLarge {
                size_bytes: bytes.len(),
                max_bytes: MAX_SOFA_FILE_BYTES,
            });
        }

        let sr = target_sample_rate.max(8_000);
        let sofa = OpenOptions::new()
            .sample_rate(sr as f32)
            .normalized(true)
            .open_data(bytes)?;

        if sofa.num_measurements() == 0 || sofa.filter_len() == 0 {
            return Err(HrtfError::EmptyDataset);
        }
        if sofa.filter_len() > MAX_HRTF_FILTER_LEN {
            return Err(HrtfError::FilterTooLong {
                filter_len: sofa.filter_len(),
                max_filter_len: MAX_HRTF_FILTER_LEN,
            });
        }
        let (max_delay_seconds, max_delay_samples) =
            validate_sofa_max_delay(&sofa.hrtf().data_delay.values, sofa.sample_rate())?;

        let plan = RendererPlan::builder_for(&sofa)
            .with_partition_len(HRTF_PARTITION_LEN)
            .build()?;

        let decoded_bytes = (sofa.num_measurements() as usize)
            .saturating_mul(2)
            .saturating_mul(sofa.filter_len())
            .saturating_mul(size_of::<f32>());
        let estimated_bytes = decoded_bytes.max(bytes.len());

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
            max_delay_seconds,
            max_delay_samples,
            estimated_bytes,
        })
    }

    /// Construct a real-time stereo renderer together with its off-thread [`HrtfFilterUpdater`].
    ///
    /// Call this on a worker/UI thread so FFT setup, delay allocation, and initial filter
    /// preparation never hit the audio callback.
    pub fn build_renderer_pair(
        &self,
        initial_params: &SpatialAudio,
    ) -> Result<(HrtfStereoRenderer, HrtfFilterUpdater), HrtfError> {
        HrtfStereoRenderer::new_pair(self, initial_params)
    }

    /// Construct a standalone real-time stereo binaural renderer using the initial
    /// spatial parameters.
    ///
    /// For live angle/distance updates off the audio thread, use [`Self::build_renderer_pair`].
    pub fn build_renderer(
        &self,
        initial_params: &SpatialAudio,
    ) -> Result<HrtfStereoRenderer, HrtfError> {
        let (renderer, _updater) = self.build_renderer_pair(initial_params)?;
        Ok(renderer)
    }

    /// Maximum validated per-ear delay in seconds for this dataset.
    pub const fn max_delay_seconds(&self) -> f32 {
        self.max_delay_seconds
    }

    /// Estimated heap footprint of the parsed dataset in bytes (used for cache byte budgets).
    pub const fn estimated_bytes(&self) -> usize {
        self.estimated_bytes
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

/// Compute `(azimuth_deg, radius_m)` from spatial audio parameters.
const fn spatial_coords(params: &SpatialAudio) -> (f32, f32) {
    let az = virtual_speaker_azimuth_deg(params.mode, params.tuning);
    let radius = params.distance.clamp(0.0, 1.0).mul_add(1.4, 0.8);
    (az, radius)
}

/// Single-slot atomic mailbox transferring a validated `(left, right)` prepared filter
/// pair together so both ears always swap in the exact same partition boundary and can
/// never partially publish.
struct StereoFilterMailbox {
    pending: Mutex<Option<(PreparedFilter, PreparedFilter)>>,
    returned: Mutex<Vec<PreparedFilter>>,
    connected: AtomicBool,
}

impl StereoFilterMailbox {
    fn new() -> Self {
        Self {
            pending: Mutex::new(None),
            returned: Mutex::new(Vec::with_capacity(STEREO_FILTER_RETURN_CAPACITY)),
            connected: AtomicBool::new(true),
        }
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    fn disconnect(&self) {
        self.connected.store(false, Ordering::Release);
    }

    /// Reclaim retired `PreparedFilter` handles off the audio thread without shrinking capacity.
    fn reclaim(&self) {
        let mut to_drop = Vec::new();
        if let Ok(mut guard) = self.returned.lock() {
            to_drop.extend(guard.drain(..));
        }
        drop(to_drop);
    }

    /// Atomically install a validated `(left, right)` pair into the single pending slot.
    fn publish_pair(&self, left: PreparedFilter, right: PreparedFilter) -> Result<(), HrtfError> {
        self.reclaim();
        if !self.is_connected() {
            return Err(HrtfError::Render(
                sofar::render::Error::RendererDisconnected,
            ));
        }
        let replaced = if let Ok(mut guard) = self.pending.lock() {
            if !self.is_connected() {
                return Err(HrtfError::Render(
                    sofar::render::Error::RendererDisconnected,
                ));
            }
            guard.replace((left, right))
        } else {
            return Err(HrtfError::Render(
                sofar::render::Error::RendererDisconnected,
            ));
        };
        drop(replaced);
        Ok(())
    }

    /// Non-blocking audio-thread adopt: swaps BOTH filters into `left_src` and `right_src`
    /// together only when both locks are uncontended and the preallocated return queue has
    /// room for displaced filters. Never allocates or drops filter storage on the audio thread.
    fn try_apply(&self, left_src: &mut Renderer, right_src: &mut Renderer) {
        let Ok(mut pending) = self.pending.try_lock() else {
            return;
        };
        let Ok(mut returned) = self.returned.try_lock() else {
            return;
        };
        while returned.len() < returned.capacity() {
            if let Some(old) = left_src.take_retired_filter() {
                returned.push(old);
            } else {
                break;
            }
        }
        while returned.len() < returned.capacity() {
            if let Some(old) = right_src.take_retired_filter() {
                returned.push(old);
            } else {
                break;
            }
        }
        if returned.len() + 2 > returned.capacity() {
            return;
        }
        let Some((left_f, right_f)) = pending.take() else {
            return;
        };
        // Both filters were validated against this exact plan and max_delay before publication;
        // if an error ever occurs, route rejected handles to `returned` so nothing drops here.
        match left_src.set_prepared_filter(left_f) {
            Ok(Some(old)) => returned.push(old),
            Ok(None) => {}
            Err(err) => {
                returned.push(err.filter);
                returned.push(right_f);
                return;
            }
        }
        match right_src.set_prepared_filter(right_f) {
            Ok(Some(old)) => returned.push(old),
            Ok(None) => {}
            Err(err) => {
                returned.push(err.filter);
            }
        }
    }
}

/// Validate delays of a prepared filter against the renderer's configured delay capacity.
fn validate_prepared_delay(
    prepared: &PreparedFilter,
    max_delay_samples: usize,
) -> Result<(), HrtfError> {
    for delay_samples in prepared.delay_samples() {
        if delay_samples > max_delay_samples {
            return Err(HrtfError::Render(
                sofar::render::Error::DelayExceedsCapacity {
                    delay_samples,
                    max_samples: max_delay_samples,
                },
            ));
        }
    }
    Ok(())
}

/// Prepare and validate both stereo filters before publishing them atomically into the
/// shared single-slot [`StereoFilterMailbox`].
fn prepare_and_publish_pair(
    mailbox: &StereoFilterMailbox,
    transform: &mut FilterTransform,
    max_delay_samples: usize,
    left_filter: &Filter,
    right_filter: &Filter,
) -> Result<(), HrtfError> {
    if !mailbox.is_connected() {
        return Err(HrtfError::Render(
            sofar::render::Error::RendererDisconnected,
        ));
    }

    let left_prepared = transform.prepare(left_filter)?;
    validate_prepared_delay(&left_prepared, max_delay_samples)?;
    let right_prepared = transform.prepare(right_filter)?;
    validate_prepared_delay(&right_prepared, max_delay_samples)?;

    mailbox.publish_pair(left_prepared, right_prepared)
}

/// Worker/UI-side handle that prepares and publishes live HRTF filter updates off the
/// audio thread for its paired [`HrtfStereoRenderer`].
pub struct HrtfFilterUpdater {
    metadata: HrtfMetadata,
    sofa: Arc<Sofar>,
    transform: FilterTransform,
    max_delay_samples: usize,
    mailbox: Arc<StereoFilterMailbox>,
    left_filter: Filter,
    right_filter: Filter,
    last_azimuth_deg: f32,
    last_radius_m: f32,
}

impl std::fmt::Debug for HrtfFilterUpdater {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HrtfFilterUpdater")
            .field("metadata", &self.metadata)
            .field("last_azimuth_deg", &self.last_azimuth_deg)
            .field("connected", &self.is_connected())
            .finish_non_exhaustive()
    }
}

impl HrtfFilterUpdater {
    pub const fn metadata(&self) -> &HrtfMetadata {
        &self.metadata
    }

    /// Whether the paired real-time renderer is still alive.
    pub fn is_connected(&self) -> bool {
        self.mailbox.is_connected()
    }

    /// Prepare and atomically publish updated L/R HRTF filters if virtual speaker
    /// azimuth or distance moved significantly.
    ///
    /// Runs entirely off the audio thread. Returns `Ok(true)` if a new pair was
    /// published, `Ok(false)` if unchanged, or `Err` without altering either ear.
    pub fn update(&mut self, params: &SpatialAudio) -> Result<bool, HrtfError> {
        let (az, radius) = spatial_coords(params);
        if (az - self.last_azimuth_deg).abs() < 0.25 && (radius - self.last_radius_m).abs() < 0.05 {
            self.reclaim();
            return Ok(false);
        }

        let (lx, ly, lz) = azimuth_to_cartesian(az, radius);
        self.sofa.filter(lx, ly, lz, &mut self.left_filter);

        let (rx, ry, rz) = azimuth_to_cartesian(-az, radius);
        self.sofa.filter(rx, ry, rz, &mut self.right_filter);

        prepare_and_publish_pair(
            &self.mailbox,
            &mut self.transform,
            self.max_delay_samples,
            &self.left_filter,
            &self.right_filter,
        )?;

        self.last_azimuth_deg = az;
        self.last_radius_m = radius;
        Ok(true)
    }

    /// Free returned filter storage off the audio thread when idle.
    pub fn reclaim(&mut self) {
        self.mailbox.reclaim();
    }
}

/// Zero-allocation stereo-to-binaural HRTF renderer backed by two `sofar`
/// partitioned convolvers fed through a single atomic [`StereoFilterMailbox`].
///
/// Filter preparation and publication happen off the audio thread via the paired
/// [`HrtfFilterUpdater`]. Processing never allocates or frees memory.
pub struct HrtfStereoRenderer {
    metadata: HrtfMetadata,
    left_src: Renderer,
    right_src: Renderer,
    mailbox: Arc<StereoFilterMailbox>,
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

impl Drop for HrtfStereoRenderer {
    fn drop(&mut self) {
        self.mailbox.disconnect();
    }
}

impl std::fmt::Debug for HrtfStereoRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HrtfStereoRenderer")
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

impl HrtfStereoRenderer {
    fn new_pair(
        dataset: &HrtfDataset,
        initial_params: &SpatialAudio,
    ) -> Result<(Self, HrtfFilterUpdater), HrtfError> {
        let transition = FilterTransition::Crossfade {
            duration_samples: HRTF_CROSSFADE_SAMPLES,
            curve: FadeCurve::CosineSquared,
        };
        let mut left_src = Renderer::builder(&dataset.plan)
            .with_filter_transition(transition)
            .with_max_delay(dataset.max_delay_seconds)
            .build()?;
        let mut right_src = Renderer::builder(&dataset.plan)
            .with_filter_transition(transition)
            .with_max_delay(dataset.max_delay_seconds)
            .build()?;

        let (az, radius) = spatial_coords(initial_params);
        let mut left_filter = dataset.sofa.new_filter();
        let mut right_filter = dataset.sofa.new_filter();
        let (lx, ly, lz) = azimuth_to_cartesian(az, radius);
        dataset.sofa.filter(lx, ly, lz, &mut left_filter);
        let (rx, ry, rz) = azimuth_to_cartesian(-az, radius);
        dataset.sofa.filter(rx, ry, rz, &mut right_filter);

        // Prepare and validate both ears before installing either.
        let mut transform = dataset.plan.filter_transform();
        let left_prepared = transform.prepare(&left_filter)?;
        validate_prepared_delay(&left_prepared, dataset.max_delay_samples)?;
        let right_prepared = transform.prepare(&right_filter)?;
        validate_prepared_delay(&right_prepared, dataset.max_delay_samples)?;
        let _ = left_src
            .set_prepared_filter(left_prepared)
            .map_err(|e| HrtfError::Render(e.reason))?;
        let _ = right_src
            .set_prepared_filter(right_prepared)
            .map_err(|e| HrtfError::Render(e.reason))?;

        let mailbox = Arc::new(StereoFilterMailbox::new());

        let renderer = Self {
            metadata: dataset.metadata.clone(),
            left_src,
            right_src,
            mailbox: Arc::clone(&mailbox),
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

        let updater = HrtfFilterUpdater {
            metadata: dataset.metadata.clone(),
            sofa: Arc::clone(&dataset.sofa),
            transform,
            max_delay_samples: dataset.max_delay_samples,
            mailbox,
            left_filter,
            right_filter,
            last_azimuth_deg: az,
            last_radius_m: radius,
        };

        Ok((renderer, updater))
    }

    pub const fn metadata(&self) -> &HrtfMetadata {
        &self.metadata
    }

    /// Clear staging buffers and both underlying convolvers without allocating.
    pub fn reset(&mut self) {
        self.left_src.reset();
        self.right_src.reset();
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

    /// Convolve the full `HRTF_PARTITION_LEN` staging block in place with zero allocations.
    fn process_partition(&mut self, mode: SpatialMode, distance: f32) {
        // Atomically adopt any pending (left, right) filter pair before running both ears.
        self.mailbox
            .try_apply(&mut self.left_src, &mut self.right_src);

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

    /// Process interleaved stereo `[L, R, L, R, ...]` samples in place without allocating
    /// or freeing memory. Pending stereo filter pairs from [`HrtfFilterUpdater`] are adopted
    /// atomically at partition boundaries.
    pub fn process_stereo(&mut self, samples: &mut [f32], params: &SpatialAudio) {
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
            assert!(ds.max_delay_seconds() >= 0.0);
            assert!(ds.estimated_bytes() >= 1_000_000);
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
    fn hrtf_reset_clears_convolver_history() {
        let ds = HrtfDataset::load_preset(SpatialPreset::MitKemarNormal, None, 48_000)
            .expect("load normal pinna");
        let params = SpatialAudio {
            enabled: true,
            mode: SpatialMode::Headphone,
            preset: SpatialPreset::MitKemarNormal,
            tuning: 0.0,
            distance: 0.25,
        };
        let mut renderer = ds.build_renderer(&params).expect("build renderer");

        // Process an impulse burst so multi-partition convolver history is populated.
        let mut impulse = vec![0.0_f32; HRTF_PARTITION_LEN * 4];
        impulse[0] = 0.9;
        impulse[1] = 0.9;
        renderer.process_stereo(&mut impulse, &params);

        renderer.reset();

        // Silence after reset must produce exact silence (no leaked convolution tail).
        let mut silence = vec![0.0_f32; HRTF_PARTITION_LEN * 16];
        renderer.process_stereo(&mut silence, &params);
        let peak = silence.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
        assert!(peak < 1e-6, "expected silence after reset, got peak {peak}");
    }

    #[test]
    fn validate_delay_accepts_valid_and_rejects_invalid_or_excessive() {
        let (ok, samples) =
            validate_sofa_max_delay(&[0.0, 24.0, 48.0], 48_000.0).expect("valid delays");
        assert!((ok - (48.0 / 48_000.0)).abs() < 1e-6);
        assert_eq!(samples, 48);

        assert!(matches!(
            validate_sofa_max_delay(&[-1.0, 0.0], 48_000.0),
            Err(HrtfError::InvalidDelay { .. })
        ));
        assert!(matches!(
            validate_sofa_max_delay(&[f32::NAN], 48_000.0),
            Err(HrtfError::InvalidDelay { .. })
        ));
        assert!(matches!(
            validate_sofa_max_delay(&[f32::INFINITY], 48_000.0),
            Err(HrtfError::InvalidDelay { .. })
        ));
        assert!(matches!(
            validate_sofa_max_delay(&[48_000.0], 48_000.0),
            Err(HrtfError::DelayTooLarge { .. })
        ));
    }

    #[test]
    fn filter_delay_is_preserved_when_enabled() {
        let plan = RendererPlan::builder(64)
            .with_sample_rate(48_000.0)
            .with_partition_len(HRTF_PARTITION_LEN)
            .build()
            .expect("plan");
        let mut left_raw = Renderer::builder(&plan)
            .with_max_delay(24.0 / 48_000.0)
            .build()
            .expect("left renderer");
        let mut filter = Filter::new(64);
        filter.left[0] = 1.0;
        filter.right[0] = 1.0;
        filter.ldelay = 0.0;
        filter.rdelay = 24.0 / 48_000.0;
        left_raw.set_filter(&filter).expect("set filter with delay");

        let mut input = [0.0_f32; HRTF_PARTITION_LEN];
        input[0] = 1.0;
        let mut out_l = [0.0_f32; HRTF_PARTITION_LEN];
        let mut out_r = [0.0_f32; HRTF_PARTITION_LEN];
        left_raw
            .process_block(&input, &mut out_l, &mut out_r)
            .expect("process");
        let peak_l = out_l
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map(|(i, _)| i);
        let peak_r = out_r
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map(|(i, _)| i);
        assert_eq!(peak_l, Some(0));
        assert_eq!(peak_r, Some(24));
    }

    #[test]
    fn failed_filter_pair_update_and_disconnect_leave_both_sources_unchanged() {
        let plan = RendererPlan::builder(64)
            .with_sample_rate(48_000.0)
            .with_partition_len(HRTF_PARTITION_LEN)
            .build()
            .expect("plan");
        let mut transform = plan.filter_transform();

        let mut init_filter = Filter::new(64);
        init_filter.left[0] = 1.0;
        init_filter.right[0] = 1.0;

        let mut left_src = Renderer::builder(&plan).build().expect("left");
        let mut right_src = Renderer::builder(&plan).build().expect("right");
        left_src.set_filter(&init_filter).expect("init left");
        right_src.set_filter(&init_filter).expect("init right");
        let mailbox = Arc::new(StereoFilterMailbox::new());

        // 1. Valid left filter, malformed right filter (NaN tap) -> neither published.
        let mut new_left = Filter::new(64);
        new_left.left[0] = 0.25;
        new_left.right[0] = 0.25;
        let mut bad_right = Filter::new(64);
        bad_right.left[0] = f32::NAN;
        bad_right.right[0] = 0.25;

        assert!(
            prepare_and_publish_pair(&mailbox, &mut transform, 0, &new_left, &bad_right).is_err(),
            "expected error for NaN tap in right filter"
        );
        mailbox.try_apply(&mut left_src, &mut right_src);

        let mut input = [0.0_f32; HRTF_PARTITION_LEN];
        input[0] = 1.0;
        let mut ll = [0.0_f32; HRTF_PARTITION_LEN];
        let mut lr = [0.0_f32; HRTF_PARTITION_LEN];
        let mut rl = [0.0_f32; HRTF_PARTITION_LEN];
        let mut rr = [0.0_f32; HRTF_PARTITION_LEN];
        left_src.process_block(&input, &mut ll, &mut lr).expect("l");
        right_src
            .process_block(&input, &mut rl, &mut rr)
            .expect("r");
        assert!((ll[0] - 1.0).abs() < 1e-5);
        assert!((rl[0] - 1.0).abs() < 1e-5);

        // 2. Valid stereo pair publishes atomically into one slot so both ears update together.
        let mut good_right = Filter::new(64);
        good_right.left[0] = 0.5;
        good_right.right[0] = 0.5;
        prepare_and_publish_pair(&mailbox, &mut transform, 0, &new_left, &good_right)
            .expect("atomic pair publish");
        mailbox.try_apply(&mut left_src, &mut right_src);
        left_src.process_block(&input, &mut ll, &mut lr).expect("l");
        right_src
            .process_block(&input, &mut rl, &mut rr)
            .expect("r");
        assert!((ll[0] - 0.25).abs() < 1e-5);
        assert!((rl[0] - 0.5).abs() < 1e-5);

        // 3. Disconnected mailbox refuses publication completely (zero partial publish).
        mailbox.disconnect();
        assert!(matches!(
            prepare_and_publish_pair(&mailbox, &mut transform, 0, &init_filter, &init_filter),
            Err(HrtfError::Render(
                sofar::render::Error::RendererDisconnected
            ))
        ));
    }

    #[test]
    fn updater_publishes_live_angle_change_off_audio_thread() {
        let ds = HrtfDataset::load_preset(SpatialPreset::MitKemarNormal, None, 48_000)
            .expect("load normal pinna");
        let params = SpatialAudio {
            enabled: true,
            mode: SpatialMode::Headphone,
            preset: SpatialPreset::MitKemarNormal,
            tuning: -1.0,
            distance: 0.2,
        };
        let (mut renderer, mut updater) = ds.build_renderer_pair(&params).expect("pair");
        assert!(updater.is_connected());
        assert!(!updater.update(&params).expect("unchanged"));

        let widened = SpatialAudio {
            tuning: 1.0,
            distance: 0.6,
            ..params
        };
        assert!(updater.update(&widened).expect("published update"));

        let mut buf = vec![0.0_f32; HRTF_PARTITION_LEN * 8];
        for i in 0..64_u16 {
            buf[usize::from(i) * 2] = 0.7 * (f32::from(i) * 0.3).sin();
        }
        renderer.process_stereo(&mut buf, &widened);
        updater.reclaim();
        assert!(buf.iter().any(|s| s.abs() > 1e-4));
    }

    #[test]
    fn oversized_buffer_is_rejected_before_parsing() {
        let big = vec![0_u8; usize::try_from(MAX_SOFA_FILE_BYTES).expect("fits") + 1];
        assert!(matches!(
            HrtfDataset::from_bytes(&big, SpatialPreset::Custom, "big".to_owned(), None, 48_000),
            Err(HrtfError::BufferTooLarge { .. })
        ));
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
