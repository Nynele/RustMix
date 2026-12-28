//! Bounded SPSC-friendly PCM ring buffer bridging USB/IP isochronous packets
//! and the `RustMix` audio/DSP engine.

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
    buf: Box<[u8]>,
    head: usize,
    len: usize,
    bytes_written: u64,
    bytes_read: u64,
    overruns: u64,
    underruns: u64,
}

impl Inner {
    fn push_slice(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let capacity = self.buf.len();
        let needed = self.len.saturating_add(data.len());
        if needed > capacity {
            let excess = needed - capacity;
            // Keep stereo 16-bit frame alignment.
            let drop_bytes = excess.div_ceil(BYTES_PER_FRAME) * BYTES_PER_FRAME;
            let actual_drop = drop_bytes.min(self.len);
            self.head = (self.head + actual_drop) % capacity;
            self.len -= actual_drop;
            self.overruns = self.overruns.saturating_add(1);
        }
        let copy_len = data.len().min(capacity);
        let start = data.len().saturating_sub(copy_len);
        let src = &data[start..];

        let tail = (self.head + self.len) % capacity;
        let first = copy_len.min(capacity - tail);
        self.buf[tail..tail + first].copy_from_slice(&src[..first]);
        let rest = copy_len - first;
        if rest > 0 {
            self.buf[..rest].copy_from_slice(&src[first..]);
        }
        self.len += copy_len;
        self.bytes_written = self.bytes_written.saturating_add(copy_len as u64);
    }

    fn pop_slice(&mut self, out: &mut [u8]) -> usize {
        let capacity = self.buf.len();
        let available = self.len.min(out.len());
        if available > 0 {
            let first = available.min(capacity - self.head);
            out[..first].copy_from_slice(&self.buf[self.head..self.head + first]);
            let rest = available - first;
            if rest > 0 {
                out[first..available].copy_from_slice(&self.buf[..rest]);
            }
            self.head = (self.head + available) % capacity;
            self.len -= available;
        }
        if available < out.len() {
            out[available..].fill(0);
            self.underruns = self.underruns.saturating_add(1);
        }
        self.bytes_read = self.bytes_read.saturating_add(available as u64);
        available
    }

    const fn stats(&self) -> PcmBufferStats {
        PcmBufferStats {
            buffered_bytes: self.len,
            capacity_bytes: self.buf.len(),
            bytes_written: self.bytes_written,
            bytes_read: self.bytes_read,
            overruns: self.overruns,
            underruns: self.underruns,
        }
    }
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
                buf: vec![0u8; capacity].into_boxed_slice(),
                head: 0,
                len: 0,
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
        if data.is_empty() {
            return;
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.push_slice(data);
    }

    /// Push multiple slices under a single mutex acquisition (e.g. all ISO packets in a URB).
    pub fn push_batch<I, S>(&self, slices: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<[u8]>,
    {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for slice in slices {
            inner.push_slice(slice.as_ref());
        }
    }

    /// Push contiguous slices described by `(start, end)` offsets inside `data` under a single lock.
    pub fn push_ranges(&self, data: &[u8], ranges: impl IntoIterator<Item = (usize, usize)>) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (start, end) in ranges {
            if start < end && end <= data.len() {
                inner.push_slice(&data[start..end]);
            }
        }
    }

    /// Read exactly `out.len()` bytes into `out`. Any missing tail is zero-filled
    /// (silence) and counted as an underrun.
    pub fn pop(&self, out: &mut [u8]) -> usize {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.pop_slice(out)
    }

    /// Read exactly `out.len()` bytes and return updated buffer telemetry under a single lock.
    pub fn pop_with_stats(&self, out: &mut [u8]) -> (usize, PcmBufferStats) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let available = inner.pop_slice(out);
        (available, inner.stats())
    }

    /// Read exactly `out.len()` bytes without updating underrun counters if skipped,
    /// returning `(bytes_read, stats)`. Used when a channel is muted or gain is zero.
    pub fn skip_and_stats(&self, len: usize) -> PcmBufferStats {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let capacity = inner.buf.len();
        let drop_len = inner.len.min(len);
        if drop_len > 0 {
            inner.head = (inner.head + drop_len) % capacity;
            inner.len -= drop_len;
            inner.bytes_read = inner.bytes_read.saturating_add(drop_len as u64);
        }
        inner.stats()
    }

    /// Drop oldest whole frames so at most `max_bytes` remain queued.
    /// Returns the number of discarded bytes.
    pub fn trim_to_max_bytes(&self, max_bytes: usize) -> usize {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let aligned_max = (max_bytes / BYTES_PER_FRAME) * BYTES_PER_FRAME;
        if inner.len <= aligned_max {
            return 0;
        }
        let drop_bytes = inner.len - aligned_max;
        let aligned_drop = drop_bytes.div_ceil(BYTES_PER_FRAME) * BYTES_PER_FRAME;
        let actual_drop = aligned_drop.min(inner.len);
        let capacity = inner.buf.len();
        inner.head = (inner.head + actual_drop) % capacity;
        inner.len -= actual_drop;
        inner.bytes_read = inner.bytes_read.saturating_add(actual_drop as u64);
        actual_drop
    }

    /// Current buffer telemetry snapshot.
    pub fn stats(&self) -> PcmBufferStats {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.stats()
    }

    /// Clear queued audio without resetting cumulative counters.
    pub fn clear(&self) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.head = 0;
        inner.len = 0;
    }
}

/// Convert interleaved 16-bit little-endian stereo PCM bytes into normalized `f32` samples.
pub fn pcm_s16le_to_f32(bytes: &[u8], out: &mut Vec<f32>) {
    let count = bytes.len() / 2;
    out.clear();
    out.reserve(count);
    let inv = 1.0_f32 / 32_768.0_f32;
    for &[lo, hi] in bytes.as_chunks::<2>().0 {
        out.push(f32::from(i16::from_le_bytes([lo, hi])) * inv);
    }
}

/// Convert normalized `f32` samples (`-1.0..=1.0`) into interleaved 16-bit LE PCM bytes.
pub fn f32_to_pcm_s16le(samples: &[f32], out: &mut Vec<u8>) {
    out.clear();
    out.resize(samples.len() * 2, 0);
    for (&sample, slot) in samples.iter().zip(out.as_chunks_mut::<2>().0) {
        let clamped = sample.clamp(-1.0, 1.0);
        // Safe cast: clamped to [-32767.0, 32767.0].
        #[allow(clippy::cast_possible_truncation)]
        let q = (clamped * 32_767.0).round() as i16;
        *slot = q.to_le_bytes();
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

    #[test]
    fn wrap_around_preserves_order() {
        let ring = PcmRingBuffer::with_capacity_ms(1); // 192 bytes
        let a = vec![0x11u8; 160];
        ring.push(&a);
        let mut tmp = vec![0u8; 160];
        assert_eq!(ring.pop(&mut tmp), 160);
        let b: Vec<u8> = (0u8..80).collect();
        ring.push(&b);
        let mut out = vec![0u8; 80];
        assert_eq!(ring.pop(&mut out), 80);
        assert_eq!(out, b);
    }

    #[test]
    fn trim_to_max_bytes_discards_oldest_aligned_frames() {
        let ring = PcmRingBuffer::with_capacity_ms(40);
        let first = vec![0x11u8; 20 * BYTES_PER_MS];
        let second = vec![0x22u8; 20 * BYTES_PER_MS];
        ring.push(&first);
        ring.push(&second);

        let dropped = ring.trim_to_max_bytes(20 * BYTES_PER_MS);
        assert_eq!(dropped, 20 * BYTES_PER_MS);
        assert_eq!(ring.stats().buffered_bytes, 20 * BYTES_PER_MS);

        let mut out = vec![0u8; 20 * BYTES_PER_MS];
        assert_eq!(ring.pop(&mut out), out.len());
        assert!(out.iter().all(|&b| b == 0x22));
    }
}
