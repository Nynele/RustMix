//! Pure-Rust mixing, `ChatMix`, gain/mute, and DSP hook state shared between
//! the UI/controller and the bidirectional WASAPI bridge threads.

use std::sync::{Arc, Mutex};

use crate::RustMixChannel;
use crate::ring::{PcmRingBuffer, f32_to_pcm_s16le, pcm_s16le_to_f32};

/// Canonical playback sink matching `rustmix_audio::AudioRenderStream::push_samples`.
///
/// The host app (`rustmix.exe`) implements this trait over the single canonical
/// WASAPI render stream from `rustmix-audio`, avoiding duplicate COM code.
pub trait PcmSink: Send {
    /// Enqueue interleaved stereo `f32` PCM samples (48 kHz) for physical output.
    fn push_samples(&mut self, samples: &[f32]) -> Result<(), String>;

    /// Optional human-readable name of the active physical output endpoint.
    fn device_name(&self) -> Option<&str> {
        None
    }
}

/// Canonical capture source matching `rustmix_audio::AudioCaptureStream`.
///
/// The host app (`rustmix.exe`) implements this trait over the single canonical
/// WASAPI capture stream from `rustmix-audio`, avoiding duplicate COM code.
pub trait PcmSource: Send {
    /// Non-blocking drain of interleaved stereo `f32` PCM samples (48 kHz)
    /// into `out`. Implementations should clear `out` before appending.
    fn drain_samples(&mut self, out: &mut Vec<f32>) -> Result<(), String>;

    /// Optional human-readable name of the active physical capture endpoint.
    fn device_name(&self) -> Option<&str> {
        None
    }
}

/// Optional per-channel audio processing hook invoked on interleaved stereo `f32`
/// frames (48 kHz) before mixing.
pub type ChannelDspHook = Box<dyn FnMut(RustMixChannel, &mut [f32]) + Send>;

/// Optional microphone DSP processing hook invoked on interleaved stereo `f32`
/// frames (48 kHz) before writing to the virtual `RustMix - Mic` ring buffer.
pub type MicDspHook = Box<dyn FnMut(&mut [f32]) + Send>;

/// Copy-only numeric snapshot of mixer controls for the real-time audio path
/// (avoids cloning `Option<String>` device IDs on every render/mic tick).
#[derive(Clone, Copy, Debug)]
pub struct BridgeNumericControls {
    pub channel_gains: [f32; 5],
    pub channel_mutes: [bool; 5],
    pub master_gain: f32,
    pub master_muted: bool,
    pub chatmix_balance: f32,
}

impl Default for BridgeNumericControls {
    fn default() -> Self {
        Self {
            channel_gains: [1.0; 5],
            channel_mutes: [false; 5],
            master_gain: 1.0,
            master_muted: false,
            chatmix_balance: 0.0,
        }
    }
}

impl BridgeNumericControls {
    pub const fn effective_render_gain(self, ch: RustMixChannel) -> f32 {
        if self.master_muted {
            return 0.0;
        }
        let idx = channel_index(ch);
        if self.channel_mutes[idx] {
            return 0.0;
        }
        let (game_mix, chat_mix) = chatmix_gains(self.chatmix_balance);
        let mix_factor = match ch {
            RustMixChannel::Game => game_mix,
            RustMixChannel::Chat => chat_mix,
            RustMixChannel::Media | RustMixChannel::Aux | RustMixChannel::Mic => 1.0,
        };
        let ch_gain = self.channel_gains[idx].clamp(0.0, 2.0);
        let master = self.master_gain.clamp(0.0, 2.0);
        ch_gain * mix_factor * master
    }

    pub const fn effective_mic_gain(self) -> f32 {
        let idx = channel_index(RustMixChannel::Mic);
        if self.channel_mutes[idx] {
            0.0
        } else {
            self.channel_gains[idx].clamp(0.0, 2.0)
        }
    }
}

/// Live mutable control state for the bidirectional audio bridge.
#[derive(Clone, Debug)]
pub struct BridgeControlsState {
    /// Per-channel linear gain (`0.0..=2.0`) indexed by `[Game, Chat, Media, Aux, Mic]`.
    pub channel_gains: [f32; 5],
    /// Per-channel mute flags indexed by `[Game, Chat, Media, Aux, Mic]`.
    pub channel_mutes: [bool; 5],
    /// Master output linear gain (`0.0..=2.0`).
    pub master_gain: f32,
    /// Master output mute flag.
    pub master_muted: bool,
    /// `ChatMix` balance in `-1.0..=1.0` (`-1` full Game, `0` both 1.0, `+1` full Chat).
    pub chatmix_balance: f32,
    /// Optional explicit physical render endpoint ID (skips `RustMix - *` automatically).
    pub output_device_id: Option<String>,
    /// Optional explicit physical capture endpoint ID (skips `RustMix - *` automatically).
    pub mic_device_id: Option<String>,
}

impl Default for BridgeControlsState {
    fn default() -> Self {
        Self {
            channel_gains: [1.0; 5],
            channel_mutes: [false; 5],
            master_gain: 1.0,
            master_muted: false,
            chatmix_balance: 0.0,
            output_device_id: None,
            mic_device_id: None,
        }
    }
}

impl BridgeControlsState {
    /// Compute the effective linear gain for a virtual render channel, applying
    /// channel mute/gain, `ChatMix` attenuation, and master mute/gain.
    pub const fn effective_render_gain(&self, ch: RustMixChannel) -> f32 {
        if self.master_muted {
            return 0.0;
        }
        let idx = channel_index(ch);
        if self.channel_mutes[idx] {
            return 0.0;
        }
        let (game_mix, chat_mix) = chatmix_gains(self.chatmix_balance);
        let mix_factor = match ch {
            RustMixChannel::Game => game_mix,
            RustMixChannel::Chat => chat_mix,
            RustMixChannel::Media | RustMixChannel::Aux | RustMixChannel::Mic => 1.0,
        };
        let ch_gain = self.channel_gains[idx].clamp(0.0, 2.0);
        let master = self.master_gain.clamp(0.0, 2.0);
        ch_gain * mix_factor * master
    }

    /// Compute the effective linear gain for `RustMix - Mic`.
    pub const fn effective_mic_gain(&self) -> f32 {
        let idx = channel_index(RustMixChannel::Mic);
        if self.channel_mutes[idx] {
            0.0
        } else {
            self.channel_gains[idx].clamp(0.0, 2.0)
        }
    }
}

/// Thread-safe handle for updating mixer controls while the bridge is running.
#[derive(Clone, Debug, Default)]
pub struct BridgeControls {
    inner: Arc<Mutex<BridgeControlsState>>,
}

impl BridgeControls {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create controls initialized with persisted mixer state before bridge threads start.
    pub fn with_initial(initial: BridgeControlsState) -> Self {
        Self {
            inner: Arc::new(Mutex::new(initial)),
        }
    }

    pub fn snapshot(&self) -> BridgeControlsState {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Allocation-free snapshot of numeric gain/mute/ChatMix controls for the hot audio loop.
    pub fn numeric_snapshot(&self) -> BridgeNumericControls {
        let s = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        BridgeNumericControls {
            channel_gains: s.channel_gains,
            channel_mutes: s.channel_mutes,
            master_gain: s.master_gain,
            master_muted: s.master_muted,
            chatmix_balance: s.chatmix_balance,
        }
    }

    pub fn set_channel_gain(&self, ch: RustMixChannel, gain: f32) {
        let mut s = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.channel_gains[channel_index(ch)] = if gain.is_finite() {
            gain.clamp(0.0, 2.0)
        } else {
            0.0
        };
    }

    pub fn set_channel_mute(&self, ch: RustMixChannel, muted: bool) {
        let mut s = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.channel_mutes[channel_index(ch)] = muted;
    }

    pub fn set_master_gain(&self, gain: f32) {
        let mut s = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.master_gain = if gain.is_finite() {
            gain.clamp(0.0, 2.0)
        } else {
            0.0
        };
    }

    pub fn set_master_mute(&self, muted: bool) {
        let mut s = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.master_muted = muted;
    }

    pub fn set_chatmix_balance(&self, balance: f32) {
        let mut s = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.chatmix_balance = if balance.is_finite() {
            balance.clamp(-1.0, 1.0)
        } else {
            0.0
        };
    }

    pub fn set_output_device(&self, device_id: Option<String>) {
        let mut s = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.output_device_id = device_id;
    }

    pub fn set_mic_device(&self, device_id: Option<String>) {
        let mut s = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.mic_device_id = device_id;
    }
}

/// Snapshot of live bridge health metrics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BridgeStats {
    pub render_running: bool,
    pub render_device_name: Option<String>,
    pub render_frames_written: u64,
    pub render_errors: u64,
    /// Cumulative ring-buffer underruns across the four virtual render channels.
    pub render_underruns: u64,
    /// Cumulative ring-buffer overruns across the four virtual render channels.
    pub render_overruns: u64,
    /// Estimated buffered virtual playback latency in milliseconds.
    pub estimated_latency_ms: f32,
    pub mic_running: bool,
    pub mic_device_name: Option<String>,
    pub mic_frames_pushed: u64,
    pub mic_errors: u64,
    /// Per-channel peak amplitude (`0.0..=1.0`) indexed by `[Game, Chat, Media, Aux, Mic]`.
    pub channel_peaks: [f32; 5],
    /// Post-mix master peak amplitude (`0.0..=1.0`).
    pub master_peak: f32,
    pub last_render_error: Option<String>,
    pub last_mic_error: Option<String>,
}

/// Ring buffer telemetry returned by [`mix_render_block_numeric`].
#[derive(Clone, Copy, Debug, Default)]
pub struct MixBlockTelemetry {
    pub channel_peaks: [f32; 4],
    pub master_peak: f32,
    pub underruns: u64,
    pub overruns: u64,
    pub max_buffered_bytes: usize,
}

/// Allocation-free render mixer that pops rings and collects buffer telemetry under
/// a single lock per channel.
pub fn mix_render_block_numeric(
    render_rings: &[(RustMixChannel, PcmRingBuffer); 4],
    controls: BridgeNumericControls,
    dsp_hook: Option<&mut ChannelDspHook>,
    frames: usize,
    raw_scratch: &mut Vec<u8>,
    ch_scratch: &mut Vec<f32>,
    mix_out: &mut Vec<f32>,
) -> MixBlockTelemetry {
    let samples = frames * 2;
    let byte_len = frames * 4;
    mix_out.clear();
    mix_out.resize(samples, 0.0);
    raw_scratch.resize(byte_len, 0);

    let mut ch_peaks = [0.0_f32; 4];
    let mut underruns = 0u64;
    let mut overruns = 0u64;
    let mut max_buffered = 0usize;
    let mut hook = dsp_hook;

    for (idx, (ch, ring)) in render_rings.iter().enumerate() {
        let gain = controls.effective_render_gain(*ch);
        if gain <= 0.0 {
            let rs = ring.skip_and_stats(byte_len);
            underruns = underruns.saturating_add(rs.underruns);
            overruns = overruns.saturating_add(rs.overruns);
            max_buffered = max_buffered.max(rs.buffered_bytes);
            continue;
        }
        let (available, rs) = ring.pop_with_stats(&mut raw_scratch[..byte_len]);
        underruns = underruns.saturating_add(rs.underruns);
        overruns = overruns.saturating_add(rs.overruns);
        max_buffered = max_buffered.max(rs.buffered_bytes);
        if available == 0 {
            continue;
        }
        pcm_s16le_to_f32(&raw_scratch[..byte_len], ch_scratch);
        if let Some(f) = hook.as_deref_mut() {
            f(*ch, ch_scratch);
        }
        let mut peak = 0.0_f32;
        for (dst, &src) in mix_out.iter_mut().zip(ch_scratch.iter()) {
            let scaled = src * gain;
            peak = peak.max(scaled.abs());
            *dst = src.mul_add(gain, *dst);
        }
        ch_peaks[idx] = peak.clamp(0.0, 1.0);
    }

    let mut master_peak = 0.0_f32;
    for sample in mix_out.iter_mut() {
        *sample = sample.clamp(-1.0, 1.0);
        master_peak = master_peak.max(sample.abs());
    }
    MixBlockTelemetry {
        channel_peaks: ch_peaks,
        master_peak,
        underruns,
        overruns,
        max_buffered_bytes: max_buffered,
    }
}

/// Mix `frames` stereo frames from the four virtual render rings.
///
/// Applies per-channel DSP, gain, `ChatMix`, and master gain, writes interleaved
/// stereo `f32` samples into `mix_out`, and returns `(channel_peaks[0..4], master_peak)`.
pub fn mix_render_block(
    render_rings: &[(RustMixChannel, PcmRingBuffer); 4],
    controls: &BridgeControlsState,
    dsp_hook: Option<&mut ChannelDspHook>,
    frames: usize,
    raw_scratch: &mut Vec<u8>,
    ch_scratch: &mut Vec<f32>,
    mix_out: &mut Vec<f32>,
) -> ([f32; 4], f32) {
    let numeric = BridgeNumericControls {
        channel_gains: controls.channel_gains,
        channel_mutes: controls.channel_mutes,
        master_gain: controls.master_gain,
        master_muted: controls.master_muted,
        chatmix_balance: controls.chatmix_balance,
    };
    let tel = mix_render_block_numeric(
        render_rings,
        numeric,
        dsp_hook,
        frames,
        raw_scratch,
        ch_scratch,
        mix_out,
    );
    (tel.channel_peaks, tel.master_peak)
}

/// Process captured stereo `f32` frames from the physical microphone using numeric controls.
pub fn process_mic_block_numeric(
    mic_ring: &PcmRingBuffer,
    controls: BridgeNumericControls,
    mic_dsp: Option<&mut MicDspHook>,
    samples: &mut [f32],
    pcm_out: &mut Vec<u8>,
) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let gain = controls.effective_mic_gain();
    if gain <= 0.0 {
        pcm_out.clear();
        pcm_out.resize(samples.len() * 2, 0);
        mic_ring.push(pcm_out);
        return 0.0;
    }
    if let Some(f) = mic_dsp {
        f(samples);
    }
    let mut peak = 0.0_f32;
    for s in samples.iter_mut() {
        *s = (*s * gain).clamp(-1.0, 1.0);
        peak = peak.max(s.abs());
    }
    f32_to_pcm_s16le(samples, pcm_out);
    mic_ring.push(pcm_out);
    peak
}

/// Process captured stereo `f32` frames from the physical microphone.
///
/// Applies optional mic DSP and gain/mute, pushes 16-bit LE stereo PCM into the
/// virtual `RustMix - Mic` ring buffer, and returns the output peak (`0.0..=1.0`).
pub fn process_mic_block(
    mic_ring: &PcmRingBuffer,
    controls: &BridgeControlsState,
    mic_dsp: Option<&mut MicDspHook>,
    samples: &mut [f32],
    pcm_out: &mut Vec<u8>,
) -> f32 {
    let numeric = BridgeNumericControls {
        channel_gains: controls.channel_gains,
        channel_mutes: controls.channel_mutes,
        master_gain: controls.master_gain,
        master_muted: controls.master_muted,
        chatmix_balance: controls.chatmix_balance,
    };
    process_mic_block_numeric(mic_ring, numeric, mic_dsp, samples, pcm_out)
}

/// Smooth linear ramp-in (`0.0 -> 1.0`) over the first `ramp_frames` frames.
///
/// Prevents any initial blast or click after bridge startup and becomes a
/// zero-cost no-op once `start_frame >= ramp_frames`.
pub fn apply_ramp_in(samples: &mut [f32], start_frame: u64, ramp_frames: u64) {
    if ramp_frames == 0 || start_frame >= ramp_frames {
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let denom = ramp_frames as f32;
    for (i, frame) in samples.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let f = start_frame.saturating_add(i as u64);
        if f >= ramp_frames {
            break;
        }
        #[allow(clippy::cast_precision_loss)]
        let gain = (f as f32 / denom).clamp(0.0, 1.0);
        frame[0] *= gain;
        frame[1] *= gain;
    }
}

/// `ChatMix` balance curve matching `rustmix_core::ChatMix`.
pub const fn chatmix_gains(balance: f32) -> (f32, f32) {
    let b = if balance.is_nan() {
        0.0
    } else {
        balance.clamp(-1.0, 1.0)
    };
    let game = if b > 0.0 { 1.0 - b } else { 1.0 };
    let chat = if b < 0.0 { 1.0 + b } else { 1.0 };
    (game.clamp(0.0, 1.0), chat.clamp(0.0, 1.0))
}

const fn channel_index(ch: RustMixChannel) -> usize {
    match ch {
        RustMixChannel::Game => 0,
        RustMixChannel::Chat => 1,
        RustMixChannel::Media => 2,
        RustMixChannel::Aux => 3,
        RustMixChannel::Mic => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chatmix_curve_matches_core_semantics() {
        assert_eq!(chatmix_gains(0.0), (1.0, 1.0));
        assert_eq!(chatmix_gains(-1.0), (1.0, 0.0));
        assert_eq!(chatmix_gains(1.0), (0.0, 1.0));
        assert!((chatmix_gains(0.5).0 - 0.5).abs() < f32::EPSILON);
        assert!((chatmix_gains(0.5).1 - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn cold_start_media_14_percent_with_200ms_ramp_never_blasts() {
        let init = BridgeControlsState {
            channel_gains: [1.0, 1.0, 0.14, 1.0, 1.0],
            master_gain: 1.0,
            ..BridgeControlsState::default()
        };
        let controls = BridgeControls::with_initial(init);
        let snap = controls.snapshot();

        let render_rings = [
            (RustMixChannel::Game, PcmRingBuffer::with_capacity_ms(40)),
            (RustMixChannel::Chat, PcmRingBuffer::with_capacity_ms(40)),
            (RustMixChannel::Media, PcmRingBuffer::with_capacity_ms(40)),
            (RustMixChannel::Aux, PcmRingBuffer::with_capacity_ms(40)),
        ];

        // Push full-scale (~1.0) stereo PCM into Media only (480 frames = 10 ms).
        let frames = 480usize;
        let full_scale = vec![1.0_f32; frames * 2];
        let mut pcm = Vec::new();
        f32_to_pcm_s16le(&full_scale, &mut pcm);

        let mut raw = Vec::new();
        let mut ch = Vec::new();
        let mut out = Vec::new();
        let ramp_frames = 9_600u64; // 200 ms at 48 kHz

        // Block 1: t = 0..10 ms -> starts at exact 0.0, never exceeds 14%.
        render_rings[2].1.push(&pcm);
        let (peaks0, _) = mix_render_block(
            &render_rings,
            &snap,
            None,
            frames,
            &mut raw,
            &mut ch,
            &mut out,
        );
        assert!(
            peaks0[2] <= 0.141,
            "Media pre-ramp peak {} exceeded 0.14",
            peaks0[2]
        );
        apply_ramp_in(&mut out, 0, ramp_frames);
        assert!(out[0].abs() < f32::EPSILON, "first sample must start muted");
        assert!(out[1].abs() < f32::EPSILON, "first sample must start muted");
        let block0_max = out.iter().fold(0.0_f32, |a, &s| a.max(s.abs()));
        assert!(
            block0_max < 0.01,
            "first 10ms should be well under 1%, got {block0_max}"
        );

        // Block at halfway (t = 100 ms): ~0.07 (half of 14%).
        render_rings[2].1.push(&pcm);
        mix_render_block(
            &render_rings,
            &snap,
            None,
            frames,
            &mut raw,
            &mut ch,
            &mut out,
        );
        apply_ramp_in(&mut out, 4_800, ramp_frames);
        assert!(
            (out[0] - 0.07).abs() < 0.005,
            "expected ~0.07 at 100ms, got {}",
            out[0]
        );

        // Block after ramp completes (t = 200 ms+): exact 14%, never 100%.
        render_rings[2].1.push(&pcm);
        let (peaks_done, master_done) = mix_render_block(
            &render_rings,
            &snap,
            None,
            frames,
            &mut raw,
            &mut ch,
            &mut out,
        );
        apply_ramp_in(&mut out, ramp_frames, ramp_frames);
        assert!(
            (out[0] - 0.14).abs() < 0.005,
            "expected ~0.14 after ramp, got {}",
            out[0]
        );
        assert!((peaks_done[2] - 0.14).abs() < 0.005);
        assert!((master_done - 0.14).abs() < 0.005);
    }

    #[test]
    fn mix_render_block_applies_gain_and_chatmix() {
        let rings = [
            (RustMixChannel::Game, PcmRingBuffer::with_capacity_ms(20)),
            (RustMixChannel::Chat, PcmRingBuffer::with_capacity_ms(20)),
            (RustMixChannel::Media, PcmRingBuffer::with_capacity_ms(20)),
            (RustMixChannel::Aux, PcmRingBuffer::with_capacity_ms(20)),
        ];
        // Push 1 stereo frame (0.5, 0.5) to Game and (0.25, 0.25) to Chat.
        let mut game_pcm = Vec::new();
        f32_to_pcm_s16le(&[0.5, 0.5], &mut game_pcm);
        rings[0].1.push(&game_pcm);
        let mut chat_pcm = Vec::new();
        f32_to_pcm_s16le(&[0.25, 0.25], &mut chat_pcm);
        rings[1].1.push(&chat_pcm);

        let controls = BridgeControlsState {
            chatmix_balance: 1.0, // mute Game, keep Chat
            ..Default::default()
        };

        let mut raw = Vec::new();
        let mut ch_buf = Vec::new();
        let mut mix = Vec::new();
        mix_render_block(&rings, &controls, None, 1, &mut raw, &mut ch_buf, &mut mix);

        assert_eq!(mix.len(), 2);
        assert!((mix[0] - 0.25).abs() < 0.002);
        assert!((mix[1] - 0.25).abs() < 0.002);
    }

    #[test]
    fn process_mic_block_pushes_pcm_to_ring() {
        let ring = PcmRingBuffer::with_capacity_ms(20);
        let controls = BridgeControlsState::default();
        let mut samples = [0.25_f32, -0.25, 0.5, -0.5];
        let mut pcm_out = Vec::new();
        process_mic_block(&ring, &controls, None, &mut samples, &mut pcm_out);

        assert_eq!(ring.stats().buffered_bytes, 8);
        let mut out = [0u8; 8];
        assert_eq!(ring.pop(&mut out), 8);
        let mut decoded = Vec::new();
        pcm_s16le_to_f32(&out, &mut decoded);
        assert!((decoded[0] - 0.25).abs() < 0.002);
        assert!((decoded[1] + 0.25).abs() < 0.002);
    }
}
