//! Development/test-build top bar metadata, log header formatting, and clipboard helpers.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum amount of trailing log bytes copied to the clipboard.
pub const MAX_CLIPBOARD_LOG_BYTES: usize = 256 * 1024;

/// True only for development/test builds (disabled in production/main builds).
pub const IS_DEV_BUILD: bool = cfg!(dev_build);

/// Height of the custom WinUI title bar (`48.0` DIP in dev builds, `32.0` DIP otherwise).
pub const fn titlebar_height() -> f64 {
    if IS_DEV_BUILD { 48.0 } else { 32.0 }
}

/// Extra layout height added below the native titlebar (`0.0` because the dev bar lives inside it).
pub const fn reserved_height() -> f64 {
    0.0
}

/// Computes the vertical coordinate for drag ghosts positioned inside `app_root` from
/// window-client pointer `window_y` and cursor `grab_offset`.
///
/// In dev builds `app_root` begins below the 48 DIP custom title bar; in production builds
/// `app_root` starts at the window top via `window_frame`.
pub fn drag_ghost_top(window_y: f64, grab_offset: f64) -> f64 {
    drag_ghost_top_for_mode(window_y, grab_offset, IS_DEV_BUILD)
}

fn drag_ghost_top_for_mode(window_y: f64, grab_offset: f64, is_dev: bool) -> f64 {
    let dev_offset = if is_dev { titlebar_height() } else { 0.0 };
    (window_y - grab_offset - dev_offset).max(0.0)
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

/// Reads up to the last `max_bytes` of `path` using a bounded snapshot from the opened handle.
///
/// - A missing (`NotFound`) or empty file returns `Ok(("(No log entries yet.)\n", false))`.
/// - Genuine I/O errors (permission denied, directory path, seek/read errors) return `Err`.
/// - When truncated, inspects the byte immediately before the seek offset and skips the first
///   record only when the seek landed inside a line (keeping complete line-aligned records).
pub fn read_log_tail(path: &Path, max_bytes: usize) -> io::Result<(String, bool)> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok(("(No log entries yet.)\n".to_owned(), false));
        }
        Err(err) => return Err(err),
    };
    let total_len = file.metadata()?.len();
    if total_len == 0 {
        return Ok(("(No log entries yet.)\n".to_owned(), false));
    }

    let max_u64 = max_bytes as u64;
    if total_len <= max_u64 {
        let cap = usize::try_from(total_len)
            .unwrap_or(max_bytes)
            .min(max_bytes);
        let mut buf = Vec::with_capacity(cap);
        file.by_ref().take(total_len).read_to_end(&mut buf)?;
        if buf.is_empty() {
            return Ok(("(No log entries yet.)\n".to_owned(), false));
        }
        return Ok((String::from_utf8_lossy(&buf).into_owned(), false));
    }

    let start = total_len - max_u64;
    let line_aligned = if start == 0 {
        true
    } else {
        let mut prev = [0u8; 1];
        file.seek(SeekFrom::Start(start - 1))?;
        file.read_exact(&mut prev)?;
        prev[0] == b'\n'
    };

    let mut buf = Vec::with_capacity(max_bytes);
    file.by_ref().take(max_u64).read_to_end(&mut buf)?;

    let raw = String::from_utf8_lossy(&buf);
    let body = if line_aligned {
        raw.as_ref()
    } else {
        raw.find('\n').map_or(raw.as_ref(), |idx| &raw[idx + 1..])
    };
    let notice = if max_bytes >= 1024 {
        format!(
            "[... truncated older logs; showing last {} KB of {} KB ...]\n",
            max_bytes / 1024,
            total_len / 1024
        )
    } else {
        format!(
            "[... truncated older logs; showing last {max_bytes} bytes of {total_len} bytes ...]\n"
        )
    };
    Ok((format!("{notice}{body}"), true))
}

/// Builds the full clipboard payload: build identity header + app logs.
pub fn build_clipboard_payload(info: BuildInfo, log_path: &Path) -> io::Result<String> {
    let header = format_log_header(info, &utc_timestamp_now(), log_path);
    let (logs, _) = read_log_tail(log_path, MAX_CLIPBOARD_LOG_BYTES)?;
    Ok(format!("{header}\n\n{logs}"))
}

/// Copies the app logs (with build identity header) to the system clipboard using `owner_hwnd`
/// as the clipboard owner so `EmptyClipboard`/`SetClipboardData` publish reliably.
pub fn copy_logs_to_clipboard(log_path: &Path, owner_hwnd: isize) -> Result<(), String> {
    let payload = build_clipboard_payload(build_info(), log_path)
        .map_err(|err| format!("failed to read log file: {err}"))?;
    copy_text_to_clipboard(&payload, owner_hwnd)
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn copy_text_to_clipboard(text: &str, owner_hwnd: isize) -> Result<(), String> {
    use std::ffi::c_void;

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn IsWindow(hwnd: isize) -> i32;
        fn OpenClipboard(hwnd_new_owner: isize) -> i32;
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

    // Require a valid owner HWND before opening/clearing the clipboard.
    // Per Win32 docs, OpenClipboard(NULL) + EmptyClipboard() leaves a null owner
    // and causes SetClipboardData() to fail after destroying the previous entry.
    if owner_hwnd == 0 || unsafe { IsWindow(owner_hwnd) } == 0 {
        return Err("missing valid owner window handle for clipboard".to_owned());
    }

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    // Allocate and populate global memory BEFORE opening or emptying the clipboard so
    // allocation/lock failures can never destroy another application's clipboard entry.
    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) };
    if hmem.is_null() {
        return Err("GlobalAlloc failed for clipboard buffer".to_owned());
    }
    let locked = unsafe { GlobalLock(hmem) };
    if locked.is_null() {
        unsafe {
            let _ = GlobalFree(hmem);
        }
        return Err("GlobalLock failed for clipboard buffer".to_owned());
    }
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), locked.cast::<u8>(), byte_len);
        let _ = GlobalUnlock(hmem);
    }

    // Retry briefly in case a clipboard manager holds the clipboard open.
    let mut opened = false;
    for attempt in 0..5 {
        if unsafe { OpenClipboard(owner_hwnd) } != 0 {
            opened = true;
            break;
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    if !opened {
        unsafe {
            let _ = GlobalFree(hmem);
        }
        return Err("OpenClipboard failed".to_owned());
    }

    let result = unsafe {
        if EmptyClipboard() == 0 {
            let _ = GlobalFree(hmem);
            Err("EmptyClipboard failed".to_owned())
        } else if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            let _ = GlobalFree(hmem);
            Err("SetClipboardData failed".to_owned())
        } else {
            // Ownership transferred to the OS on success; do not free hmem.
            Ok(())
        }
    };
    unsafe {
        let _ = CloseClipboard();
    }
    result
}

#[cfg(not(target_os = "windows"))]
fn copy_text_to_clipboard(_text: &str, _owner_hwnd: isize) -> Result<(), String> {
    Err("clipboard copy is only supported on Windows".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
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

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rustmix-dev-bar-{tag}-{unique}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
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
    fn read_log_tail_handles_missing_empty_small_and_truncated() {
        let dir = unique_temp_dir("tail");

        let missing = dir.join("missing.log");
        let (text, truncated) = read_log_tail(&missing, 64).expect("missing log should succeed");
        assert!(!truncated);
        assert!(text.contains("No log entries yet"));

        let empty = dir.join("empty.log");
        fs::write(&empty, "").expect("write empty log");
        let (text, truncated) = read_log_tail(&empty, 64).expect("empty log should succeed");
        assert!(!truncated);
        assert!(text.contains("No log entries yet"));

        let small = dir.join("small.log");
        fs::write(&small, "line1\nline2\n").expect("write small log");
        let (text, truncated) = read_log_tail(&small, 64).expect("small log should succeed");
        assert!(!truncated);
        assert_eq!(text, "line1\nline2\n");

        let large = dir.join("large.log");
        let content = "0123456789\n".repeat(20); // 220 bytes
        fs::write(&large, &content).expect("write large log");
        let (text, truncated) = read_log_tail(&large, 64).expect("large log should succeed");
        assert!(truncated);
        assert!(text.contains("truncated older logs"));
        assert!(text.ends_with("0123456789\n"));

        let payload = build_clipboard_payload(sample_info(), &small).expect("payload should build");
        assert!(payload.contains("PR: #52"));
        assert!(payload.contains("Branch: feat/dev-top-bar"));
        assert!(payload.contains("Commit: 61dcce1"));
        assert!(payload.contains("line1\nline2\n"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_log_tail_keeps_complete_first_line_when_seek_is_aligned() {
        let dir = unique_temp_dir("aligned");
        let log = dir.join("aligned.log");
        // "old\n" (4 bytes) + "last\n" (5 bytes) = 9 bytes
        fs::write(&log, "old\nlast\n").expect("write aligned log");

        // Seeking with max_bytes=5 starts right after '\n' (at 'l' in "last\n").
        let (aligned, truncated) = read_log_tail(&log, 5).expect("aligned tail should succeed");
        assert!(truncated);
        assert!(
            aligned.ends_with("last\n"),
            "expected complete line-aligned record to be kept, got: {aligned:?}"
        );

        // Seeking with max_bytes=4 starts mid-record (at 'a' in "last\n").
        let (unaligned, truncated) = read_log_tail(&log, 4).expect("unaligned tail should succeed");
        assert!(truncated);
        assert!(
            !unaligned.contains("ast\n"),
            "expected partial first record to be skipped, got: {unaligned:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_log_tail_propagates_non_not_found_errors() {
        let dir = unique_temp_dir("err");
        // On Windows and Unix, opening/reading a directory as a file fails with a real I/O error
        // (not ErrorKind::NotFound) — or on Unix metadata succeeds and read_to_end returns EISDIR.
        let err = read_log_tail(&dir, 64);
        assert!(
            err.is_err(),
            "expected directory read to return Err, got: {err:?}"
        );
        assert!(build_clipboard_payload(sample_info(), &dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_log_tail_bounds_read_to_max_bytes() {
        let dir = unique_temp_dir("bounded");
        let log = dir.join("bounded.log");
        let content = "abcdef\n".repeat(100); // 700 bytes
        fs::write(&log, &content).expect("write bounded log");

        let max_bytes = 32;
        let (text, truncated) =
            read_log_tail(&log, max_bytes).expect("bounded read should succeed");
        assert!(truncated);
        let body = text
            .split_once('\n')
            .map_or(text.as_str(), |(_, rest)| rest);
        assert!(
            body.len() <= max_bytes,
            "body length {} exceeded max_bytes {max_bytes}",
            body.len()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_logs_rejects_null_owner_hwnd() {
        let dir = unique_temp_dir("hwnd");
        let log = dir.join("small.log");
        fs::write(&log, "hello\n").expect("write small log");

        let res = copy_logs_to_clipboard(&log, 0);
        assert!(res.is_err(), "expected null owner hwnd to fail safely");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn titlebar_height_matches_build_mode() {
        assert_eq!(titlebar_height(), if IS_DEV_BUILD { 48.0 } else { 32.0 });
    }

    #[test]
    fn drag_ghost_top_offsets_only_in_dev_builds() {
        if IS_DEV_BUILD {
            assert!((drag_ghost_top(120.0, 20.0) - 52.0).abs() < f64::EPSILON);
            assert!((drag_ghost_top(120.0, 22.0) - 50.0).abs() < f64::EPSILON);
            assert!((drag_ghost_top(40.0, 20.0) - 0.0).abs() < f64::EPSILON);
        } else {
            assert!((drag_ghost_top(120.0, 20.0) - 100.0).abs() < f64::EPSILON);
            assert!((drag_ghost_top(120.0, 22.0) - 98.0).abs() < f64::EPSILON);
            assert!((drag_ghost_top(10.0, 20.0) - 0.0).abs() < f64::EPSILON);
        }
        assert!((drag_ghost_top_for_mode(100.0, 20.0, false) - 80.0).abs() < f64::EPSILON);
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
