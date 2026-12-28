//! Loopback-only (`127.0.0.1`) USB/IP server hosting virtual UAC 1.0 devices.
//!
//! Security boundary: the server strictly binds to `127.0.0.1` so virtual
//! audio endpoints are never exposed on the LAN.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

fn trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("RUSTMIX_USBIP_TRACE").is_some())
}

fn trace_t0() -> Instant {
    static T0: OnceLock<Instant> = OnceLock::new();
    *T0.get_or_init(Instant::now)
}

fn trace(msg: &str) {
    if trace_enabled() {
        eprintln!("[usbip +{:>6}ms] {msg}", trace_t0().elapsed().as_millis());
    }
}

use crate::protocol::{
    CmdSubmitHeader, IsoPacketDesc, OpRequest, USBIP_DIR_IN, USBIP_DIR_OUT, UsbIpCommandHeader,
    read_command_into, read_op_request, write_op_rep_devlist, write_op_rep_import,
    write_ret_submit_into, write_ret_unlink,
};
use crate::ring::{BYTES_PER_MS, PcmRingBuffer};
use crate::timer::HighResTimer;
use crate::uac1::{ControlResponse, EndpointDirection, VirtualAudioDevice};

/// Linux `-EPIPE` returned to stall unsupported control requests.
const ERR_EPIPE: i32 = -32;
/// Linux `-ENOENT` returned for `CMD_UNLINK` when no matching URB is queued.
const ERR_ENOENT: i32 = -2;
/// Baseline per-connection scratch buffer sizes (sized for normal ISO audio URBs).
const SCRATCH_DATA_CAP: usize = BYTES_PER_MS * 16;
const SCRATCH_ISO_CAP: usize = 32;
const SCRATCH_WIRE_CAP: usize = SCRATCH_DATA_CAP + 512;
/// Shrink oversized per-connection scratch buffers back to baseline after large transfers.
const SCRATCH_SHRINK_DATA_THRESHOLD: usize = 64 * 1024;
const SCRATCH_SHRINK_ISO_THRESHOLD: usize = 256;

/// Hard upper bound on a single USB/IP capture IN allocation (64 KiB) to prevent
/// local clients from exhausting memory via oversized `transfer_buffer_length` or ISO sums.
const MAX_CAPTURE_IN_BYTES: usize = 64 * 1024;

/// Validates capture IN ISO packet descriptors before allocating `in_buf`.
///
/// Rejects packets whose `offset + length` overflows or exceeds `transfer_buffer_length`,
/// and rejects any packet sum exceeding `transfer_buffer_length` or `max_bytes`.
fn validate_capture_iso_total_len(
    transfer_buffer_length: u32,
    iso_packets: &[IsoPacketDesc],
    max_bytes: usize,
) -> io::Result<usize> {
    if (transfer_buffer_length as usize) > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "capture transfer_buffer_length {transfer_buffer_length} exceeds cap {max_bytes}"
            ),
        ));
    }
    let max_transfer = transfer_buffer_length as usize;
    let mut total: usize = 0;
    for pkt in iso_packets {
        let end = (pkt.offset as usize)
            .checked_add(pkt.length as usize)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "capture ISO offset+length overflow",
                )
            })?;
        if end > max_transfer {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "capture ISO packet range ({}..{end}) exceeds transfer length {max_transfer}",
                    pkt.offset
                ),
            ));
        }
        total = total.checked_add(pkt.length as usize).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "capture ISO total length overflow",
            )
        })?;
        if total > max_transfer {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("capture ISO total length {total} exceeds transfer length {max_transfer}"),
            ));
        }
    }
    Ok(total)
}

fn trim_scratch<T>(buf: &mut Vec<T>, baseline: usize, threshold: usize) {
    if buf.capacity() > threshold {
        buf.clear();
        buf.shrink_to(baseline);
    }
}

/// Live counters exposed by [`UsbIpServer::stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerStats {
    pub connections_accepted: u64,
    pub devices_attached: u64,
    pub urbs_handled: u64,
    pub iso_packets_handled: u64,
    pub audio_bytes_received: u64,
    pub audio_bytes_sent: u64,
}

#[derive(Default)]
struct AtomicStats {
    connections_accepted: AtomicU64,
    devices_attached: AtomicU64,
    urbs_handled: AtomicU64,
    iso_packets_handled: AtomicU64,
    audio_bytes_received: AtomicU64,
    audio_bytes_sent: AtomicU64,
}

impl AtomicStats {
    fn snapshot(&self) -> ServerStats {
        ServerStats {
            connections_accepted: self.connections_accepted.load(Ordering::Relaxed),
            devices_attached: self.devices_attached.load(Ordering::Relaxed),
            urbs_handled: self.urbs_handled.load(Ordering::Relaxed),
            iso_packets_handled: self.iso_packets_handled.load(Ordering::Relaxed),
            audio_bytes_received: self.audio_bytes_received.load(Ordering::Relaxed),
            audio_bytes_sent: self.audio_bytes_sent.load(Ordering::Relaxed),
        }
    }
}

/// Running loopback USB/IP server.
///
/// Dropping or calling [`UsbIpServer::shutdown`] stops accepting new connections
/// and joins the background accept thread.
pub struct UsbIpServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    stats: Arc<AtomicStats>,
    accept_thread: Option<JoinHandle<()>>,
}

impl UsbIpServer {
    /// Start listening strictly on `127.0.0.1:<port>` (pass `0` for an ephemeral free port).
    pub fn start(port: u16, devices: Vec<VirtualAudioDevice>) -> io::Result<Self> {
        let bind_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
        let listener = TcpListener::bind(bind_addr)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        trace(&format!("server listening on {addr}"));

        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(AtomicStats::default());
        let shared_devices: Vec<Arc<Mutex<VirtualAudioDevice>>> = devices
            .into_iter()
            .map(|d| Arc::new(Mutex::new(d)))
            .collect();

        let accept_stop = Arc::clone(&stop);
        let accept_stats = Arc::clone(&stats);
        let accept_thread = thread::Builder::new()
            .name("rustmix-usbip-accept".to_owned())
            .spawn(move || accept_loop(&listener, &shared_devices, &accept_stop, &accept_stats))?;

        Ok(Self {
            addr,
            stop,
            stats,
            accept_thread: Some(accept_thread),
        })
    }

    /// Loopback socket address the server is bound to.
    pub const fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// TCP port the server is bound to.
    pub const fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Snapshot of server protocol and audio counters.
    pub fn stats(&self) -> ServerStats {
        self.stats.snapshot()
    }

    /// Signal the server to stop and wait for the accept loop to exit.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for UsbIpServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn accept_loop(
    listener: &TcpListener,
    devices: &[Arc<Mutex<VirtualAudioDevice>>],
    stop: &Arc<AtomicBool>,
    stats: &Arc<AtomicStats>,
) {
    let mut workers = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                let _ = stream.set_nodelay(true);
                let _ = stream.set_nonblocking(false);
                stats.connections_accepted.fetch_add(1, Ordering::Relaxed);
                trace("tcp accepted");
                let devs = devices.to_vec();
                let s = Arc::clone(stop);
                let st = Arc::clone(stats);
                if let Ok(handle) = thread::Builder::new()
                    .name("rustmix-usbip-conn".to_owned())
                    .spawn(move || {
                        let _ = handle_connection(stream, &devs, &s, &st);
                    })
                {
                    workers.push(handle);
                }
            }
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(_) => break,
        }
    }
    for handle in workers {
        let _ = handle.join();
    }
}

#[allow(clippy::too_many_lines)]
fn handle_connection(
    mut stream: TcpStream,
    devices: &[Arc<Mutex<VirtualAudioDevice>>],
    stop: &Arc<AtomicBool>,
    stats: &Arc<AtomicStats>,
) -> io::Result<()> {
    let req = read_op_request(&mut stream)?;
    match req {
        OpRequest::DevList => {
            let exported: Vec<_> = devices
                .iter()
                .map(|d| {
                    d.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .exported_device()
                })
                .collect();
            write_op_rep_devlist(&mut stream, &exported)
        }
        OpRequest::Import { busid } => {
            let found = devices.iter().find(|d| {
                d.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .config
                    .busid
                    == busid
            });
            let Some(dev_arc) = found else {
                return write_op_rep_import(&mut stream, None);
            };
            let (exported, direction, ring) = {
                let dev = dev_arc
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (
                    dev.exported_device(),
                    dev.config.direction,
                    dev.ring.clone(),
                )
            };
            trace(&format!(
                "OP_REQ_IMPORT busid={busid} -> sending OP_REP_IMPORT"
            ));
            write_op_rep_import(&mut stream, Some(&exported))?;
            trace(&format!("OP_REP_IMPORT sent busid={busid}"));
            stats.devices_attached.fetch_add(1, Ordering::Relaxed);

            // Allow periodic shutdown checks during idle periods.
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let timer = HighResTimer::new();
            let mut next_iso_deadline: Option<Instant> = None;
            let mut logged_first_urb = false;

            // Reusable per-connection scratch buffers (zero heap allocations per ISO URB).
            let mut data_buf = Vec::with_capacity(SCRATCH_DATA_CAP);
            let mut iso_buf = Vec::with_capacity(SCRATCH_ISO_CAP);
            let mut in_buf = Vec::with_capacity(SCRATCH_DATA_CAP);
            let mut reply_descs = Vec::with_capacity(SCRATCH_ISO_CAP);
            let mut wire_buf = Vec::with_capacity(SCRATCH_WIRE_CAP);

            while !stop.load(Ordering::Relaxed) {
                let cmd = match read_command_into(&mut stream, &mut data_buf, &mut iso_buf) {
                    Ok(c) => c,
                    Err(ref e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                        ) =>
                    {
                        continue;
                    }
                    Err(e) => return Err(e),
                };

                match cmd {
                    UsbIpCommandHeader::Unlink(unlink) => {
                        write_ret_unlink(&mut stream, unlink, ERR_ENOENT)?;
                    }
                    UsbIpCommandHeader::Submit(submit) => {
                        stats.urbs_handled.fetch_add(1, Ordering::Relaxed);
                        if !logged_first_urb {
                            logged_first_urb = true;
                            trace(&format!(
                                "first URB busid={busid} ep={} bmReq=0x{:02x} bReq=0x{:02x}",
                                submit.ep, submit.setup[0], submit.setup[1]
                            ));
                        }
                        if submit.ep == 0 {
                            handle_control_urb(
                                &mut stream,
                                dev_arc,
                                &submit,
                                &data_buf,
                                &mut wire_buf,
                            )?;
                        } else {
                            handle_iso_urb(
                                &mut stream,
                                direction,
                                &ring,
                                &submit,
                                &data_buf,
                                &iso_buf,
                                stats,
                                &timer,
                                &mut next_iso_deadline,
                                &mut in_buf,
                                &mut reply_descs,
                                &mut wire_buf,
                            )?;
                        }
                    }
                }
                trim_scratch(
                    &mut data_buf,
                    SCRATCH_DATA_CAP,
                    SCRATCH_SHRINK_DATA_THRESHOLD,
                );
                trim_scratch(&mut in_buf, SCRATCH_DATA_CAP, SCRATCH_SHRINK_DATA_THRESHOLD);
                trim_scratch(
                    &mut wire_buf,
                    SCRATCH_WIRE_CAP,
                    SCRATCH_SHRINK_DATA_THRESHOLD,
                );
                trim_scratch(&mut iso_buf, SCRATCH_ISO_CAP, SCRATCH_SHRINK_ISO_THRESHOLD);
                trim_scratch(
                    &mut reply_descs,
                    SCRATCH_ISO_CAP,
                    SCRATCH_SHRINK_ISO_THRESHOLD,
                );
            }
            Ok(())
        }
    }
}

fn handle_control_urb(
    stream: &mut TcpStream,
    dev_arc: &Arc<Mutex<VirtualAudioDevice>>,
    submit: &CmdSubmitHeader,
    data_buf: &[u8],
    wire_buf: &mut Vec<u8>,
) -> io::Result<()> {
    let resp = dev_arc
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .handle_control(
            submit.setup,
            submit.transfer_buffer_length as usize,
            data_buf,
        );

    match resp {
        ControlResponse::Data(data) => {
            let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
            write_ret_submit_into(
                stream,
                wire_buf,
                submit.seqnum,
                submit.devid,
                submit.direction,
                submit.ep,
                0,
                len,
                0,
                submit.number_of_packets,
                0,
                &data,
                &[],
            )
        }
        ControlResponse::Ack => {
            let actual = if submit.direction == USBIP_DIR_OUT {
                submit.transfer_buffer_length
            } else {
                0
            };
            write_ret_submit_into(
                stream,
                wire_buf,
                submit.seqnum,
                submit.devid,
                submit.direction,
                submit.ep,
                0,
                actual,
                0,
                submit.number_of_packets,
                0,
                &[],
                &[],
            )
        }
        ControlResponse::Stall => write_ret_submit_into(
            stream,
            wire_buf,
            submit.seqnum,
            submit.devid,
            submit.direction,
            submit.ep,
            ERR_EPIPE,
            0,
            0,
            submit.number_of_packets,
            0,
            &[],
            &[],
        ),
    }
}

#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn handle_iso_urb(
    stream: &mut TcpStream,
    direction: EndpointDirection,
    ring: &PcmRingBuffer,
    submit: &CmdSubmitHeader,
    data_buf: &[u8],
    iso_packets: &[IsoPacketDesc],
    stats: &Arc<AtomicStats>,
    timer: &HighResTimer,
    next_deadline: &mut Option<Instant>,
    in_buf: &mut Vec<u8>,
    reply_descs: &mut Vec<IsoPacketDesc>,
    wire_buf: &mut Vec<u8>,
) -> io::Result<()> {
    let pkt_count = iso_packets.len();
    stats
        .iso_packets_handled
        .fetch_add(pkt_count as u64, Ordering::Relaxed);

    // Pace isochronous completions at exact 1 ms per Full-Speed packet using a
    // Windows high-resolution waitable timer (sub-ms accuracy, zero busy-spin CPU).
    if pkt_count > 0 {
        let now = Instant::now();
        let min_base = now.checked_sub(Duration::from_millis(24)).unwrap_or(now);
        let target =
            next_deadline.unwrap_or(now).max(min_base) + Duration::from_millis(pkt_count as u64);
        timer.sleep_until(target);
        *next_deadline = Some(target);
    }

    reply_descs.clear();
    reply_descs.reserve(pkt_count);
    in_buf.clear();
    let mut total_actual = 0u32;

    if submit.direction == USBIP_DIR_OUT && direction == EndpointDirection::Render {
        if pkt_count == 0 {
            ring.push(data_buf);
            total_actual = u32::try_from(data_buf.len()).unwrap_or(u32::MAX);
        } else {
            let mut ranges = iso_packets.iter().filter_map(|pkt| {
                let start = pkt.offset as usize;
                let end = start
                    .saturating_add(pkt.length as usize)
                    .min(data_buf.len());
                if start < end {
                    let len = u32::try_from(end - start).unwrap_or(u32::MAX);
                    total_actual = total_actual.saturating_add(len);
                    reply_descs.push(IsoPacketDesc {
                        offset: pkt.offset,
                        length: pkt.length,
                        actual_length: len,
                        status: 0,
                    });
                    Some((start, end))
                } else {
                    reply_descs.push(IsoPacketDesc {
                        offset: pkt.offset,
                        length: pkt.length,
                        actual_length: 0,
                        status: 0,
                    });
                    None
                }
            });
            ring.push_ranges(data_buf, &mut ranges);
        }
        stats
            .audio_bytes_received
            .fetch_add(u64::from(total_actual), Ordering::Relaxed);
    } else if submit.direction == USBIP_DIR_IN && direction == EndpointDirection::Capture {
        if pkt_count == 0 {
            let requested = submit.transfer_buffer_length as usize;
            if requested > MAX_CAPTURE_IN_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "capture transfer_buffer_length {requested} exceeds cap {MAX_CAPTURE_IN_BYTES}"
                    ),
                ));
            }
            let len = requested.max(BYTES_PER_MS);
            in_buf.resize(len, 0);
            ring.pop(in_buf);
            total_actual = u32::try_from(len).unwrap_or(u32::MAX);
        } else {
            let total_len = validate_capture_iso_total_len(
                submit.transfer_buffer_length,
                iso_packets,
                MAX_CAPTURE_IN_BYTES,
            )?;
            in_buf.resize(total_len, 0);
            // Pop all ISO packets for this URB under a single mutex lock.
            ring.pop(in_buf);
            for pkt in iso_packets {
                total_actual = total_actual.saturating_add(pkt.length);
                reply_descs.push(IsoPacketDesc {
                    offset: pkt.offset,
                    length: pkt.length,
                    actual_length: pkt.length,
                    status: 0,
                });
            }
        }
        stats
            .audio_bytes_sent
            .fetch_add(u64::from(total_actual), Ordering::Relaxed);
    } else {
        for pkt in iso_packets {
            reply_descs.push(IsoPacketDesc {
                offset: pkt.offset,
                length: pkt.length,
                actual_length: 0,
                status: 0,
            });
        }
    }

    write_ret_submit_into(
        stream,
        wire_buf,
        submit.seqnum,
        submit.devid,
        submit.direction,
        submit.ep,
        0,
        total_actual,
        submit.start_frame,
        submit.number_of_packets,
        0,
        in_buf,
        reply_descs,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_scratch_keeps_normal_capacity_and_shrinks_oversized_buffers() {
        let mut normal = Vec::<u8>::with_capacity(SCRATCH_DATA_CAP);
        let normal_cap = normal.capacity();
        trim_scratch(&mut normal, SCRATCH_DATA_CAP, SCRATCH_SHRINK_DATA_THRESHOLD);
        assert_eq!(normal.capacity(), normal_cap);

        let mut large = vec![0u8; 512 * 1024];
        trim_scratch(&mut large, SCRATCH_DATA_CAP, SCRATCH_SHRINK_DATA_THRESHOLD);
        assert_eq!(large, [] as [u8; 0]);
        assert!(large.capacity() < 512 * 1024);
    }

    #[test]
    fn rejects_oversized_iso_capture_packet_sum_before_allocating() {
        let valid = [
            IsoPacketDesc {
                offset: 0,
                length: 192,
                actual_length: 0,
                status: 0,
            },
            IsoPacketDesc {
                offset: 192,
                length: 192,
                actual_length: 0,
                status: 0,
            },
        ];
        assert_eq!(
            validate_capture_iso_total_len(384, &valid, MAX_CAPTURE_IN_BYTES).unwrap(),
            384
        );

        let oversized_sum = [
            IsoPacketDesc {
                offset: 0,
                length: 256,
                actual_length: 0,
                status: 0,
            },
            IsoPacketDesc {
                offset: 0,
                length: 256,
                actual_length: 0,
                status: 0,
            },
        ];
        assert!(validate_capture_iso_total_len(384, &oversized_sum, MAX_CAPTURE_IN_BYTES).is_err());

        let overflow = [IsoPacketDesc {
            offset: u32::MAX - 4,
            length: 16,
            actual_length: 0,
            status: 0,
        }];
        assert!(validate_capture_iso_total_len(u32::MAX, &overflow, MAX_CAPTURE_IN_BYTES).is_err());
    }
}
