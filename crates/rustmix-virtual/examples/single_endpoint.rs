//! Spike runner for `RustMix` Phase 2 virtual audio endpoints via `usbip-win2`.
//!
//! Usage:
//!   `cargo run -p rustmix-virtual --example single_endpoint -- [--all] [--attach] [--seconds 30] [--port 0]`
//!
//! - Without `--attach`, starts the loopback USB/IP server and prints the exact
//!   `usbip.exe` command to attach it manually.
//! - With `--attach`, invokes the unmodified `usbip-win2` CLI to attach only the
//!   exported `RustMix` bus ID(s), prints live telemetry every second, and detaches
//!   **only** the attached `RustMix` port(s) on exit.

use std::time::{Duration, Instant};

use rustmix_virtual::usbip_cli::{
    attach_local, default_usbip_exe, detach_port, parse_attached_port,
};
use rustmix_virtual::{RustMixChannel, UsbIpServer, create_all_channels};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let serve_all = args.iter().any(|a| a == "--all");
    let do_attach = args.iter().any(|a| a == "--attach");
    let seconds = parse_u64_flag(&args, "--seconds").unwrap_or(30);
    let port = parse_u64_flag(&args, "--port").map_or(0u16, |p| u16::try_from(p).unwrap_or(0));

    let devices = if serve_all {
        create_all_channels(40)
    } else {
        vec![RustMixChannel::Game.create_device(40)]
    };

    let rings: Vec<_> = devices
        .iter()
        .map(|d| {
            (
                d.config.product_name.clone(),
                d.config.busid.clone(),
                d.ring.clone(),
            )
        })
        .collect();

    let mut server = UsbIpServer::start(port, devices)?;
    let bound_port = server.port();
    println!("RustMix USB/IP server listening on {}", server.local_addr());
    for (name, busid, _) in &rings {
        println!("  exported: {name} (busid={busid})");
    }

    let mut attached_ports: Vec<u32> = Vec::new();
    let usbip_exe = default_usbip_exe();

    if do_attach {
        let Some(ref exe) = usbip_exe else {
            eprintln!(
                "usbip-win2 is not installed at %ProgramFiles%\\USBip\\usbip.exe.\n\
                 Install the unmodified WHLK-signed USBip-0.9.8.1-x64.exe first."
            );
            server.shutdown();
            return Ok(());
        };
        for (name, busid, _) in &rings {
            match attach_local(exe, bound_port, busid) {
                Ok(out) => {
                    println!("  attached {name} ({busid}): {out}");
                    if let Some(p) = parse_attached_port(&out) {
                        attached_ports.push(p);
                    }
                }
                Err(e) => eprintln!("  failed to attach {name} ({busid}): {e}"),
            }
        }
    } else {
        println!("Run manually (with usbip-win2 installed):");
        for (_, busid, _) in &rings {
            println!(
                "  \"$env:ProgramFiles\\USBip\\usbip.exe\" --tcp-port {bound_port} attach --remote 127.0.0.1 --bus-id {busid} --terse --once"
            );
        }
    }

    let start = Instant::now();
    let deadline = start + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(1));
        let st = server.stats();
        println!(
            "[{:>3}s] conns={} attached={} urbs={} iso={} rx={}B tx={}B",
            start.elapsed().as_secs(),
            st.connections_accepted,
            st.devices_attached,
            st.urbs_handled,
            st.iso_packets_handled,
            st.audio_bytes_received,
            st.audio_bytes_sent,
        );
    }

    if let Some(ref exe) = usbip_exe {
        for p in attached_ports {
            match detach_port(exe, p) {
                Ok(()) => println!("  detached port {p}"),
                Err(e) => eprintln!("  failed to detach port {p}: {e}"),
            }
        }
    }

    server.shutdown();
    println!("server stopped cleanly.");
    Ok(())
}

fn parse_u64_flag(args: &[String], flag: &str) -> Option<u64> {
    let idx = args.iter().position(|a| a == flag)?;
    args.get(idx + 1)?.parse::<u64>().ok()
}
