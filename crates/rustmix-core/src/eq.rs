//! Parametric equalizer domain model for `RustMix` (RMX-7).
//!
//! Defines the editable ±12 dB curve bands, frequency regions, and macro
//! sliders (Bass / Voice / Treble). Whether the EQ can be applied in real time
//! depends on the active DSP path reported by [`crate::effects::DspCapability`].

use serde::{Deserialize, Serialize};

/// Minimum allowed gain per EQ band or macro slider (dB).
pub const EQ_MIN_GAIN_DB: f32 = -12.0;
/// Maximum allowed gain per EQ band or macro slider (dB).
pub const EQ_MAX_GAIN_DB: f32 = 12.0;
/// Minimum allowed center/cutoff frequency (Hz).
pub const EQ_MIN_FREQ_HZ: f32 = 20.0;
/// Maximum allowed center/cutoff frequency (Hz).
pub const EQ_MAX_FREQ_HZ: f32 = 20_000.0;
/// Minimum allowed filter Q factor.
pub const EQ_MIN_Q: f32 = 0.1;
/// Maximum allowed filter Q factor.
pub const EQ_MAX_Q: f32 = 18.0;

/// Canonical audible frequency regions shown along the EQ header bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqRegion {
    SubBass,
    Bass,
    LowMids,
    MidRange,
    UpperMids,
    Highs,
}

impl EqRegion {
    /// All six EQ regions in ascending frequency order.
    pub const ALL: [Self; 6] = [
        Self::SubBass,
        Self::Bass,
        Self::LowMids,
        Self::MidRange,
        Self::UpperMids,
        Self::Highs,
    ];

    /// Human-readable label for the region header.
    pub const fn label(self) -> &'static str {
        match self {
            Self::SubBass => "Sub Bass",
            Self::Bass => "Bass",
            Self::LowMids => "Low Mids",
            Self::MidRange => "Mid Range",
            Self::UpperMids => "Upper Mids",
            Self::Highs => "Highs",
        }
    }

    /// Approximate `(low_hz, high_hz)` bounds for this region.
    pub const fn freq_range_hz(self) -> (f32, f32) {
        match self {
            Self::SubBass => (20.0, 60.0),
            Self::Bass => (60.0, 250.0),
            Self::LowMids => (250.0, 500.0),
            Self::MidRange => (500.0, 2_000.0),
            Self::UpperMids => (2_000.0, 6_000.0),
            Self::Highs => (6_000.0, 20_000.0),
        }
    }

    /// Classify an arbitrary frequency (Hz) into its corresponding region.
    pub fn from_frequency_hz(freq_hz: f32) -> Self {
        let f = freq_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ);
        if f < 60.0 {
            Self::SubBass
        } else if f < 250.0 {
            Self::Bass
        } else if f < 500.0 {
            Self::LowMids
        } else if f < 2_000.0 {
            Self::MidRange
        } else if f < 6_000.0 {
            Self::UpperMids
        } else {
            Self::Highs
        }
    }
}

/// Filter topology for a parametric EQ band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    LowShelf,
    Peaking,
    HighShelf,
    HighPass,
    LowPass,
}

impl FilterKind {
    /// All supported filter topologies in UI display order.
    pub const ALL: [Self; 5] = [
        Self::LowShelf,
        Self::Peaking,
        Self::HighShelf,
        Self::HighPass,
        Self::LowPass,
    ];

    /// Human-readable filter type label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::LowShelf => "Low Shelf",
            Self::Peaking => "Peaking",
            Self::HighShelf => "High Shelf",
            Self::HighPass => "High Pass",
            Self::LowPass => "Low Pass",
        }
    }

    /// Compact 2-character badge label for tight UI slots.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::LowShelf => "LS",
            Self::Peaking => "PK",
            Self::HighShelf => "HS",
            Self::HighPass => "HP",
            Self::LowPass => "LP",
        }
    }

    /// Returns `true` when this filter topology uses the band's `gain_db` parameter.
    pub const fn uses_gain(self) -> bool {
        !matches!(self, Self::HighPass | Self::LowPass)
    }
}

/// A single editable band on the parametric EQ curve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    pub id: u8,
    pub enabled: bool,
    pub kind: FilterKind,
    /// Center or cutoff frequency in Hz (`20.0..=20_000.0`).
    pub frequency_hz: f32,
    /// Gain in dB (`-12.0..=12.0`). Ignored for pass filters.
    pub gain_db: f32,
    /// Quality factor (`0.1..=18.0`).
    pub q: f32,
}

impl EqBand {
    pub const fn new(id: u8, kind: FilterKind, frequency_hz: f32, gain_db: f32, q: f32) -> Self {
        Self {
            id,
            enabled: true,
            kind,
            frequency_hz: frequency_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ),
            gain_db: gain_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB),
            q: q.clamp(EQ_MIN_Q, EQ_MAX_Q),
        }
    }

    pub const fn set_frequency_hz(&mut self, frequency_hz: f32) {
        self.frequency_hz = frequency_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ);
    }

    pub const fn set_gain_db(&mut self, gain_db: f32) {
        self.gain_db = gain_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
    }

    pub const fn set_q(&mut self, q: f32) {
        self.q = q.clamp(EQ_MIN_Q, EQ_MAX_Q);
    }

    /// Frequency region this band currently sits in.
    pub fn region(&self) -> EqRegion {
        EqRegion::from_frequency_hz(self.frequency_hz)
    }
}

/// Quick macro sliders displayed below the EQ curve (`-12.0..=12.0` dB).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqMacroSliders {
    pub bass_db: f32,
    pub voice_db: f32,
    pub treble_db: f32,
}

impl Default for EqMacroSliders {
    fn default() -> Self {
        Self {
            bass_db: 0.0,
            voice_db: 0.0,
            treble_db: 0.0,
        }
    }
}

impl EqMacroSliders {
    pub const fn new(bass_db: f32, voice_db: f32, treble_db: f32) -> Self {
        Self {
            bass_db: bass_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB),
            voice_db: voice_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB),
            treble_db: treble_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB),
        }
    }

    pub const fn set_bass_db(&mut self, gain_db: f32) {
        self.bass_db = gain_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
    }

    pub const fn set_voice_db(&mut self, gain_db: f32) {
        self.voice_db = gain_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
    }

    pub const fn set_treble_db(&mut self, gain_db: f32) {
        self.treble_db = gain_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
    }

    pub fn is_flat(&self) -> bool {
        self.bass_db.abs() < f32::EPSILON
            && self.voice_db.abs() < f32::EPSILON
            && self.treble_db.abs() < f32::EPSILON
    }
}

/// Complete per-channel parametric equalizer configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParametricEq {
    pub enabled: bool,
    /// Input preamp gain applied before the filter cascade (`-12.0..=12.0` dB).
    #[serde(default)]
    pub preamp_db: f32,
    pub bands: Vec<EqBand>,
    pub macros: EqMacroSliders,
}

impl Default for ParametricEq {
    fn default() -> Self {
        Self::flat()
    }
}

impl ParametricEq {
    /// Default flat 6-band curve covering all six audible regions.
    pub fn flat() -> Self {
        Self {
            enabled: false,
            preamp_db: 0.0,
            bands: vec![
                EqBand::new(1, FilterKind::LowShelf, 40.0, 0.0, 0.707),
                EqBand::new(2, FilterKind::Peaking, 125.0, 0.0, 1.0),
                EqBand::new(3, FilterKind::Peaking, 350.0, 0.0, 1.0),
                EqBand::new(4, FilterKind::Peaking, 1_000.0, 0.0, 1.0),
                EqBand::new(5, FilterKind::Peaking, 3_500.0, 0.0, 1.0),
                EqBand::new(6, FilterKind::HighShelf, 10_000.0, 0.0, 0.707),
            ],
            macros: EqMacroSliders::default(),
        }
    }

    /// Default flat 12-node parametric curve spanning 31 Hz to 16 kHz.
    pub fn flat_12() -> Self {
        Self {
            enabled: false,
            preamp_db: 0.0,
            bands: vec![
                EqBand::new(1, FilterKind::LowShelf, 31.0, 0.0, 0.707),
                EqBand::new(2, FilterKind::Peaking, 63.0, 0.0, 1.0),
                EqBand::new(3, FilterKind::Peaking, 125.0, 0.0, 1.0),
                EqBand::new(4, FilterKind::Peaking, 250.0, 0.0, 1.0),
                EqBand::new(5, FilterKind::Peaking, 500.0, 0.0, 1.0),
                EqBand::new(6, FilterKind::Peaking, 1_000.0, 0.0, 1.0),
                EqBand::new(7, FilterKind::Peaking, 2_000.0, 0.0, 1.0),
                EqBand::new(8, FilterKind::Peaking, 3_500.0, 0.0, 1.0),
                EqBand::new(9, FilterKind::Peaking, 6_000.0, 0.0, 1.0),
                EqBand::new(10, FilterKind::Peaking, 10_000.0, 0.0, 1.0),
                EqBand::new(11, FilterKind::Peaking, 14_000.0, 0.0, 1.0),
                EqBand::new(12, FilterKind::HighShelf, 16_000.0, 0.0, 0.707),
            ],
            macros: EqMacroSliders::default(),
        }
    }

    /// Clamp and set input preamp gain (dB).
    pub const fn set_preamp_db(&mut self, preamp_db: f32) {
        self.preamp_db = preamp_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
    }

    /// Reset all bands, preamp, and macro sliders back to flat `0.0 dB`.
    pub fn reset(&mut self) {
        self.preamp_db = 0.0;
        for band in &mut self.bands {
            band.gain_db = 0.0;
            band.enabled = true;
        }
        self.macros = EqMacroSliders::default();
    }

    /// Iterate over bands belonging to the given audible region.
    pub fn bands_in_region(&self, region: EqRegion) -> impl Iterator<Item = &EqBand> {
        self.bands.iter().filter(move |b| b.region() == region)
    }

    /// True if preamp, every enabled band, and every macro slider is at `0.0 dB`.
    pub fn is_flat(&self) -> bool {
        self.preamp_db.abs() < f32::EPSILON
            && self.macros.is_flat()
            && self
                .bands
                .iter()
                .filter(|b| b.enabled)
                .all(|b| b.gain_db.abs() < f32::EPSILON)
    }

    pub fn set_band_gain_db(&mut self, index: usize, gain_db: f32) -> bool {
        self.bands.get_mut(index).is_some_and(|band| {
            band.set_gain_db(gain_db);
            true
        })
    }

    pub fn set_band_frequency_hz(&mut self, index: usize, frequency_hz: f32) -> bool {
        self.bands.get_mut(index).is_some_and(|band| {
            band.set_frequency_hz(frequency_hz);
            true
        })
    }

    pub fn set_band_q(&mut self, index: usize, q: f32) -> bool {
        self.bands.get_mut(index).is_some_and(|band| {
            band.set_q(q);
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_eq_covers_all_six_regions() {
        let eq = ParametricEq::flat();
        assert_eq!(eq.bands.len(), 6);
        assert!(eq.is_flat());
        for region in EqRegion::ALL {
            assert_eq!(eq.bands_in_region(region).count(), 1);
        }
    }

    #[test]
    fn band_and_macro_values_are_clamped() {
        let band = EqBand::new(1, FilterKind::Peaking, 50_000.0, 24.0, 100.0);
        assert!((band.frequency_hz - EQ_MAX_FREQ_HZ).abs() < f32::EPSILON);
        assert!((band.gain_db - EQ_MAX_GAIN_DB).abs() < f32::EPSILON);
        assert!((band.q - EQ_MAX_Q).abs() < f32::EPSILON);

        let macros = EqMacroSliders::new(-30.0, 5.0, 30.0);
        assert!((macros.bass_db - EQ_MIN_GAIN_DB).abs() < f32::EPSILON);
        assert!((macros.voice_db - 5.0).abs() < f32::EPSILON);
        assert!((macros.treble_db - EQ_MAX_GAIN_DB).abs() < f32::EPSILON);
    }

    #[test]
    fn eq_roundtrips_through_json() {
        let mut eq = ParametricEq::flat();
        eq.enabled = true;
        eq.set_band_gain_db(1, 3.5);
        eq.macros.set_voice_db(-2.0);
        let json = serde_json::to_string(&eq).expect("serialize");
        let decoded: ParametricEq = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(eq, decoded);
    }
}
