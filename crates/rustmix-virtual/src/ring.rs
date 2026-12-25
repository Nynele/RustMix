//! Bounded SPSC-friendly PCM ring buffer bridging USB/IP isochronous packets
//! and the `RustMix` audio/DSP engine.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Stereo 16-bit PCM sample frame (4 bytes: L i16, R i16).
pub const BYTES_PER_FRAME: usize = 4;
/// Default UAC1 sample rate (48 kHz).
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;
/// Stereo channel count.
pub const CHANNELS: u8 = 2;
/// Bytes per 1 ms Full-Speed isochronous frame at 48 kHz / 16-bit / stereo.
pub const BYTES_PER_MS: usize = (DEFAULT_SAMPLE_RATE as usize / 1_000) * BYTES_PER_FRAME;

/// Shared, bounded byte queue for 16-bit stereo interleaved PCM audio.
///
/// Overflow drops the oldest samples so latency stays bounded; underflow fills
/// with silence (`0`) and increments [`PcmBufferStats::underruns`].
#[derive(Clone, Debug)]
pub struct PcmRingBuffer {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug)]
struct Inner {
    buf: VecDeque<u8>,
    capacity: usize,
    bytes_written: u64,
    bytes_read: u64,
    overruns: u64,
    underruns: u64,
}

/// Snapshot of ring buffer health counters for spike telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PcmBufferStats {
    pub buffered_bytes: usize,
    pub capacity_bytes: usize,
    pub bytes_written: u64,
    pub bytes_read: u64,
    pub overruns: u64,
    pub underruns: u64,
}

impl PcmRingBuffer {
    /// Create a ring buffer sized to `capacity_ms` milliseconds of 48 kHz stereo 16-bit PCM.
    pub fn with_capacity_ms(capacity_ms: usize) -> Self {
        let capacity = capacity_ms.max(1) * BYTES_PER_MS;
        Self {
            inner: Arc::new(Mutex::new(Inner {
                buf: VecDeque::with_capacity(capacity),
                capacity,
                bytes_written: 0,
                bytes_read: 0,
                overruns: 0,
                underruns: 0,
            })),
        }
    }

    /// Push PCM bytes into the buffer. If full, oldest whole frames are dropped
    /// to preserve frame alignment and bound end-to-end latency.
    pub fn push(&self, data: &[u8]) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let needed = inner.buf.len().saturating_add(data.len());
        if needed > inner.capacity {
            let excess = needed - inner.capacity;
            // Keep stereo 16-bit frame alignment.
            let drop_bytes = excess.div_ceil(BYTES_PER_FRAME) * BYTES_PER_FRAME;
            let actual_drop = drop_bytes.min(inner.buf.len());
            inner.buf.drain(..actual_drop);
            inner.overruns = inner.overruns.saturating_add(1);
        }
        let copy_len = data.len().min(inner.capacity);
        let start = data.len().saturating_sub(copy_len);
        inner.buf.extend(&data[start..]);
        inner.bytes_written = inner.bytes_written.saturating_add(copy_len as u64);
    }

    /// Read exactly `out.len()` bytes into `out`. Any missing tail is zero-filled
    /// (silence) and counted as an underrun.
    pub fn pop(&self, out: &mut [u8]) -> usize {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let available = inner.buf.len().min(out.len());
        for (dst, src) in out[..available]
            .iter_mut()
            .zip(inner.buf.drain(..available))
        {
            *dst = src;
        }
        if available < out.len() {
            out[available..].fill(0);
            inner.underruns = inner.underruns.saturating_add(1);
        }
        inner.bytes_read = inner.bytes_read.saturating_add(available as u64);
        available
    }

    /// Current buffer telemetry snapshot.
    pub fn stats(&self) -> PcmBufferStats {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        PcmBufferStats {
            buffered_bytes: inner.buf.len(),
            capacity_bytes: inner.capacity,
            bytes_written: inner.bytes_written,
            bytes_read: inner.bytes_read,
            overruns: inner.overruns,
            underruns: inner.underruns,
        }
    }

    /// Clear queued audio without resetting cumulative counters.
    pub fn clear(&self) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.buf.clear();
    }
}

/// Convert interleaved 16-bit little-endian stereo PCM bytes into normalized `f32` samples.
pub fn pcm_s16le_to_f32(bytes: &[u8], out: &mut Vec<f32>) {
    out.clear();
    out.reserve(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]);
        out.push(f32::from(sample) / 32_768.0);
    }
}

/// Convert normalized `f32` samples (`-1.0..=1.0`) into interleaved 16-bit LE PCM bytes.
pub fn f32_to_pcm_s16le(samples: &[f32], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(samples.len() * 2);
    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        // Safe cast: clamped to [-32767.0, 32767.0].
        #[allow(clippy::cast_possible_truncation)]
        let q = (clamped * 32_767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_pop_round_trip() {
        let ring = PcmRingBuffer::with_capacity_ms(10);
        let input = [1u8, 2, 3, 4, 5, 6, 7, 8];
        ring.push(&input);

        let mut out = [0u8; 8];
        assert_eq!(ring.pop(&mut out), 8);
        assert_eq!(out, input);
        assert_eq!(ring.stats().underruns, 0);
        assert_eq!(ring.stats().overruns, 0);
    }

    #[test]
    fn underrun_zero_fills_tail() {
        let ring = PcmRingBuffer::with_capacity_ms(10);
        ring.push(&[9, 8, 7, 6]);
        let mut out = [0xFFu8; 8];
        assert_eq!(ring.pop(&mut out), 4);
        assert_eq!(out, [9, 8, 7, 6, 0, 0, 0, 0]);
        assert_eq!(ring.stats().underruns, 1);
    }

    #[test]
    fn overrun_drops_oldest_aligned_frames() {
        let ring = PcmRingBuffer::with_capacity_ms(1); // 192 bytes
        let first = vec![0xAAu8; BYTES_PER_MS];
        let second = vec![0xBBu8; 8];
        ring.push(&first);
        ring.push(&second);

        assert_eq!(ring.stats().buffered_bytes, BYTES_PER_MS);
        assert_eq!(ring.stats().overruns, 1);

        let mut out = vec![0u8; BYTES_PER_MS];
        ring.pop(&mut out);
        assert!(out[..BYTES_PER_MS - 8].iter().all(|&b| b == 0xAA));
        assert!(out[BYTES_PER_MS - 8..].iter().all(|&b| b == 0xBB));
    }
}
