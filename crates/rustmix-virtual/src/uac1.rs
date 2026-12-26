//! USB Audio Class 1.0 (Full-Speed, 48 kHz / 16-bit / stereo) descriptor builder
//! and control-request handler.
//!
//! Windows binds its built-in inbox `usbaudio.sys` driver automatically to devices
//! exposing standard UAC1 Audio Control (AC) + Audio Streaming (AS) interfaces.

use crate::protocol::{ExportedDevice, ExportedInterface, USB_SPEED_FULL};
use crate::ring::{CHANNELS, DEFAULT_SAMPLE_RATE, PcmRingBuffer};

/// Shared open-source testing Vendor ID (`pid.codes`).
///
/// NOTE: Public releases should allocate dedicated PIDs under `0x1209` before shipping.
pub const DEFAULT_VID: u16 = 0x1209;

/// USB Audio Class 1.0 endpoint direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointDirection {
    /// Playback endpoint in Windows (host sends audio OUT to `RustMix`).
    Render,
    /// Capture/recording endpoint in Windows (`RustMix` sends audio IN to host).
    Capture,
}

/// Configuration for a single virtual USB Audio Class 1.0 device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualAudioConfig {
    /// USB/IP bus ID string (e.g. `"1-1"`).
    pub busid: String,
    /// Human-readable product name shown in Windows Sound settings (`"RustMix - Game"`).
    pub product_name: String,
    /// Manufacturer string (`"RustMix"`).
    pub manufacturer: String,
    /// Unique serial number so Windows persists device settings independently.
    pub serial_number: String,
    /// USB Vendor ID.
    pub id_vendor: u16,
    /// USB Product ID (unique per channel).
    pub id_product: u16,
    /// Render (playback) or Capture (recording).
    pub direction: EndpointDirection,
    /// USB/IP `busnum`.
    pub busnum: u32,
    /// USB/IP `devnum`.
    pub devnum: u32,
}

/// Emulated UAC 1.0 device state and audio ring buffer.
#[derive(Clone, Debug)]
pub struct VirtualAudioDevice {
    pub config: VirtualAudioConfig,
    pub ring: PcmRingBuffer,
    device_desc: [u8; 18],
    config_desc: Vec<u8>,
    active_configuration: u8,
    active_alt_setting: u8,
}

/// Outcome of handling a USB EP0 control request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlResponse {
    /// Return `data` to the host (`status = 0`).
    Data(Vec<u8>),
    /// Acknowledge with zero-length payload (`status = 0`).
    Ack,
    /// Stall the control endpoint (`-EPIPE`).
    Stall,
}

impl VirtualAudioDevice {
    /// Construct a new virtual UAC 1.0 device with a bounded PCM ring buffer.
    pub fn new(config: VirtualAudioConfig, buffer_ms: usize) -> Self {
        let device_desc = build_device_descriptor(&config);
        let config_desc = build_config_descriptor(config.direction);
        Self {
            config,
            ring: PcmRingBuffer::with_capacity_ms(buffer_ms),
            device_desc,
            config_desc,
            active_configuration: 0,
            active_alt_setting: 0,
        }
    }

    /// USB/IP export metadata for `OP_REP_DEVLIST` / `OP_REP_IMPORT`.
    pub fn exported_device(&self) -> ExportedDevice {
        ExportedDevice {
            path: format!("/sys/devices/rustmix/{}", self.config.busid),
            busid: self.config.busid.clone(),
            busnum: self.config.busnum,
            devnum: self.config.devnum,
            speed: USB_SPEED_FULL,
            id_vendor: self.config.id_vendor,
            id_product: self.config.id_product,
            bcd_device: 0x0100,
            device_class: 0x00,
            device_subclass: 0x00,
            device_protocol: 0x00,
            configuration_value: self.active_configuration,
            num_configurations: 1,
            interfaces: vec![
                // Interface 0: Audio Control
                ExportedInterface {
                    class: 0x01,
                    subclass: 0x01,
                    protocol: 0x00,
                },
                // Interface 1: Audio Streaming
                ExportedInterface {
                    class: 0x01,
                    subclass: 0x02,
                    protocol: 0x00,
                },
            ],
        }
    }

    /// Raw 18-byte USB device descriptor.
    pub const fn device_descriptor(&self) -> &[u8; 18] {
        &self.device_desc
    }

    /// Raw UAC1 configuration descriptor tree.
    pub fn config_descriptor(&self) -> &[u8] {
        &self.config_desc
    }

    /// Current active alternate setting for the Audio Streaming interface (`1`).
    pub const fn active_alt_setting(&self) -> u8 {
        self.active_alt_setting
    }

    /// Handle a USB EP0 setup packet (`8` bytes).
    pub fn handle_control(
        &mut self,
        setup: [u8; 8],
        max_len: usize,
        _out_data: &[u8],
    ) -> ControlResponse {
        let bm_request_type = setup[0];
        let b_request = setup[1];
        let w_value = u16::from_le_bytes([setup[2], setup[3]]);
        let w_index = u16::from_le_bytes([setup[4], setup[5]]);
        let w_length = usize::from(u16::from_le_bytes([setup[6], setup[7]])).min(max_len);

        let req_type = (bm_request_type >> 5) & 0x03;
        let is_in = (bm_request_type & 0x80) != 0;

        match (req_type, b_request, is_in) {
            // Standard GET_STATUS
            (0, 0x00, true) => {
                let mut data = vec![0u8, 0u8];
                data.truncate(w_length);
                ControlResponse::Data(data)
            }
            // Standard SET_ADDRESS, CLEAR_FEATURE, SET_FEATURE, and UAC1 SET_CUR
            (0, 0x05 | 0x01 | 0x03, false) | (1, 0x01, false) => ControlResponse::Ack,
            // Standard GET_DESCRIPTOR
            (0, 0x06, true) => {
                let desc_type = (w_value >> 8) as u8;
                let desc_index = (w_value & 0xFF) as u8;
                let full = match (desc_type, desc_index) {
                    (0x01, 0) => self.device_desc.to_vec(),
                    (0x02, 0) => self.config_desc.clone(),
                    (0x03, 0) => build_langid_string_descriptor(),
                    (0x03, 1) => build_string_descriptor(&self.config.manufacturer),
                    (0x03, 2) => build_string_descriptor(&self.config.product_name),
                    (0x03, 3) => build_string_descriptor(&self.config.serial_number),
                    _ => return ControlResponse::Stall,
                };
                ControlResponse::Data(full[..full.len().min(w_length)].to_vec())
            }
            // Standard GET_CONFIGURATION
            (0, 0x08, true) => {
                let mut data = vec![self.active_configuration];
                data.truncate(w_length);
                ControlResponse::Data(data)
            }
            // Standard SET_CONFIGURATION
            (0, 0x09, false) => {
                self.active_configuration = (w_value & 0xFF) as u8;
                if self.active_configuration == 0 {
                    self.active_alt_setting = 0;
                    self.ring.clear();
                }
                ControlResponse::Ack
            }
            // Standard GET_INTERFACE
            (0, 0x0A, true) => {
                let alt = if w_index == 1 {
                    self.active_alt_setting
                } else {
                    0
                };
                let mut data = vec![alt];
                data.truncate(w_length);
                ControlResponse::Data(data)
            }
            // Standard SET_INTERFACE
            (0, 0x0B, false) => {
                if w_index == 1 {
                    let alt = (w_value & 0xFF) as u8;
                    if alt > 1 {
                        return ControlResponse::Stall;
                    }
                    self.active_alt_setting = alt;
                    if alt == 0 {
                        self.ring.clear();
                    }
                }
                ControlResponse::Ack
            }
            // Class-specific UAC1 requests: GET_CUR (0x81) / MIN / MAX / RES
            (1, 0x81..=0x84, true) => {
                // Sampling frequency control (3 bytes LE)
                let freq = DEFAULT_SAMPLE_RATE.to_le_bytes();
                let mut data = vec![freq[0], freq[1], freq[2]];
                data.truncate(w_length);
                ControlResponse::Data(data)
            }
            _ => ControlResponse::Stall,
        }
    }
}

const fn build_device_descriptor(cfg: &VirtualAudioConfig) -> [u8; 18] {
    let vid = cfg.id_vendor.to_le_bytes();
    let pid = cfg.id_product.to_le_bytes();
    [
        18,   // bLength
        0x01, // bDescriptorType (Device)
        0x00, 0x02, // bcdUSB (2.00 Full-Speed)
        0x00, // bDeviceClass (defined at interface level)
        0x00, // bDeviceSubClass
        0x00, // bDeviceProtocol
        64,   // bMaxPacketSize0
        vid[0], vid[1], pid[0], pid[1], 0x00, 0x01, // bcdDevice (1.00)
        1,    // iManufacturer
        2,    // iProduct
        3,    // iSerialNumber
        1,    // bNumConfigurations
    ]
}

#[allow(clippy::too_many_lines)]
fn build_config_descriptor(direction: EndpointDirection) -> Vec<u8> {
    let mut d = Vec::with_capacity(100);

    // 1. Configuration Descriptor (9 bytes); wTotalLength patched at the end.
    d.extend_from_slice(&[
        9,    // bLength
        0x02, // bDescriptorType (Configuration)
        0, 0,    // wTotalLength placeholder
        2,    // bNumInterfaces (AC + AS)
        1,    // bConfigurationValue
        0,    // iConfiguration
        0xC0, // bmAttributes (Self-powered)
        50,   // bMaxPower (100 mA)
    ]);

    // 2. Interface 0: Audio Control (AC) (9 bytes)
    d.extend_from_slice(&[
        9,    // bLength
        0x04, // bDescriptorType (Interface)
        0,    // bInterfaceNumber
        0,    // bAlternateSetting
        0,    // bNumEndpoints
        0x01, // bInterfaceClass (Audio)
        0x01, // bInterfaceSubClass (Audio Control)
        0x00, // bInterfaceProtocol
        0,    // iInterface
    ]);

    // 2a. AC Header (9 bytes), wTotalLength = 9 + 12 + 9 = 30
    d.extend_from_slice(&[
        9,    // bLength
        0x24, // CS_INTERFACE
        0x01, // HEADER
        0x00, 0x01, // bcdADC (1.00)
        30, 0, // wTotalLength
        1, // bInCollection
        1, // baInterfaceNr(1)
    ]);

    let (it_type, ot_type, terminal_link, ep_addr) = match direction {
        EndpointDirection::Render => (
            0x0101u16, // USB Streaming
            0x0301u16, // Speaker
            1u8,       // link to Input Terminal
            0x01u8,    // EP1 OUT
        ),
        EndpointDirection::Capture => (
            0x0201u16, // Microphone
            0x0101u16, // USB Streaming
            2u8,       // link to Output Terminal
            0x81u8,    // EP1 IN
        ),
    };
    let it_bytes = it_type.to_le_bytes();
    let ot_bytes = ot_type.to_le_bytes();

    // 2b. Input Terminal (12 bytes)
    d.extend_from_slice(&[
        12,   // bLength
        0x24, // CS_INTERFACE
        0x02, // INPUT_TERMINAL
        1,    // bTerminalID
        it_bytes[0],
        it_bytes[1],
        0,        // bAssocTerminal
        CHANNELS, // bNrChannels (2)
        0x03,
        0x00, // wChannelConfig (Left Front | Right Front)
        0,    // iChannelNames
        0,    // iTerminal
    ]);

    // 2c. Output Terminal (9 bytes)
    d.extend_from_slice(&[
        9,    // bLength
        0x24, // CS_INTERFACE
        0x03, // OUTPUT_TERMINAL
        2,    // bTerminalID
        ot_bytes[0],
        ot_bytes[1],
        0, // bAssocTerminal
        1, // bSourceID (from Input Terminal 1)
        0, // iTerminal
    ]);

    // 3. Interface 1, Alt 0: Audio Streaming zero-bandwidth (9 bytes)
    d.extend_from_slice(&[
        9,    // bLength
        0x04, // bDescriptorType (Interface)
        1,    // bInterfaceNumber
        0,    // bAlternateSetting
        0,    // bNumEndpoints
        0x01, // bInterfaceClass (Audio)
        0x02, // bInterfaceSubClass (Audio Streaming)
        0x00, // bInterfaceProtocol
        0,    // iInterface
    ]);

    // 4. Interface 1, Alt 1: Audio Streaming active (9 bytes)
    d.extend_from_slice(&[
        9,    // bLength
        0x04, // bDescriptorType (Interface)
        1,    // bInterfaceNumber
        1,    // bAlternateSetting
        1,    // bNumEndpoints
        0x01, // bInterfaceClass (Audio)
        0x02, // bInterfaceSubClass (Audio Streaming)
        0x00, // bInterfaceProtocol
        0,    // iInterface
    ]);

    // 4a. AS General Descriptor (7 bytes)
    d.extend_from_slice(&[
        7,             // bLength
        0x24,          // CS_INTERFACE
        0x01,          // AS_GENERAL
        terminal_link, // bTerminalLink
        1,             // bDelay (1 frame)
        0x01,
        0x00, // wFormatTag (PCM)
    ]);

    // 4b. Format Type I Descriptor (11 bytes) — 48 kHz / 16-bit / stereo
    let freq = DEFAULT_SAMPLE_RATE.to_le_bytes();
    d.extend_from_slice(&[
        11,       // bLength
        0x24,     // CS_INTERFACE
        0x02,     // FORMAT_TYPE
        0x01,     // FORMAT_TYPE_I
        CHANNELS, // bNrChannels (2)
        2,        // bSubframeSize (2 bytes)
        16,       // bBitResolution (16 bits)
        1,        // bSamFreqType (1 discrete frequency)
        freq[0], freq[1], freq[2],
    ]);

    // 4c. Standard Isochronous Audio Data Endpoint Descriptor (9 bytes)
    // wMaxPacketSize = 192 bytes (48 frames/ms * 2 ch * 2 bytes)
    let max_pkt = 192u16.to_le_bytes();
    d.extend_from_slice(&[
        9,       // bLength
        0x05,    // bDescriptorType (Endpoint)
        ep_addr, // bEndpointAddress (0x01 OUT or 0x81 IN)
        0x0D,    // bmAttributes (Isochronous | Synchronous)
        max_pkt[0], max_pkt[1], 1, // bInterval (1 ms)
        0, // bRefresh
        0, // bSynchAddress
    ]);

    // 4d. Class-Specific Isochronous Audio Data Endpoint Descriptor (7 bytes)
    d.extend_from_slice(&[
        7,    // bLength
        0x25, // CS_ENDPOINT
        0x01, // EP_GENERAL
        0x00, // bmAttributes
        0,    // bLockDelayUnits
        0, 0, // wLockDelay
    ]);

    let total_len = u16::try_from(d.len()).unwrap_or(u16::MAX).to_le_bytes();
    d[2] = total_len[0];
    d[3] = total_len[1];
    d
}

fn build_langid_string_descriptor() -> Vec<u8> {
    // English (United States) 0x0409
    vec![4, 0x03, 0x09, 0x04]
}

fn build_string_descriptor(text: &str) -> Vec<u8> {
    let utf16: Vec<u16> = text.encode_utf16().take(126).collect();
    let len = u8::try_from(2 + utf16.len() * 2).unwrap_or(u8::MAX);
    let mut out = Vec::with_capacity(usize::from(len));
    out.push(len);
    out.push(0x03);
    for unit in utf16 {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cfg(direction: EndpointDirection) -> VirtualAudioConfig {
        VirtualAudioConfig {
            busid: "1-1".to_owned(),
            product_name: "RustMix - Game".to_owned(),
            manufacturer: "RustMix".to_owned(),
            serial_number: "RMX-GAME-0001".to_owned(),
            id_vendor: DEFAULT_VID,
            id_product: 0x524D,
            direction,
            busnum: 1,
            devnum: 1,
        }
    }

    #[test]
    fn config_descriptor_length_matches_header() {
        for dir in [EndpointDirection::Render, EndpointDirection::Capture] {
            let dev = VirtualAudioDevice::new(sample_cfg(dir), 50);
            let cfg = dev.config_descriptor();
            assert_eq!(cfg.len(), 100);
            let total = u16::from_le_bytes([cfg[2], cfg[3]]);
            assert_eq!(usize::from(total), cfg.len());
        }
    }

    #[test]
    fn control_requests_return_descriptors_and_switch_alt_setting() {
        let mut dev = VirtualAudioDevice::new(sample_cfg(EndpointDirection::Render), 50);

        // GET_DESCRIPTOR (Device)
        let resp = dev.handle_control([0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 18, 0], 18, &[]);
        assert_eq!(
            resp,
            ControlResponse::Data(dev.device_descriptor().to_vec())
        );

        // GET_DESCRIPTOR (String 2 = "RustMix - Game")
        let resp = dev.handle_control([0x80, 0x06, 0x02, 0x03, 0x09, 0x04, 255, 0], 255, &[]);
        match resp {
            ControlResponse::Data(bytes) => {
                assert_eq!(bytes[1], 0x03);
                let units: Vec<u16> = bytes[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| u16::from_le_bytes(c))
                    .collect();
                assert_eq!(String::from_utf16(&units).expect("utf16"), "RustMix - Game");
            }
            other => panic!("unexpected response: {other:?}"),
        }

        // SET_INTERFACE(1, 1)
        assert_eq!(
            dev.handle_control([0x01, 0x0B, 1, 0, 1, 0, 0, 0], 0, &[]),
            ControlResponse::Ack
        );
        assert_eq!(dev.active_alt_setting(), 1);
    }
}
