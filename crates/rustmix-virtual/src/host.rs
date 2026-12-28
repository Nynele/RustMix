//! High-level RAII host for `rustmix.exe`.
//!
//! Starts the loopback USB/IP server, auto-attaches all 5 `RustMix` virtual
//! endpoints via unmodified `usbip-win2`, runs the pure-Rust bidirectional
//! PCM bridge against the caller's canonical [`PcmSink`] / [`PcmSource`]
//! (implemented over `rustmix-audio`'s `AudioRenderStream` / `AudioCaptureStream`),
//! and detaches **only** its own attached ports cleanly on drop/exit.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::mixer::{
    BridgeControls, BridgeControlsState, BridgeStats, ChannelDspHook, MicDspHook, PcmSink,
    PcmSource, apply_ramp_in, mix_render_block_numeric, process_mic_block_numeric,
};
use crate::ring::{BYTES_PER_FRAME, BYTES_PER_MS, DEFAULT_SAMPLE_RATE, PcmRingBuffer};
use crate::timer::HighResTimer;
use crate::usbip_cli::{attach_local, default_usbip_exe, detach_port, parse_attached_port};
use crate::{RustMixChannel, ServerStats, UsbIpServer, create_all_channels};

/// Maximum stereo frames drained per single render pump tick (20 ms at 48 kHz).
const MAX_BLOCK_FRAMES: usize = (DEFAULT_SAMPLE_RATE as usize * 20) / 1_000;
/// Maximum backlog drift allowed before resyncing clock (40 ms at 48 kHz).
const MAX_CATCHUP_FRAMES: u64 = (DEFAULT_SAMPLE_RATE as u64 * 40) / 1_000;
/// Target steady sleep interval between pump iterations (4 ms = 250 Hz with `HighResTimer`).
const BRIDGE_POLL_MS: u64 = 4;
/// Minimum frames to mix on a tick so tiny wakeups don't cause excessive overhead.
const MIN_BLOCK_FRAMES: usize = (DEFAULT_SAMPLE_RATE as usize * 2) / 1_000;
/// Smooth cold-start ramp-in duration (`200 ms` at 48 kHz) from muted to saved level.
const STARTUP_RAMP_IN_FRAMES: u64 = (DEFAULT_SAMPLE_RATE as u64 * 200) / 1_000;

/// Resynchronize the monotonic render clock after a scheduling stall while
/// discarding stale queued input above a single `MAX_BLOCK_FRAMES` mix block.
fn resync_render_clock(
    target_frames: u64,
    total_frames_emitted: &mut u64,
    render_rings: &[(RustMixChannel, PcmRingBuffer)],
) -> bool {
    let owed = target_frames.saturating_sub(*total_frames_emitted);
    if owed <= MAX_CATCHUP_FRAMES {
        return false;
    }
    *total_frames_emitted = target_frames.saturating_sub(MAX_BLOCK_FRAMES as u64);
    let max_bytes = MAX_BLOCK_FRAMES * BYTES_PER_FRAME;
    for (_, ring) in render_rings {
        ring.trim_to_max_bytes(max_bytes);
    }
    true
}

/// Configuration for [`VirtualAudioHost`].
#[derive(Clone, Copy, Debug)]
pub struct HostConfig {
    /// Loopback TCP port (`0` selects an ephemeral free port — recommended).
    pub tcp_port: u16,
    /// Per-device PCM ring buffer size in milliseconds (default: `40`).
    pub buffer_ms: usize,
    /// Automatically attach the 5 virtual devices via `usbip.exe` if installed.
    pub auto_attach: bool,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            tcp_port: 0,
            buffer_ms: 40,
            auto_attach: true,
        }
    }
}

/// Complete virtual audio subsystem owned by `rustmix.exe`.
pub struct VirtualAudioHost {
    server: UsbIpServer,
    controls: BridgeControls,
    bridge_stop: Arc<AtomicBool>,
    bridge_stats: Arc<Mutex<BridgeStats>>,
    render_thread: Option<JoinHandle<()>>,
    mic_thread: Option<JoinHandle<()>>,
    attached_ports: Vec<u32>,
    extra_attached_ports: Arc<Mutex<Vec<u32>>>,
    attach_stop: Arc<AtomicBool>,
    attach_thread: Option<JoinHandle<()>>,
    usbip_installed: bool,
}

impl VirtualAudioHost {
    /// Start the USB/IP server, optionally attach all 5 devices via `usbip-win2`,
    /// and launch the bidirectional PCM bridge over the canonical `rustmix-audio`
    /// [`PcmSink`] and [`PcmSource`] streams.
    pub fn start(
        config: HostConfig,
        sink: Option<Box<dyn PcmSink>>,
        source: Option<Box<dyn PcmSource>>,
        channel_dsp: Option<ChannelDspHook>,
        mic_dsp: Option<MicDspHook>,
    ) -> io::Result<Self> {
        Self::start_with_controls(
            config,
            BridgeControlsState::default(),
            sink,
            source,
            channel_dsp,
            mic_dsp,
        )
    }

    /// Start the USB/IP server and bridge threads with persisted [`BridgeControlsState`]
    /// already applied **before** the render thread mixes its first sample, plus a
    /// smooth `200 ms` ramp-in from silence so audio never blasts at 100% on open.
    #[allow(clippy::too_many_lines)]
    pub fn start_with_controls(
        config: HostConfig,
        initial_controls: BridgeControlsState,
        sink: Option<Box<dyn PcmSink>>,
        source: Option<Box<dyn PcmSource>>,
        channel_dsp: Option<ChannelDspHook>,
        mic_dsp: Option<MicDspHook>,
    ) -> io::Result<Self> {
        let devices = create_all_channels(config.buffer_ms);
        let render_rings = [
            (RustMixChannel::Game, devices[0].ring.clone()),
            (RustMixChannel::Chat, devices[1].ring.clone()),
            (RustMixChannel::Media, devices[2].ring.clone()),
            (RustMixChannel::Aux, devices[3].ring.clone()),
        ];
        let mic_ring = devices[4].ring.clone();

        let server = UsbIpServer::start(config.tcp_port, devices)?;
        let bound_port = server.port();

        let usbip_exe = default_usbip_exe();
        let usbip_installed = usbip_exe.is_some();
        let mut attached_ports = Vec::new();

        if config.auto_attach
            && let Some(ref exe) = usbip_exe
        {
            let results: Vec<Option<u32>> = thread::scope(|s| {
                #[allow(clippy::needless_collect)]
                let handles: Vec<_> = RustMixChannel::ALL
                    .into_iter()
                    .map(|ch| {
                        s.spawn(move || {
                            attach_local(exe, bound_port, ch.busid())
                                .ok()
                                .and_then(|out| parse_attached_port(&out))
                        })
                    })
                    .collect();
                handles.into_iter().filter_map(|h| h.join().ok()).collect()
            });
            attached_ports.extend(results.into_iter().flatten());
        }

        let controls = BridgeControls::with_initial(initial_controls);
        let bridge_stop = Arc::new(AtomicBool::new(false));
        let bridge_stats = Arc::new(Mutex::new(BridgeStats::default()));

        let render_thread = sink.and_then(|mut pcm_sink| {
            let stop = Arc::clone(&bridge_stop);
            let stats = Arc::clone(&bridge_stats);
            let ctrl = controls.clone();
            let mut dsp = channel_dsp;
            thread::Builder::new()
                .name("rustmix-virtual-render".to_owned())
                .spawn(move || {
                    if let Some(name) = pcm_sink.device_name() {
                        let mut st = stats
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        st.render_running = true;
                        st.render_device_name = Some(name.to_owned());
                    } else {
                        let mut st = stats
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        st.render_running = true;
                    }

                    let mut raw_scratch = Vec::with_capacity(MAX_BLOCK_FRAMES * 4);
                    let mut ch_scratch = Vec::with_capacity(MAX_BLOCK_FRAMES * 2);
                    let mut mix_out = Vec::with_capacity(MAX_BLOCK_FRAMES * 2);
                    let timer = HighResTimer::new();
                    let poll_interval = Duration::from_millis(BRIDGE_POLL_MS);

                    let start = Instant::now();
                    let mut total_frames_emitted = 0u64;
                    let mut mixed_frames = 0u64;
                    let mut last_dev_name: Option<String> =
                        pcm_sink.device_name().map(str::to_owned);

                    while !stop.load(Ordering::Relaxed) {
                        // Monotonic clock-accurate frame count owed at 48 kHz.
                        let elapsed_us =
                            u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
                        let target_frames =
                            (elapsed_us.saturating_mul(u64::from(DEFAULT_SAMPLE_RATE))) / 1_000_000;
                        // Prevent runaway catch-up bursts and discard stale queued backlog after stalls.
                        resync_render_clock(
                            target_frames,
                            &mut total_frames_emitted,
                            &render_rings,
                        );
                        let owed = target_frames.saturating_sub(total_frames_emitted);

                        let frames_to_mix = if owed < MIN_BLOCK_FRAMES as u64 {
                            timer.sleep(poll_interval);
                            continue;
                        } else {
                            usize::try_from(owed)
                                .unwrap_or(MAX_BLOCK_FRAMES)
                                .min(MAX_BLOCK_FRAMES)
                        };

                        let snapshot = ctrl.numeric_snapshot();
                        let tel = mix_render_block_numeric(
                            &render_rings,
                            snapshot,
                            dsp.as_mut(),
                            frames_to_mix,
                            &mut raw_scratch,
                            &mut ch_scratch,
                            &mut mix_out,
                        );
                        let mut ch_peaks = tel.channel_peaks;
                        let mut master_peak = tel.master_peak;
                        let prev_mixed = mixed_frames;
                        if prev_mixed < STARTUP_RAMP_IN_FRAMES {
                            apply_ramp_in(&mut mix_out, prev_mixed, STARTUP_RAMP_IN_FRAMES);
                            #[allow(clippy::cast_precision_loss)]
                            let end_factor = (prev_mixed.saturating_add(frames_to_mix as u64)
                                as f32
                                / STARTUP_RAMP_IN_FRAMES as f32)
                                .clamp(0.0, 1.0);
                            for p in &mut ch_peaks {
                                *p *= end_factor;
                            }
                            master_peak = mix_out.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));
                        }
                        mixed_frames = mixed_frames.saturating_add(frames_to_mix as u64);
                        total_frames_emitted =
                            total_frames_emitted.saturating_add(frames_to_mix as u64);

                        #[allow(clippy::cast_precision_loss)]
                        let latency_ms = tel.max_buffered_bytes as f32 / BYTES_PER_MS as f32;

                        let push_res = pcm_sink.push_samples(&mix_out);
                        let dev_name_changed = pcm_sink
                            .device_name()
                            .is_some_and(|n| last_dev_name.as_deref() != Some(n));
                        if dev_name_changed {
                            last_dev_name = pcm_sink.device_name().map(str::to_owned);
                        }

                        // Single stats lock per tick instead of three separate acquisitions.
                        {
                            let mut st = stats
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            st.channel_peaks[..4].copy_from_slice(&ch_peaks);
                            st.master_peak = master_peak;
                            st.render_underruns = tel.underruns;
                            st.render_overruns = tel.overruns;
                            st.estimated_latency_ms = latency_ms;
                            if dev_name_changed {
                                st.render_device_name.clone_from(&last_dev_name);
                            }
                            match push_res {
                                Ok(()) => {
                                    st.render_frames_written = st
                                        .render_frames_written
                                        .saturating_add(frames_to_mix as u64);
                                }
                                Err(err) => {
                                    st.render_errors = st.render_errors.saturating_add(1);
                                    st.last_render_error = Some(err);
                                }
                            }
                        }
                        timer.sleep(poll_interval);
                    }

                    let mut st = stats
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    st.render_running = false;
                })
                .ok()
        });

        let mic_thread = source.and_then(|mut pcm_source| {
            let stop = Arc::clone(&bridge_stop);
            let stats = Arc::clone(&bridge_stats);
            let ctrl = controls.clone();
            let mut dsp = mic_dsp;
            thread::Builder::new()
                .name("rustmix-virtual-mic".to_owned())
                .spawn(move || {
                    {
                        let mut st = stats
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        st.mic_running = true;
                        st.mic_device_name = pcm_source.device_name().map(str::to_owned);
                    }

                    let mut captured = Vec::with_capacity(MAX_BLOCK_FRAMES * 2);
                    let mut pcm_out = Vec::with_capacity(MAX_BLOCK_FRAMES * 4);
                    let timer = HighResTimer::new();
                    let poll_interval = Duration::from_millis(BRIDGE_POLL_MS);

                    while !stop.load(Ordering::Relaxed) {
                        match pcm_source.drain_samples(&mut captured) {
                            Ok(()) => {
                                if !captured.is_empty() {
                                    let snapshot = ctrl.numeric_snapshot();
                                    let frames = (captured.len() / 2) as u64;
                                    let mic_peak = process_mic_block_numeric(
                                        &mic_ring,
                                        snapshot,
                                        dsp.as_mut(),
                                        &mut captured,
                                        &mut pcm_out,
                                    );
                                    let mut st = stats
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    st.channel_peaks[4] = mic_peak;
                                    st.mic_frames_pushed =
                                        st.mic_frames_pushed.saturating_add(frames);
                                }
                            }
                            Err(err) => {
                                let mut st = stats
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                st.mic_errors = st.mic_errors.saturating_add(1);
                                st.last_mic_error = Some(err);
                            }
                        }
                        timer.sleep(poll_interval);
                    }

                    let mut st = stats
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    st.mic_running = false;
                })
                .ok()
        });

        Ok(Self {
            server,
            controls,
            bridge_stop,
            bridge_stats,
            render_thread,
            mic_thread,
            attached_ports,
            extra_attached_ports: Arc::new(Mutex::new(Vec::new())),
            attach_stop: Arc::new(AtomicBool::new(false)),
            attach_thread: None,
            usbip_installed,
        })
    }

    /// Attach all 5 virtual channels in parallel on a background coordinator thread.
    ///
    /// Calls `on_progress(done, total, channel_name)` as each attach attempt completes.
    /// All successfully attached port numbers are tracked so [`shutdown`](Self::shutdown)
    /// and `Drop` detach **only** `RustMix`'s own ports.
    pub fn attach_all_in_background<F>(&mut self, on_progress: F)
    where
        F: Fn(usize, usize, &str) + Send + Sync + 'static,
    {
        if self.attach_thread.is_some() {
            return;
        }
        let Some(exe) = default_usbip_exe() else {
            on_progress(0, RustMixChannel::ALL.len(), "usbip-win2 not found");
            return;
        };
        let bound_port = self.server.port();
        let extra_ports = Arc::clone(&self.extra_attached_ports);
        let stop = Arc::clone(&self.attach_stop);
        let total = RustMixChannel::ALL.len();
        let done_count = AtomicUsize::new(0);

        let handle = thread::Builder::new()
            .name("rustmix-usbip-attach".to_owned())
            .spawn(move || {
                thread::scope(|s| {
                    for ch in RustMixChannel::ALL {
                        let exe_ref = &exe;
                        let ports_ref = &extra_ports;
                        let stop_ref = &stop;
                        let done_ref = &done_count;
                        let cb_ref = &on_progress;
                        s.spawn(move || {
                            if stop_ref.load(Ordering::Acquire) {
                                return;
                            }
                            let t_ch = Instant::now();
                            let attach_res = attach_local(exe_ref, bound_port, ch.busid());
                            let ch_ms = t_ch.elapsed().as_millis();
                            let port_opt = attach_res
                                .as_ref()
                                .ok()
                                .and_then(|out| parse_attached_port(out));
                            if let Some(port_num) = port_opt {
                                ports_ref
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                                    .push(port_num);
                            }
                            let done = done_ref.fetch_add(1, Ordering::AcqRel) + 1;
                            let status = port_opt.map_or_else(
                                || format!("failed, {ch_ms} ms"),
                                |p| format!("port {p}, {ch_ms} ms"),
                            );
                            cb_ref(done, total, &format!("{} ({status})", ch.product_name()));
                        });
                    }
                });
            })
            .ok();
        self.attach_thread = handle;
    }

    /// Total virtual USB/IP ports attached by this host (sync + background).
    pub fn attached_count(&self) -> usize {
        let extra = self
            .extra_attached_ports
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        self.attached_ports.len() + extra
    }

    /// Live mixer/routing controls shared with the bridge threads.
    pub fn controls(&self) -> BridgeControls {
        self.controls.clone()
    }

    /// Whether `usbip-win2` (`%ProgramFiles%\USBip\usbip.exe`) was detected.
    pub const fn usbip_installed(&self) -> bool {
        self.usbip_installed
    }

    /// Virtual USB/IP port numbers currently attached by this host instance.
    pub fn attached_ports(&self) -> &[u32] {
        &self.attached_ports
    }

    /// USB/IP server TCP port on `127.0.0.1`.
    pub const fn tcp_port(&self) -> u16 {
        self.server.port()
    }

    /// USB/IP server protocol counters.
    pub fn server_stats(&self) -> ServerStats {
        self.server.stats()
    }

    /// Bidirectional PCM bridge health counters.
    pub fn bridge_stats(&self) -> BridgeStats {
        self.bridge_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Cleanly stop bridge threads, detach only our own virtual ports, and stop the server.
    pub fn shutdown(&mut self) {
        self.attach_stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.attach_thread.take() {
            let _ = h.join();
        }
        self.bridge_stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.render_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.mic_thread.take() {
            let _ = h.join();
        }
        if let Some(exe) = default_usbip_exe() {
            let mut ports: Vec<u32> = std::mem::take(&mut self.attached_ports);
            ports.extend(
                self.extra_attached_ports
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .drain(..),
            );
            thread::scope(|s| {
                for port in ports {
                    let exe_ref = &exe;
                    s.spawn(move || {
                        let _ = detach_port(exe_ref, port);
                    });
                }
            });
        }
        self.server.shutdown();
    }
}

impl Drop for VirtualAudioHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resync_trims_stale_ring_backlog_without_burst() {
        let ring = PcmRingBuffer::with_capacity_ms(40);
        ring.push(&vec![0x11u8; 20 * BYTES_PER_MS]);
        ring.push(&vec![0x22u8; 20 * BYTES_PER_MS]);
        let rings = [(RustMixChannel::Game, ring)];

        let target_frames = (u64::from(DEFAULT_SAMPLE_RATE) * 250) / 1_000;
        let mut total_frames_emitted = 0u64;

        assert!(resync_render_clock(
            target_frames,
            &mut total_frames_emitted,
            &rings
        ));
        assert_eq!(
            total_frames_emitted,
            target_frames - MAX_BLOCK_FRAMES as u64
        );
        assert_eq!(
            rings[0].1.stats().buffered_bytes,
            MAX_BLOCK_FRAMES * BYTES_PER_FRAME
        );

        let mut block = vec![0u8; MAX_BLOCK_FRAMES * BYTES_PER_FRAME];
        rings[0].1.pop(&mut block);
        assert!(block.iter().all(|&b| b == 0x22));
    }
}
