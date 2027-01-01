//! Windows system integration helpers for `apps/rustmix-m3`:
//! - Single-instance mutex (`Local\RustMixM3SingleInstance`)
//! - Launch at startup (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`)
//! - RustMix Windows default-endpoint detection & status check

use rustmix_audio::AudioDevice;

/// Held for the lifetime of the app process to enforce single instance.
pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    _handle: isize,
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::w;

    let handle = unsafe { CreateMutexW(None, false, w!("Local\\RustMixM3SingleInstance")) }.ok()?;
    let last_err = unsafe { GetLastError() };
    if last_err == ERROR_ALREADY_EXISTS {
        return None;
    }
    Some(SingleInstanceGuard {
        _handle: handle.0 as isize,
    })
}

#[cfg(not(target_os = "windows"))]
pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    Some(SingleInstanceGuard {})
}

/// Enable or disable RustMix autostart via `HKCU\...\Run` (zero unsafe).
#[cfg(target_os = "windows")]
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "RustMix";

    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let val = format!("\"{}\"", exe.display());
        let status = Command::new("reg.exe")
            .args(["add", KEY, "/v", VALUE, "/t", "REG_SZ", "/d", &val, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err("Failed to write startup registry key.".to_string())
        }
    } else {
        let _ = Command::new("reg.exe")
            .args(["delete", KEY, "/v", VALUE, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_autostart_enabled(_enabled: bool) -> Result<(), String> {
    Ok(())
}

/// True when any RustMix virtual playback or recording device is currently Windows default.
pub fn has_rustmix_default_endpoint(playback: &[AudioDevice], capture: &[AudioDevice]) -> bool {
    let is_rmx = |d: &AudioDevice| d.is_default && d.name.to_ascii_lowercase().contains("rustmix");
    playback.iter().any(is_rmx) || capture.iter().any(is_rmx)
}

/// Locate the virtual `RustMix - Game` playback and `RustMix - Mic` capture IDs.
pub fn find_rustmix_default_targets<'a>(
    playback: &'a [AudioDevice],
    capture: &'a [AudioDevice],
) -> (Option<&'a str>, Option<&'a str>) {
    let game_id = playback
        .iter()
        .find(|d| {
            let l = d.name.to_ascii_lowercase();
            l.contains("rustmix") && l.contains("game")
        })
        .map(|d| d.id.as_str());
    let mic_id = capture
        .iter()
        .find(|d| {
            let l = d.name.to_ascii_lowercase();
            l.contains("rustmix") && l.contains("mic")
        })
        .map(|d| d.id.as_str());
    (game_id, mic_id)
}
