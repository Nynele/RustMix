//! Development/test-build top bar metadata, log header formatting, and clipboard helpers.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum amount of trailing log bytes copied to the clipboard.
pub const MAX_CLIPBOARD_LOG_BYTES: usize = 256 * 1024;

/// True only for development/test builds (disabled in production/main builds).
pub const IS_DEV_BUILD: bool = cfg!(dev_build);

/// Extra layout height added below the native titlebar (`0.0` because the dev bar lives inside it).
pub const fn reserved_height() -> f64 {
    0.0
}

/// Compile-time build identity emitted by `build.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: &'static str,
    pub label: &'static str,
    pub pr: &'static str,
    pub branch: &'static str,
    pub commit: &'static str,
    pub is_dev: bool,
}

/// Returns the compile-time build metadata for this binary.
pub const fn build_info() -> BuildInfo {
    BuildInfo {
        version: env!("CARGO_PKG_VERSION"),
        label: env!("RUSTMIX_BUILD_LABEL"),
        pr: env!("RUSTMIX_BUILD_PR"),
        branch: env!("RUSTMIX_BUILD_BRANCH"),
        commit: env!("RUSTMIX_BUILD_COMMIT"),
        is_dev: IS_DEV_BUILD,
    }
}

/// Shared path to the WinUI application log file.
pub fn log_file_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    base.join("RustMix").join("logs").join("rustmix-winui.log")
}

/// Formats the UTC timestamp string (`YYYY-MM-DD HH:MM:SS UTC`) without external crates.
fn utc_timestamp_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format_utc_epoch(secs)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn format_utc_epoch(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let sod = epoch_secs % 86_400;
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;

    // Howard Hinnant's civil-from-days algorithm (Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

fn normalized_branch(branch: &str) -> &str {
    let trimmed = branch.trim();
    if trimmed.is_empty() { "local" } else { trimmed }
}

fn normalized_commit(commit: &str) -> &str {
    let trimmed = commit.trim();
    if trimmed.is_empty() {
        "unknown"
    } else {
        trimmed
    }
}

/// Formats the compact build identity text shown in the top bar.
pub fn format_bar_identity(info: BuildInfo) -> String {
    let mut parts = Vec::with_capacity(3);
    if !info.pr.trim().is_empty() {
        parts.push(format!("PR #{}", info.pr.trim().trim_start_matches('#')));
    }
    parts.push(normalized_branch(info.branch).to_owned());
    parts.push(normalized_commit(info.commit).to_owned());
    parts.join("  ·  ")
}

/// Formats the build identity header prepended to copied logs.
pub fn format_log_header(info: BuildInfo, timestamp: &str, log_path: &Path) -> String {
    let pr_display = if info.pr.trim().is_empty() {
        "N/A".to_owned()
    } else {
        format!("#{}", info.pr.trim().trim_start_matches('#'))
    };
    let mode = if !info.label.trim().is_empty() {
        info.label.trim()
    } else if info.is_dev {
        "Test build"
    } else {
        "Release"
    };
    format!(
        "=== RustMix Build Info ===\n\
         Version: {}\n\
         Mode: {mode}\n\
         PR: {pr_display}\n\
         Branch: {}\n\
         Commit: {}\n\
         Copied at: {timestamp}\n\
         Log file: {}\n\
         ==========================",
        info.version,
        normalized_branch(info.branch),
        normalized_commit(info.commit),
        log_path.display()
    )
}

/// Reads up to the last `max_bytes` of `path`, aligned to a line boundary when truncated.
/// Returns `(contents, was_truncated)`.
pub fn read_log_tail(path: &Path, max_bytes: usize) -> (String, bool) {
    let Ok(meta) = fs::metadata(path) else {
        return ("(No log entries yet.)\n".to_owned(), false);
    };
    let total_len = meta.len();
    if total_len == 0 {
        return ("(No log entries yet.)\n".to_owned(), false);
    }

    let Ok(mut file) = File::open(path) else {
        return ("(Unable to read log file.)\n".to_owned(), false);
    };

    let max_u64 = max_bytes as u64;
    if total_len <= max_u64 {
        let mut buf = Vec::with_capacity(usize::try_from(total_len).unwrap_or(0));
        if file.read_to_end(&mut buf).is_err() {
            return ("(Unable to read log file.)\n".to_owned(), false);
        }
        return (String::from_utf8_lossy(&buf).into_owned(), false);
    }

    let start = total_len.saturating_sub(max_u64);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return ("(Unable to read log file.)\n".to_owned(), false);
    }
    let mut buf = Vec::with_capacity(max_bytes);
    if file.read_to_end(&mut buf).is_err() {
        return ("(Unable to read log file.)\n".to_owned(), false);
    }

    let raw = String::from_utf8_lossy(&buf);
    let body = raw.find('\n').map_or(raw.as_ref(), |idx| &raw[idx + 1..]);
    let shown_kb = max_bytes / 1024;
    let total_kb = total_len / 1024;
    let notice =
        format!("[... truncated older logs; showing last {shown_kb} KB of {total_kb} KB ...]\n");
    (format!("{notice}{body}"), true)
}

/// Builds the full clipboard payload: build identity header + app logs.
pub fn build_clipboard_payload(info: BuildInfo, log_path: &Path) -> String {
    let header = format_log_header(info, &utc_timestamp_now(), log_path);
    let (logs, _) = read_log_tail(log_path, MAX_CLIPBOARD_LOG_BYTES);
    format!("{header}\n\n{logs}")
}

/// Copies the app logs (with build identity header) to the system clipboard.
/// Returns `true` on success.
pub fn copy_logs_to_clipboard(log_path: &Path) -> bool {
    let payload = build_clipboard_payload(build_info(), log_path);
    copy_text_to_clipboard(&payload)
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn copy_text_to_clipboard(text: &str) -> bool {
    use std::ffi::c_void;
    use std::ptr;

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(hwnd_new_owner: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalFree(mem: *mut c_void) -> *mut c_void;
    }

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    // Retry briefly in case a clipboard manager holds the clipboard open.
    let mut opened = false;
    for attempt in 0..5 {
        if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
            opened = true;
            break;
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    if !opened {
        return false;
    }

    let ok = unsafe {
        if EmptyClipboard() == 0 {
            false
        } else {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                false
            } else {
                let locked = GlobalLock(hmem);
                if locked.is_null() {
                    let _ = GlobalFree(hmem);
                    false
                } else {
                    ptr::copy_nonoverlapping(
                        wide.as_ptr().cast::<u8>(),
                        locked.cast::<u8>(),
                        byte_len,
                    );
                    let _ = GlobalUnlock(hmem);
                    if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                        let _ = GlobalFree(hmem);
                        false
                    } else {
                        true
                    }
                }
            }
        }
    };
    unsafe {
        let _ = CloseClipboard();
    }
    ok
}

#[cfg(not(target_os = "windows"))]
fn copy_text_to_clipboard(_text: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn sample_info() -> BuildInfo {
        BuildInfo {
            version: "0.2.0",
            label: "Test build",
            pr: "52",
            branch: "feat/dev-top-bar",
            commit: "61dcce1",
            is_dev: true,
        }
    }

    #[test]
    fn bar_identity_with_and_without_pr() {
        assert_eq!(
            format_bar_identity(sample_info()),
            "PR #52  ·  feat/dev-top-bar  ·  61dcce1"
        );
        let local = BuildInfo {
            pr: "",
            branch: "",
            commit: "",
            ..sample_info()
        };
        assert_eq!(format_bar_identity(local), "local  ·  unknown");
    }

    #[test]
    fn log_header_contains_identity_and_pr_fallback() {
        let path = Path::new("C:\\logs\\rustmix-winui.log");
        let with_pr = format_log_header(sample_info(), "2026-12-28 01:00:00 UTC", path);
        assert!(with_pr.contains("PR: #52"));
        assert!(with_pr.contains("Branch: feat/dev-top-bar"));
        assert!(with_pr.contains("Commit: 61dcce1"));
        assert!(with_pr.contains("Mode: Test build"));

        let no_pr = format_log_header(
            BuildInfo {
                pr: "",
                ..sample_info()
            },
            "2026-12-28 01:00:00 UTC",
            path,
        );
        assert!(no_pr.contains("PR: N/A"));
    }

    #[test]
    fn utc_epoch_formats_known_timestamp() {
        assert_eq!(format_utc_epoch(0), "1970-01-01 00:00:00 UTC");
        // 2026-12-28 00:00:00 UTC
        assert_eq!(format_utc_epoch(1_798_416_000), "2026-12-28 00:00:00 UTC");
    }

    #[test]
    fn read_log_tail_handles_missing_small_and_truncated() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rustmix-dev-bar-test-{unique}"));
        fs::create_dir_all(&dir).expect("create temp dir");

        let missing = dir.join("missing.log");
        let (text, truncated) = read_log_tail(&missing, 64);
        assert!(!truncated);
        assert!(text.contains("No log entries yet"));

        let small = dir.join("small.log");
        fs::write(&small, "line1\nline2\n").expect("write small log");
        let (text, truncated) = read_log_tail(&small, 64);
        assert!(!truncated);
        assert_eq!(text, "line1\nline2\n");

        let large = dir.join("large.log");
        let content = "0123456789\n".repeat(20); // 220 bytes
        fs::write(&large, &content).expect("write large log");
        let (text, truncated) = read_log_tail(&large, 64);
        assert!(truncated);
        assert!(text.contains("truncated older logs"));
        assert!(text.ends_with("0123456789\n"));

        let payload = build_clipboard_payload(sample_info(), &small);
        assert!(payload.contains("PR: #52"));
        assert!(payload.contains("Branch: feat/dev-top-bar"));
        assert!(payload.contains("Commit: 61dcce1"));
        assert!(payload.contains("line1\nline2\n"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compile_time_build_info_has_fallbacks() {
        let info = build_info();
        assert_ne!(info.version, "");
        assert_ne!(info.label, "");
        assert_ne!(info.branch, "");
        assert_ne!(info.commit, "");
    }
}
