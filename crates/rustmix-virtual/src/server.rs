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
    CmdSubmit, IsoPacketDesc, OpRequest, USBIP_DIR_IN, USBIP_DIR_OUT, UsbIpCommand, read_command,
    read_op_request, write_op_rep_devlist, write_op_rep_import, write_ret_submit, write_ret_unlink,
};
use crate::ring::BYTES_PER_MS;
use crate::uac1::{ControlResponse, EndpointDirection, VirtualAudioDevice};

/// Linux `-EPIPE` returned to stall unsupported control requests.
const ERR_EPIPE: i32 = -32;
/// Linux `-ENOENT` returned for `CMD_UNLINK` when no matching URB is queued.
const ERR_ENOENT: i32 = -2;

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
            let exported = dev_arc
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .exported_device();
            trace(&format!(
                "OP_REQ_IMPORT busid={busid} -> sending OP_REP_IMPORT"
            ));
            write_op_rep_import(&mut stream, Some(&exported))?;
            trace(&format!("OP_REP_IMPORT sent busid={busid}"));
            stats.devices_attached.fetch_add(1, Ordering::Relaxed);

            // Allow periodic shutdown checks during idle periods.
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut next_iso_deadline: Option<Instant> = None;
            let mut logged_first_urb = false;

            while !stop.load(Ordering::Relaxed) {
                let cmd = match read_command(&mut stream) {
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
                    UsbIpCommand::Unlink(unlink) => {
                        write_ret_unlink(&mut stream, unlink, ERR_ENOENT)?;
                    }
                    UsbIpCommand::Submit(submit) => {
                        stats.urbs_handled.fetch_add(1, Ordering::Relaxed);
                        if !logged_first_urb {
                            logged_first_urb = true;
                            trace(&format!(
                                "first URB busid={busid} ep={} bmReq=0x{:02x} bReq=0x{:02x}",
                                submit.ep, submit.setup[0], submit.setup[1]
                            ));
                        }
                        if submit.ep == 0 {
                            handle_control_urb(&mut stream, dev_arc, &submit)?;
                        } else {
                            handle_iso_urb(
                                &mut stream,
                                dev_arc,
                                &submit,
                                stats,
                                &mut next_iso_deadline,
                            )?;
                        }
                    }
                }
            }
            Ok(())
        }
    }
}

fn handle_control_urb(
    stream: &mut TcpStream,
    dev_arc: &Arc<Mutex<VirtualAudioDevice>>,
    submit: &CmdSubmit,
) -> io::Result<()> {
    let resp = dev_arc
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .handle_control(
            submit.setup,
            submit.transfer_buffer_length as usize,
            &submit.data,
        );

    match resp {
        ControlResponse::Data(data) => {
            let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
            write_ret_submit(
                stream,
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
            write_ret_submit(
                stream,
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
        ControlResponse::Stall => write_ret_submit(
            stream,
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

#[allow(clippy::too_many_lines)]
fn handle_iso_urb(
    stream: &mut TcpStream,
    dev_arc: &Arc<Mutex<VirtualAudioDevice>>,
    submit: &CmdSubmit,
    stats: &Arc<AtomicStats>,
    next_deadline: &mut Option<Instant>,
) -> io::Result<()> {
    let pkt_count = submit.iso_packets.len();
    stats
        .iso_packets_handled
        .fetch_add(pkt_count as u64, Ordering::Relaxed);

    // Pace isochronous completions at exact 1 ms per Full-Speed packet using a
    // monotonic deadline so `usbaudio.sys` sees steady 48 kHz timing even when
    // the OS sleep timer granularity is coarse (e.g. 15.6 ms on Windows).
    if pkt_count > 0 {
        let now = Instant::now();
        let min_base = now.checked_sub(Duration::from_millis(24)).unwrap_or(now);
        let target =
            next_deadline.unwrap_or(now).max(min_base) + Duration::from_millis(pkt_count as u64);
        if target > now {
            let remaining = target - now;
            if remaining > Duration::from_millis(2) {
                thread::sleep(remaining.saturating_sub(Duration::from_millis(2)));
            }
            while Instant::now() < target {
                thread::yield_now();
            }
        }
        *next_deadline = Some(target);
    }

    let dev = dev_arc
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let direction = dev.config.direction;
    let ring = dev.ring.clone();
    drop(dev);

    let mut reply_descs: Vec<IsoPacketDesc> = Vec::with_capacity(pkt_count);
    let mut in_buf = Vec::new();
    let mut total_actual = 0u32;

    if submit.direction == USBIP_DIR_OUT && direction == EndpointDirection::Render {
        if pkt_count == 0 {
            ring.push(&submit.data);
            total_actual = u32::try_from(submit.data.len()).unwrap_or(u32::MAX);
        } else {
            for pkt in &submit.iso_packets {
                let start = pkt.offset as usize;
                let end = start
                    .saturating_add(pkt.length as usize)
                    .min(submit.data.len());
                if start < end {
                    ring.push(&submit.data[start..end]);
                    let len = u32::try_from(end - start).unwrap_or(u32::MAX);
                    total_actual = total_actual.saturating_add(len);
                    reply_descs.push(IsoPacketDesc {
                        offset: pkt.offset,
                        length: pkt.length,
                        actual_length: len,
                        status: 0,
                    });
                } else {
                    reply_descs.push(IsoPacketDesc {
                        offset: pkt.offset,
                        length: pkt.length,
                        actual_length: 0,
                        status: 0,
                    });
                }
            }
        }
        stats
            .audio_bytes_received
            .fetch_add(u64::from(total_actual), Ordering::Relaxed);
    } else if submit.direction == USBIP_DIR_IN && direction == EndpointDirection::Capture {
        if pkt_count == 0 {
            let len = (submit.transfer_buffer_length as usize).max(BYTES_PER_MS);
            in_buf.resize(len, 0);
            ring.pop(&mut in_buf);
            total_actual = u32::try_from(len).unwrap_or(u32::MAX);
        } else {
            for pkt in &submit.iso_packets {
                let len = pkt.length as usize;
                let start = in_buf.len();
                in_buf.resize(start + len, 0);
                ring.pop(&mut in_buf[start..start + len]);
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
        for pkt in &submit.iso_packets {
            reply_descs.push(IsoPacketDesc {
                offset: pkt.offset,
                length: pkt.length,
                actual_length: 0,
                status: 0,
            });
        }
    }

    write_ret_submit(
        stream,
        submit.seqnum,
        submit.devid,
        submit.direction,
        submit.ep,
        0,
        total_actual,
        submit.start_frame,
        submit.number_of_packets,
        0,
        &in_buf,
        &reply_descs,
    )
}
