//! High-level RAII host for `rustmix.exe`.
//!
//! Starts the loopback USB/IP server, auto-attaches all 5 `RustMix` virtual
//! endpoints via unmodified `usbip-win2`, runs the bidirectional WASAPI audio
//! bridge, and detaches **only** its own attached ports cleanly on drop/exit.

use std::io;

use crate::mixer::{BridgeControls, BridgeStats, ChannelDspHook, MicDspHook};
use crate::usbip_cli::{attach_local, default_usbip_exe, detach_port, parse_attached_port};
use crate::wasapi_bridge::WasapiBridgeHandle;
use crate::{RustMixChannel, ServerStats, UsbIpServer, create_all_channels};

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
    bridge: WasapiBridgeHandle,
    controls: BridgeControls,
    attached_ports: Vec<u32>,
    usbip_installed: bool,
}

impl VirtualAudioHost {
    /// Start the USB/IP server, optionally attach all 5 devices via `usbip-win2`,
    /// and launch the bidirectional WASAPI render + capture bridge.
    pub fn start(
        config: HostConfig,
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
        let bridge = WasapiBridgeHandle::start(
            render_rings,
            mic_ring,
            controls.clone(),
            channel_dsp,
            mic_dsp,
        );

        Ok(Self {
            server,
            bridge,
            controls,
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

    /// Bidirectional WASAPI bridge health counters.
    pub fn bridge_stats(&self) -> BridgeStats {
        self.bridge.stats()
    }

    /// Cleanly stop bridge threads, detach only our own virtual ports, and stop the server.
    pub fn shutdown(&mut self) {
        self.bridge.shutdown();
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
