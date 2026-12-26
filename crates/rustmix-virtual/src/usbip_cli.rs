//! Safe wrapper around the unmodified `usbip-win2` CLI (`usbip.exe`).
//!
//! Sharing invariant: `RustMix` attaches against its own loopback TCP port and
//! detaches **only** the port numbers it attached — never `usbip detach --all`.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::VirtualAudioError;

/// Windows process creation flag that suppresses spawning a console window
/// for CLI helpers (`usbip.exe`) invoked by the GUI process.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn new_usbip_command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Default installation path of `usbip-win2`'s CLI on Windows.
pub fn default_usbip_exe() -> Option<PathBuf> {
    let program_files = std::env::var_os("ProgramFiles")?;
    let candidate = Path::new(&program_files).join("USBip").join("usbip.exe");
    if candidate.exists() {
        Some(candidate)
    } else {
        None
    }
}

/// Check whether `usbip-win2` appears to be installed on this machine.
pub fn is_usbip_installed() -> bool {
    default_usbip_exe().is_some()
}

/// Attach a virtual device exported by our loopback USB/IP server.
///
/// Runs: `usbip.exe --tcp-port <port> attach --remote 127.0.0.1 --bus-id <busid> --terse --once --receive-mode low-latency`
pub fn attach_local(exe: &Path, port: u16, busid: &str) -> Result<String, VirtualAudioError> {
    let output = new_usbip_command(exe)
        .arg("--tcp-port")
        .arg(port.to_string())
        .arg("attach")
        .arg("--remote")
        .arg("127.0.0.1")
        .arg("--bus-id")
        .arg(busid)
        .arg("--terse")
        .arg("--once")
        .arg("--receive-mode")
        .arg("low-latency")
        .output()
        .map_err(|e| VirtualAudioError::Cli(format!("failed to launch usbip.exe: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(VirtualAudioError::Cli(format!(
            "usbip attach failed ({}): {} {}",
            output.status,
            stdout.trim(),
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Detach a single virtual USB/IP port previously attached by `RustMix`.
///
/// Never passes `--all` so other apps sharing `usbip-win2` are unaffected.
pub fn detach_port(exe: &Path, usbip_port: u32) -> Result<(), VirtualAudioError> {
    let output = new_usbip_command(exe)
        .arg("detach")
        .arg("--port")
        .arg(usbip_port.to_string())
        .output()
        .map_err(|e| VirtualAudioError::Cli(format!("failed to launch usbip.exe: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(VirtualAudioError::Cli(format!(
            "usbip detach --port {usbip_port} failed ({}): {} {}",
            output.status,
            stdout.trim(),
            stderr.trim()
        )));
    }
    Ok(())
}

/// Query currently attached virtual USB/IP ports (`usbip.exe port`).
pub fn list_ports(exe: &Path) -> Result<String, VirtualAudioError> {
    let output = new_usbip_command(exe)
        .arg("port")
        .output()
        .map_err(|e| VirtualAudioError::Cli(format!("failed to launch usbip.exe: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(VirtualAudioError::Cli(format!(
            "usbip port failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Extract the attached virtual port number from `usbip attach` output, if present.
///
/// Matches terse output (`"1"`) as well as verbose patterns (`"port 00"`, `"Port 12"`).
pub fn parse_attached_port(stdout: &str) -> Option<u32> {
    let trimmed = stdout.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        return trimmed.parse::<u32>().ok();
    }
    let lower = trimmed.to_ascii_lowercase();
    let idx = lower.find("port")?;
    let rest = lower[idx + 4..].trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_port_from_attach_output() {
        assert_eq!(parse_attached_port("1"), Some(1));
        assert_eq!(parse_attached_port(" 12 \r\n"), Some(12));
        assert_eq!(
            parse_attached_port("succesfully attached to port 00"),
            Some(0)
        );
        assert_eq!(parse_attached_port("attached on Port 12"), Some(12));
        assert_eq!(parse_attached_port("no port number here"), None);
    }
}
