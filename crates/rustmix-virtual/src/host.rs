//! High-level RAII host for `rustmix.exe`.
//!
//! Starts the loopback USB/IP server, auto-attaches all 5 `RustMix` virtual
//! endpoints via unmodified `usbip-win2`, runs the pure-Rust bidirectional
//! PCM bridge against the caller's canonical [`PcmSink`] / [`PcmSource`]
//! (implemented over `rustmix-audio`'s `AudioRenderStream` / `AudioCaptureStream`),
//! and detaches **only** its own attached ports cleanly on drop/exit.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::mixer::{
    BridgeControls, BridgeStats, ChannelDspHook, MicDspHook, PcmSink, PcmSource, mix_render_block,
    process_mic_block,
};
use crate::ring::{BYTES_PER_MS, DEFAULT_SAMPLE_RATE};
use crate::usbip_cli::{attach_local, default_usbip_exe, detach_port, parse_attached_port};
use crate::{RustMixChannel, ServerStats, UsbIpServer, create_all_channels};

/// Maximum stereo frames drained per single render pump tick (20 ms at 48 kHz).
const MAX_BLOCK_FRAMES: usize = (DEFAULT_SAMPLE_RATE as usize * 20) / 1_000;
/// Target steady sleep interval between pump iterations.
const BRIDGE_POLL_MS: u64 = 2;
/// Minimum frames to mix on a tick so tiny wakeups don't cause excessive overhead.
const MIN_BLOCK_FRAMES: usize = (DEFAULT_SAMPLE_RATE as usize * 2) / 1_000;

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
            buffer_ms: 28,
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
    usbip_installed: bool,
}

impl VirtualAudioHost {
    /// Start the USB/IP server, optionally attach all 5 devices via `usbip-win2`,
    /// and launch the bidirectional PCM bridge over the canonical `rustmix-audio`
    /// [`PcmSink`] and [`PcmSource`] streams.
    #[allow(clippy::too_many_lines)]
    pub fn start(
        config: HostConfig,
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
            for ch in RustMixChannel::ALL {
                if let Ok(out) = attach_local(exe, bound_port, ch.busid())
                    && let Some(port_num) = parse_attached_port(&out)
                {
                    attached_ports.push(port_num);
                }
            }
        }

        let controls = BridgeControls::new();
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

                    let start = Instant::now();
                    let mut total_frames_emitted = 0u64;

                    while !stop.load(Ordering::Relaxed) {
                        // Monotonic clock-accurate frame count owed at 48 kHz.
                        let elapsed_us =
                            u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
                        let target_frames =
                            (elapsed_us.saturating_mul(u64::from(DEFAULT_SAMPLE_RATE))) / 1_000_000;
                        let owed = target_frames.saturating_sub(total_frames_emitted);

                        let frames_to_mix = if owed < MIN_BLOCK_FRAMES as u64 {
                            thread::sleep(Duration::from_millis(BRIDGE_POLL_MS.min(2)));
                            continue;
                        } else {
                            usize::try_from(owed)
                                .unwrap_or(MAX_BLOCK_FRAMES)
                                .min(MAX_BLOCK_FRAMES)
                        };

                        let snapshot = ctrl.snapshot();
                        let (ch_peaks, master_peak) = mix_render_block(
                            &render_rings,
                            &snapshot,
                            dsp.as_mut(),
                            frames_to_mix,
                            &mut raw_scratch,
                            &mut ch_scratch,
                            &mut mix_out,
                        );
                        total_frames_emitted =
                            total_frames_emitted.saturating_add(frames_to_mix as u64);

                        let (mut underruns, mut overruns, mut max_buffered) = (0u64, 0u64, 0usize);
                        for (_, ring) in &render_rings {
                            let rs = ring.stats();
                            underruns = underruns.saturating_add(rs.underruns);
                            overruns = overruns.saturating_add(rs.overruns);
                            max_buffered = max_buffered.max(rs.buffered_bytes);
                        }
                        #[allow(clippy::cast_precision_loss)]
                        let latency_ms = max_buffered as f32 / BYTES_PER_MS as f32;

                        {
                            let mut st = stats
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            st.channel_peaks[..4].copy_from_slice(&ch_peaks);
                            st.master_peak = master_peak;
                            st.render_underruns = underruns;
                            st.render_overruns = overruns;
                            st.estimated_latency_ms = latency_ms;
                            if let Some(name) = pcm_sink.device_name() {
                                st.render_device_name = Some(name.to_owned());
                            }
                        }
                        match pcm_sink.push_samples(&mix_out) {
                            Ok(()) => {
                                let mut st = stats
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                st.render_frames_written = st
                                    .render_frames_written
                                    .saturating_add(frames_to_mix as u64);
                            }
                            Err(err) => {
                                let mut st = stats
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                st.render_errors = st.render_errors.saturating_add(1);
                                st.last_render_error = Some(err);
                            }
                        }
                        thread::sleep(Duration::from_millis(BRIDGE_POLL_MS.min(2)));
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

                    while !stop.load(Ordering::Relaxed) {
                        match pcm_source.drain_samples(&mut captured) {
                            Ok(()) => {
                                if !captured.is_empty() {
                                    let snapshot = ctrl.snapshot();
                                    let frames = (captured.len() / 2) as u64;
                                    let mic_peak = process_mic_block(
                                        &mic_ring,
                                        &snapshot,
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
                        thread::sleep(Duration::from_millis(BRIDGE_POLL_MS.min(2)));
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
            usbip_installed,
        })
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
        self.bridge_stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.render_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.mic_thread.take() {
            let _ = h.join();
        }
        if let Some(exe) = default_usbip_exe() {
            for port in self.attached_ports.drain(..) {
                let _ = detach_port(&exe, port);
            }
        }
        self.server.shutdown();
    }
}

impl Drop for VirtualAudioHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}
