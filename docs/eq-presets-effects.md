# EQ, Presets, and Effects (RMX-7 / RMX-9)

> Status: domain model + pure-Rust DSP building blocks ready; **not yet wired to live Windows output audio** because Phase 1 uses WASAPI session-volume APIs only (see [architecture.md](architecture.md), RMX-1).

## Honest Capability Status (v0.1 / Phase 1)

- **What is real today:** the DSP code in `rustmix-dsp` genuinely processes `f32` audio buffers that RustMix itself captures or owns (biquad EQ, volume boost, smart volume, basic stereo width/crossfeed/distance) and computes exact `±12 dB` magnitude response curves for the UI.
- **What waits for Phase 2:** `ISimpleAudioVolume` can only adjust per-session volume and mute. It **cannot** insert EQ, spatial processing, volume boost, or smart volume into another app's shared-mode Windows audio stream. Per-channel processing for arbitrary apps requires either:
  1. A **signed virtual audio driver** exposing per-channel endpoints (`Game`, `Chat`, `Media`, `Aux`) routed through RustMix's user-mode DSP pipeline (Phase 2), or
  2. A signed **APO (Audio Processing Object)** attached to an endpoint.

Because of this, the domain model exposes `DspCapability`:

- `DspCapability::phase1_unavailable()` returns `Unavailable { reason }` explaining the virtual-driver requirement.
- **UI rule:** Any screen rendering EQ, presets, or effects while `DspCapability` is `Unavailable` must disable live toggles or clearly mark them as *"Unavailable in v0.1 — requires virtual audio driver (Phase 2)"*. No decorative controls pretending to insert EQ into other apps.

## What Is Implemented

### `rustmix-core` (platform-agnostic domain model)

- **`eq.rs` (RMX-7):**
  - Six canonical audible regions (`EqRegion`): Sub Bass (20–60 Hz), Bass (60–250 Hz), Low Mids (250–500 Hz), Mid Range (500–2 kHz), Upper Mids (2–6 kHz), Highs (6–20 kHz).
  - Parametric bands (`EqBand`) supporting `LowShelf`, `Peaking`, `HighShelf`, `HighPass`, and `LowPass`, clamped to `20 Hz–20 kHz`, `±12 dB`, `Q 0.1–18.0`.
  - Macro sliders (`EqMacroSliders`): **Bass**, **Voice**, and **Treble** (`±12 dB`).
  - `ParametricEq::flat()` default 6-band curve + JSON serialization.
- **`preset.rs` (RMX-7):**
  - `PresetLibrary` scoped per `ChannelId` with case-insensitive search (name & tags), custom preset CRUD, and **9 favorite slots** (`MAX_FAVORITE_SLOTS = 9`).
  - Built-in presets are original neutral RustMix starting points (`Flat`, `Warm Balance`, `Voice Clarity`). No third-party names, curves, or assets are copied.
  - Deleting a custom preset clears any favorite slot referencing it; built-in presets cannot be deleted.
- **`effects.rs` (RMX-9):**
  - `SpatialAudio`: `Headphone` / `Speaker` mode, Performance (`-1.0`) to Immersion (`+1.0`) tuning, and distance (`0.0..=1.0`).
  - `VolumeBoost`: `0.0..=12.0 dB` makeup gain.
  - `SmartVolume`: automatic loudness leveling amount (`0.0..=1.0`) and target RMS level (`-24.0..=0.0 dBFS`).
  - `DspCapability`: explicit honesty gate for UI and engine wiring.

### `rustmix-dsp` (pure-Rust, no COM)

- **`biquad.rs`:** RBJ Audio EQ Cookbook second-order IIR filters (`f64` coefficients, `f32` samples) plus exact transfer-function `magnitude_db()`.
- **`eq.rs`:** `ParametricEqProcessor` for multi-channel interleaved processing and `response_curve_db()` / `log_frequency_axis()` to plot the exact `±12 dB` curve in the UI.
- **`effects.rs`:** `apply_volume_boost`, `SmartVolumeProcessor` (envelope-following leveler), and `SpatialProcessor` (basic stereo width / headphone crossfeed / distance attenuation — explicitly *not* proprietary HRTF or virtual 7.1 surround).

## UI Layout Notes (Functional Reference Only)

When integrated into the native UI (RMX-5):

1. **Preset bar:** active preset indicator, favorite toggle, menu, search input, and **9 favorite slots** (`Favorites (N/9)`).
2. **Equalizer:** enable toggle, 6 region headers (`Sub Bass` … `Highs`), interactive `±12 dB` log-frequency (`20 Hz–20 kHz`) curve driven by `response_curve_db()`, and `Bass` / `Voice` / `Treble` macro sliders.
3. **Spatial Audio:** enable toggle, `Headphone` / `Speaker` selector, `Performance ↔ Immersion` tuning slider, and `Distance` slider.
4. **Volume Boost & Smart Volume:** enable toggles + gain/level sliders, clearly gated by `DspCapability`.
