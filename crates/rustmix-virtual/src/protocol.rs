//! USB/IP v1.1.1 wire protocol encoding and decoding (big-endian network order).
//!
//! Reference: Linux kernel `Documentation/usb/usbip_protocol.rst`.

use std::io::{self, Read, Write};

/// USB/IP protocol version expected by `usbip-win2` (1.1.1).
pub const USBIP_VERSION: u16 = 0x0111;

pub const OP_REQ_DEVLIST: u16 = 0x8005;
pub const OP_REP_DEVLIST: u16 = 0x0005;
pub const OP_REQ_IMPORT: u16 = 0x8003;
pub const OP_REP_IMPORT: u16 = 0x0003;

pub const USBIP_CMD_SUBMIT: u32 = 0x0001;
pub const USBIP_CMD_UNLINK: u32 = 0x0002;
pub const USBIP_RET_SUBMIT: u32 = 0x0003;
pub const USBIP_RET_UNLINK: u32 = 0x0004;

pub const USBIP_DIR_OUT: u32 = 0;
pub const USBIP_DIR_IN: u32 = 1;

pub const USB_SPEED_FULL: u32 = 2;

/// `OP_REP_*` status codes.
pub const ST_OK: u32 = 0x00;
pub const ST_NA: u32 = 0x01;

/// Fixed size of a `usbip_header` (basic + command/reply union).
pub const HEADER_SIZE: usize = 48;
/// Fixed size of a `usbip_iso_packet_descriptor`.
pub const ISO_DESC_SIZE: usize = 16;

/// Exported USB interface summary inside `OP_REP_DEVLIST`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportedInterface {
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
}

/// Exported USB device metadata inside `OP_REP_DEVLIST` / `OP_REP_IMPORT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportedDevice {
    pub path: String,
    pub busid: String,
    pub busnum: u32,
    pub devnum: u32,
    pub speed: u32,
    pub id_vendor: u16,
    pub id_product: u16,
    pub bcd_device: u16,
    pub device_class: u8,
    pub device_subclass: u8,
    pub device_protocol: u8,
    pub configuration_value: u8,
    pub num_configurations: u8,
    pub interfaces: Vec<ExportedInterface>,
}

/// Parsed `OP_REQ_*` management message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpRequest {
    DevList,
    Import { busid: String },
}

/// Read an `OP_REQ_*` message from a TCP stream.
pub fn read_op_request(r: &mut impl Read) -> io::Result<OpRequest> {
    let mut header = [0u8; 8];
    r.read_exact(&mut header)?;
    let version = u16::from_be_bytes([header[0], header[1]]);
    let code = u16::from_be_bytes([header[2], header[3]]);
    if version != USBIP_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported USB/IP version: 0x{version:04x}"),
        ));
    }
    match code {
        OP_REQ_DEVLIST => Ok(OpRequest::DevList),
        OP_REQ_IMPORT => {
            let mut busid_buf = [0u8; 32];
            r.read_exact(&mut busid_buf)?;
            Ok(OpRequest::Import {
                busid: cstr_from_fixed(&busid_buf),
            })
        }
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported USB/IP op code: 0x{other:04x}"),
        )),
    }
}

/// Write an `OP_REP_DEVLIST` response listing all exported devices.
pub fn write_op_rep_devlist(w: &mut impl Write, devices: &[ExportedDevice]) -> io::Result<()> {
    let mut out = Vec::with_capacity(12 + devices.len() * 324);
    out.extend_from_slice(&USBIP_VERSION.to_be_bytes());
    out.extend_from_slice(&OP_REP_DEVLIST.to_be_bytes());
    out.extend_from_slice(&ST_OK.to_be_bytes());
    let count = u32::try_from(devices.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&count.to_be_bytes());
    for dev in devices {
        write_usb_device(&mut out, dev);
        for iface in &dev.interfaces {
            out.push(iface.class);
            out.push(iface.subclass);
            out.push(iface.protocol);
            out.push(0); // padding
        }
    }
    w.write_all(&out)
}

/// Write an `OP_REP_IMPORT` response (`Some(dev)` = OK, `None` = not available).
pub fn write_op_rep_import(w: &mut impl Write, device: Option<&ExportedDevice>) -> io::Result<()> {
    let mut out = Vec::with_capacity(320);
    out.extend_from_slice(&USBIP_VERSION.to_be_bytes());
    out.extend_from_slice(&OP_REP_IMPORT.to_be_bytes());
    if let Some(dev) = device {
        out.extend_from_slice(&ST_OK.to_be_bytes());
        write_usb_device(&mut out, dev);
    } else {
        out.extend_from_slice(&ST_NA.to_be_bytes());
    }
    w.write_all(&out)
}

fn write_usb_device(out: &mut Vec<u8>, dev: &ExportedDevice) {
    write_fixed_cstr(out, &dev.path, 256);
    write_fixed_cstr(out, &dev.busid, 32);
    out.extend_from_slice(&dev.busnum.to_be_bytes());
    out.extend_from_slice(&dev.devnum.to_be_bytes());
    out.extend_from_slice(&dev.speed.to_be_bytes());
    out.extend_from_slice(&dev.id_vendor.to_be_bytes());
    out.extend_from_slice(&dev.id_product.to_be_bytes());
    out.extend_from_slice(&dev.bcd_device.to_be_bytes());
    out.push(dev.device_class);
    out.push(dev.device_subclass);
    out.push(dev.device_protocol);
    out.push(dev.configuration_value);
    out.push(dev.num_configurations);
    let num_ifaces = u8::try_from(dev.interfaces.len()).unwrap_or(u8::MAX);
    out.push(num_ifaces);
}

fn write_fixed_cstr(out: &mut Vec<u8>, s: &str, len: usize) {
    let bytes = s.as_bytes();
    let copy_len = bytes.len().min(len.saturating_sub(1));
    out.extend_from_slice(&bytes[..copy_len]);
    out.resize(out.len() + (len - copy_len), 0);
}

fn cstr_from_fixed(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// Isochronous packet descriptor sent after transfer data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IsoPacketDesc {
    pub offset: u32,
    pub length: u32,
    pub actual_length: u32,
    pub status: i32,
}

impl IsoPacketDesc {
    pub const fn from_bytes(b: &[u8; ISO_DESC_SIZE]) -> Self {
        Self {
            offset: u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            length: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            actual_length: u32::from_be_bytes([b[8], b[9], b[10], b[11]]),
            status: i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
        }
    }

    pub fn write_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.offset.to_be_bytes());
        out.extend_from_slice(&self.length.to_be_bytes());
        out.extend_from_slice(&self.actual_length.to_be_bytes());
        out.extend_from_slice(&self.status.to_be_bytes());
    }
}

/// Parsed `USBIP_CMD_SUBMIT` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmdSubmit {
    pub seqnum: u32,
    pub devid: u32,
    pub direction: u32,
    pub ep: u32,
    pub transfer_flags: u32,
    pub transfer_buffer_length: u32,
    pub start_frame: u32,
    pub number_of_packets: u32,
    pub interval: u32,
    pub setup: [u8; 8],
    pub data: Vec<u8>,
    pub iso_packets: Vec<IsoPacketDesc>,
}

/// Parsed `USBIP_CMD_UNLINK` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmdUnlink {
    pub seqnum: u32,
    pub devid: u32,
    pub direction: u32,
    pub ep: u32,
    pub unlink_seqnum: u32,
}

/// Incoming URB command from the USB/IP client driver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsbIpCommand {
    Submit(CmdSubmit),
    Unlink(CmdUnlink),
}

/// Read the next `USBIP_CMD_SUBMIT` or `USBIP_CMD_UNLINK` from an imported TCP stream,
/// reusing `data_buf` and `iso_buf` to avoid per-URB heap allocations on the hot audio path.
pub fn read_command_into(
    r: &mut impl Read,
    data_buf: &mut Vec<u8>,
    iso_buf: &mut Vec<IsoPacketDesc>,
) -> io::Result<UsbIpCommandHeader> {
    let mut h = [0u8; HEADER_SIZE];
    r.read_exact(&mut h)?;

    let command = u32_be(&h, 0);
    let seqnum = u32_be(&h, 4);
    let devid = u32_be(&h, 8);
    let direction = u32_be(&h, 12);
    let ep = u32_be(&h, 16);

    match command {
        USBIP_CMD_SUBMIT => {
            let transfer_flags = u32_be(&h, 20);
            let transfer_buffer_length = u32_be(&h, 24);
            let start_frame = u32_be(&h, 28);
            let number_of_packets = u32_be(&h, 32);
            let interval = u32_be(&h, 36);
            let mut setup = [0u8; 8];
            setup.copy_from_slice(&h[40..48]);

            let iso_count = iso_packet_count(number_of_packets);

            // Guard against absurd malformed lengths over loopback.
            if transfer_buffer_length > 16 * 1024 * 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("transfer_buffer_length too large: {transfer_buffer_length}"),
                ));
            }
            if iso_count > 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("number_of_packets too large: {iso_count}"),
                ));
            }

            data_buf.clear();
            if direction == USBIP_DIR_OUT && transfer_buffer_length > 0 {
                data_buf.resize(transfer_buffer_length as usize, 0);
                r.read_exact(data_buf)?;
            }

            iso_buf.clear();
            iso_buf.reserve(iso_count);
            for _ in 0..iso_count {
                let mut d = [0u8; ISO_DESC_SIZE];
                r.read_exact(&mut d)?;
                iso_buf.push(IsoPacketDesc::from_bytes(&d));
            }

            Ok(UsbIpCommandHeader::Submit(CmdSubmitHeader {
                seqnum,
                devid,
                direction,
                ep,
                transfer_flags,
                transfer_buffer_length,
                start_frame,
                number_of_packets,
                interval,
                setup,
            }))
        }
        USBIP_CMD_UNLINK => {
            let unlink_seqnum = u32_be(&h, 20);
            Ok(UsbIpCommandHeader::Unlink(CmdUnlink {
                seqnum,
                devid,
                direction,
                ep,
                unlink_seqnum,
            }))
        }
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected USB/IP command: 0x{other:08x}"),
        )),
    }
}

/// Fixed-size header fields for a `USBIP_CMD_SUBMIT` request (payload lives in reusable buffers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmdSubmitHeader {
    pub seqnum: u32,
    pub devid: u32,
    pub direction: u32,
    pub ep: u32,
    pub transfer_flags: u32,
    pub transfer_buffer_length: u32,
    pub start_frame: u32,
    pub number_of_packets: u32,
    pub interval: u32,
    pub setup: [u8; 8],
}

/// Allocation-free command header parsed by [`read_command_into`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbIpCommandHeader {
    Submit(CmdSubmitHeader),
    Unlink(CmdUnlink),
}

/// Read the next `USBIP_CMD_SUBMIT` or `USBIP_CMD_UNLINK` from an imported TCP stream.
pub fn read_command(r: &mut impl Read) -> io::Result<UsbIpCommand> {
    let mut data = Vec::new();
    let mut iso_packets = Vec::new();
    match read_command_into(r, &mut data, &mut iso_packets)? {
        UsbIpCommandHeader::Submit(hdr) => Ok(UsbIpCommand::Submit(CmdSubmit {
            seqnum: hdr.seqnum,
            devid: hdr.devid,
            direction: hdr.direction,
            ep: hdr.ep,
            transfer_flags: hdr.transfer_flags,
            transfer_buffer_length: hdr.transfer_buffer_length,
            start_frame: hdr.start_frame,
            number_of_packets: hdr.number_of_packets,
            interval: hdr.interval,
            setup: hdr.setup,
            data,
            iso_packets,
        })),
        UsbIpCommandHeader::Unlink(u) => Ok(UsbIpCommand::Unlink(u)),
    }
}

/// Write a `USBIP_RET_SUBMIT` reply, reusing `out` to avoid per-URB heap allocations.
#[allow(clippy::too_many_arguments)]
pub fn write_ret_submit_into(
    w: &mut impl Write,
    out: &mut Vec<u8>,
    seqnum: u32,
    devid: u32,
    direction: u32,
    ep: u32,
    status: i32,
    actual_length: u32,
    start_frame: u32,
    number_of_packets: u32,
    error_count: u32,
    in_data: &[u8],
    iso_packets: &[IsoPacketDesc],
) -> io::Result<()> {
    out.clear();
    out.reserve(HEADER_SIZE + in_data.len() + iso_packets.len() * ISO_DESC_SIZE);
    out.extend_from_slice(&USBIP_RET_SUBMIT.to_be_bytes());
    out.extend_from_slice(&seqnum.to_be_bytes());
    out.extend_from_slice(&devid.to_be_bytes());
    out.extend_from_slice(&direction.to_be_bytes());
    out.extend_from_slice(&ep.to_be_bytes());
    out.extend_from_slice(&status.to_be_bytes());
    out.extend_from_slice(&actual_length.to_be_bytes());
    out.extend_from_slice(&start_frame.to_be_bytes());
    out.extend_from_slice(&number_of_packets.to_be_bytes());
    out.extend_from_slice(&error_count.to_be_bytes());
    out.extend_from_slice(&[0u8; 8]); // padding

    if direction == USBIP_DIR_IN && !in_data.is_empty() {
        out.extend_from_slice(in_data);
    }
    for pkt in iso_packets {
        pkt.write_to(out);
    }
    w.write_all(out)
}

/// Write a `USBIP_RET_SUBMIT` reply.
#[allow(clippy::too_many_arguments)]
pub fn write_ret_submit(
    w: &mut impl Write,
    seqnum: u32,
    devid: u32,
    direction: u32,
    ep: u32,
    status: i32,
    actual_length: u32,
    start_frame: u32,
    number_of_packets: u32,
    error_count: u32,
    in_data: &[u8],
    iso_packets: &[IsoPacketDesc],
) -> io::Result<()> {
    let mut out =
        Vec::with_capacity(HEADER_SIZE + in_data.len() + iso_packets.len() * ISO_DESC_SIZE);
    write_ret_submit_into(
        w,
        &mut out,
        seqnum,
        devid,
        direction,
        ep,
        status,
        actual_length,
        start_frame,
        number_of_packets,
        error_count,
        in_data,
        iso_packets,
    )
}

/// Write a `USBIP_RET_UNLINK` reply.
pub fn write_ret_unlink(w: &mut impl Write, cmd: CmdUnlink, status: i32) -> io::Result<()> {
    let mut out = Vec::with_capacity(HEADER_SIZE);
    out.extend_from_slice(&USBIP_RET_UNLINK.to_be_bytes());
    out.extend_from_slice(&cmd.seqnum.to_be_bytes());
    out.extend_from_slice(&cmd.devid.to_be_bytes());
    out.extend_from_slice(&cmd.direction.to_be_bytes());
    out.extend_from_slice(&cmd.ep.to_be_bytes());
    out.extend_from_slice(&status.to_be_bytes());
    out.extend_from_slice(&[0u8; 24]);
    w.write_all(&out)
}

const fn iso_packet_count(number_of_packets: u32) -> usize {
    if number_of_packets == 0 || number_of_packets == u32::MAX {
        0
    } else {
        number_of_packets as usize
    }
}

const fn u32_be(buf: &[u8; HEADER_SIZE], offset: usize) -> u32 {
    u32::from_be_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ])
}
