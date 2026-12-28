//! `RustMix` Phase 2 virtual audio devices over USB/IP (`usbip-win2`).
//!
//! This crate implements a **user-mode, loopback-only (`127.0.0.1`) USB/IP v1.1.1
//! server** exposing standard USB Audio Class 1.0 (Full-Speed, 48 kHz / 16-bit / stereo)
//! endpoints. When attached via the unmodified, WHLK-signed `usbip-win2` client driver
//! (BSD-2-Clause), Windows binds its built-in inbox `usbaudio.sys` driver automatically—
//! requiring **no custom kernel driver, no test signing, and no EV certificate**.

pub mod host;
pub mod mixer;
pub mod protocol;
pub mod ring;
pub mod server;
pub mod timer;
pub mod uac1;
pub mod usbip_cli;

use std::fmt;

pub use host::{HostConfig, VirtualAudioHost};
pub use mixer::{
    BridgeControls, BridgeControlsState, BridgeStats, ChannelDspHook, MicDspHook, PcmSink,
    PcmSource,
};
pub use ring::{
    BYTES_PER_FRAME, BYTES_PER_MS, CHANNELS, DEFAULT_SAMPLE_RATE, PcmBufferStats, PcmRingBuffer,
};
pub use server::{ServerStats, UsbIpServer};
pub use uac1::{DEFAULT_VID, EndpointDirection, VirtualAudioConfig, VirtualAudioDevice};

/// Errors produced by `rustmix-virtual`.
#[derive(Debug)]
pub enum VirtualAudioError {
    Io(std::io::Error),
    Cli(String),
}

impl fmt::Display for VirtualAudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "virtual audio I/O error: {err}"),
            Self::Cli(msg) => write!(f, "usbip CLI error: {msg}"),
        }
    }
}

impl std::error::Error for VirtualAudioError {}

impl From<std::io::Error> for VirtualAudioError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// The five canonical `RustMix` virtual channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RustMixChannel {
    Game,
    Chat,
    Media,
    Aux,
    Mic,
}

impl RustMixChannel {
    /// All five `RustMix` channels in UI order.
    pub const ALL: [Self; 5] = [Self::Game, Self::Chat, Self::Media, Self::Aux, Self::Mic];

    /// Windows Sound settings friendly product name.
    pub const fn product_name(self) -> &'static str {
        match self {
            Self::Game => "RustMix - Game",
            Self::Chat => "RustMix - Chat",
            Self::Media => "RustMix - Media",
            Self::Aux => "RustMix - Aux",
            Self::Mic => "RustMix - Mic",
        }
    }

    /// USB/IP bus ID on the loopback server.
    pub const fn busid(self) -> &'static str {
        match self {
            Self::Game => "1-1",
            Self::Chat => "1-2",
            Self::Media => "1-3",
            Self::Aux => "1-4",
            Self::Mic => "1-5",
        }
    }

    /// Unique USB Product ID under [`DEFAULT_VID`] (dev/testing range).
    pub const fn product_id(self) -> u16 {
        match self {
            Self::Game => 0x524D,
            Self::Chat => 0x524E,
            Self::Media => 0x524F,
            Self::Aux => 0x5250,
            Self::Mic => 0x5251,
        }
    }

    /// Unique USB serial number for stable Windows endpoint identity.
    pub const fn serial_number(self) -> &'static str {
        match self {
            Self::Game => "RMX-GAME-0001",
            Self::Chat => "RMX-CHAT-0001",
            Self::Media => "RMX-MEDIA-0001",
            Self::Aux => "RMX-AUX-0001",
            Self::Mic => "RMX-MIC-0001",
        }
    }

    /// Endpoint direction (render/playback vs capture/recording).
    pub const fn direction(self) -> EndpointDirection {
        match self {
            Self::Game | Self::Chat | Self::Media | Self::Aux => EndpointDirection::Render,
            Self::Mic => EndpointDirection::Capture,
        }
    }

    /// Build a [`VirtualAudioConfig`] for this channel.
    pub fn config(self) -> VirtualAudioConfig {
        let devnum = match self {
            Self::Game => 1,
            Self::Chat => 2,
            Self::Media => 3,
            Self::Aux => 4,
            Self::Mic => 5,
        };
        VirtualAudioConfig {
            busid: self.busid().to_owned(),
            product_name: self.product_name().to_owned(),
            manufacturer: "RustMix".to_owned(),
            serial_number: self.serial_number().to_owned(),
            id_vendor: DEFAULT_VID,
            id_product: self.product_id(),
            direction: self.direction(),
            busnum: 1,
            devnum,
        }
    }

    /// Create an emulated [`VirtualAudioDevice`] for this channel.
    pub fn create_device(self, buffer_ms: usize) -> VirtualAudioDevice {
        VirtualAudioDevice::new(self.config(), buffer_ms)
    }
}

/// Create all 5 simultaneous `RustMix` virtual audio devices (`Game`, `Chat`, `Media`, `Aux`, `Mic`).
pub fn create_all_channels(buffer_ms: usize) -> Vec<VirtualAudioDevice> {
    RustMixChannel::ALL
        .into_iter()
        .map(|ch| ch.create_device(buffer_ms))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_five_channels_have_unique_ids_and_names() {
        let devices = create_all_channels(40);
        assert_eq!(devices.len(), 5);
        for i in 0..devices.len() {
            for j in (i + 1)..devices.len() {
                assert_ne!(devices[i].config.busid, devices[j].config.busid);
                assert_ne!(devices[i].config.id_product, devices[j].config.id_product);
                assert_ne!(
                    devices[i].config.serial_number,
                    devices[j].config.serial_number
                );
                assert_ne!(
                    devices[i].config.product_name,
                    devices[j].config.product_name
                );
            }
        }
        assert_eq!(devices[0].config.direction, EndpointDirection::Render);
        assert_eq!(devices[4].config.direction, EndpointDirection::Capture);
    }
}
