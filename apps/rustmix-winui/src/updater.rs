//! GitHub Releases autoupdater for `RustMix`.
//!
//! Features:
//! - Release channel matching (`stable`, `beta`, `development`) aligned with branches
//! - Strict `SemVer` 2.0.0 parsing and prerelease precedence comparison
//! - SHA-256 verification against the release's `RustMix-Setup.exe.sha256` asset
//! - Explicit user-consent design: this module never installs without the caller invoking
//!   [`launch_installer_and_restart`] after user confirmation
//! - Visible NSIS progress install (`/UPDATE`), config preservation, restart, and rollback note on failure

use std::cmp::Ordering;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/Nynele/RustMix/releases?per_page=20";
pub const SETUP_ASSET_NAME: &str = "RustMix-Setup.exe";
pub const SHA256_ASSET_NAME: &str = "RustMix-Setup.exe.sha256";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Errors returned during update discovery, verification, or installation.
#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("invalid SemVer version: {0}")]
    InvalidVersion(String),
    #[error("failed to fetch GitHub releases: {0}")]
    Network(String),
    #[error("failed to parse GitHub releases JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("release {0} is missing required asset '{1}'")]
    MissingAsset(String, String),
    #[error("invalid SHA-256 checksum file format")]
    InvalidChecksumFile,
    #[error("SHA-256 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("installer launch failed: {0}")]
    Install(String),
}

/// Update channel matching the repository branch model (`main`, `beta`, `development`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
    Development,
}

impl UpdateChannel {
    pub const ALL: [Self; 3] = [Self::Stable, Self::Beta, Self::Development];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Beta => "Beta",
            Self::Development => "Development",
        }
    }

    pub const fn branch_name(self) -> &'static str {
        match self {
            Self::Stable => "main",
            Self::Beta => "beta",
            Self::Development => "development",
        }
    }

    /// Returns whether a parsed release is eligible on this channel.
    pub fn allows(self, version: &SemVer, is_prerelease: bool) -> bool {
        let pre = version.pre.as_deref().unwrap_or("");
        match self {
            Self::Stable => !is_prerelease && version.pre.is_none(),
            Self::Beta => {
                (!is_prerelease && version.pre.is_none())
                    || pre.to_ascii_lowercase().contains("beta")
            }
            Self::Development => true,
        }
    }
}

impl fmt::Display for UpdateChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Minimal zero-dependency `SemVer` 2.0.0 version supporting prerelease precedence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    /// Parses a version string such as `"0.1.0"`, `"v0.2.0-beta.1"`, or `"v1.0.0+build.5"`.
    pub fn parse(raw: &str) -> Result<Self, UpdateError> {
        let trimmed = raw
            .trim()
            .strip_prefix('v')
            .or_else(|| raw.trim().strip_prefix('V'))
            .unwrap_or_else(|| raw.trim());
        let no_build = trimmed.split('+').next().unwrap_or(trimmed);
        let (core, pre) = match no_build.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p.to_owned())),
            Some((c, _)) => return Err(UpdateError::InvalidVersion(c.to_owned())),
            None => (no_build, None),
        };
        let mut parts = core.split('.');
        let major = parts
            .next()
            .ok_or_else(|| UpdateError::InvalidVersion(raw.to_owned()))?
            .parse::<u64>()
            .map_err(|_| UpdateError::InvalidVersion(raw.to_owned()))?;
        let minor = parts
            .next()
            .ok_or_else(|| UpdateError::InvalidVersion(raw.to_owned()))?
            .parse::<u64>()
            .map_err(|_| UpdateError::InvalidVersion(raw.to_owned()))?;
        let patch = parts
            .next()
            .ok_or_else(|| UpdateError::InvalidVersion(raw.to_owned()))?
            .parse::<u64>()
            .map_err(|_| UpdateError::InvalidVersion(raw.to_owned()))?;
        if parts.next().is_some() {
            return Err(UpdateError::InvalidVersion(raw.to_owned()));
        }
        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.pre {
            Some(pre) => write!(f, "{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| compare_prerelease(self.pre.as_deref(), other.pre.as_deref()))
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(pa), Some(pb)) => {
            let mut ia = pa.split('.');
            let mut ib = pb.split('.');
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(sa), Some(sb)) => {
                        let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                            (Ok(na), Ok(nb)) => na.cmp(&nb),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => sa.cmp(sb),
                        };
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                }
            }
        }
    }
}

/// Subset of the GitHub Releases API object.
#[derive(Clone, Debug, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<GitHubAsset>,
}

/// Subset of a GitHub release asset object.
#[derive(Clone, Debug, Deserialize)]
pub struct GitHubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

/// Verified update candidate ready for user consent.
#[derive(Clone, Debug)]
pub struct AvailableUpdate {
    pub version: SemVer,
    pub tag: String,
    pub tag_name: String,
    pub title: String,
    pub notes_summary: String,
    pub notes_full: String,
    pub release_url: String,
    pub setup_url: String,
    pub setup_size: u64,
    pub sha256_url: String,
}

/// Selects the highest eligible release strictly newer than `current_version`.
pub fn select_update(
    releases: &[GitHubRelease],
    current_version: &SemVer,
    channel: UpdateChannel,
) -> Option<AvailableUpdate> {
    let mut best: Option<AvailableUpdate> = None;

    for release in releases {
        if release.draft {
            continue;
        }
        let Ok(version) = SemVer::parse(&release.tag_name) else {
            continue;
        };
        if !channel.allows(&version, release.prerelease) || version <= *current_version {
            continue;
        }
        let Some(setup) = release.assets.iter().find(|a| a.name == SETUP_ASSET_NAME) else {
            continue;
        };
        let Some(sha) = release.assets.iter().find(|a| a.name == SHA256_ASSET_NAME) else {
            continue;
        };
        let is_newer = best.as_ref().is_none_or(|cur| version > cur.version);
        if is_newer {
            let summary = release
                .body
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(4)
                .collect::<Vec<_>>()
                .join("\n");
            best = Some(AvailableUpdate {
                version,
                tag: release.tag_name.clone(),
                tag_name: release.tag_name.clone(),
                title: if release.name.trim().is_empty() {
                    release.tag_name.clone()
                } else {
                    release.name.clone()
                },
                notes_summary: summary,
                notes_full: release.body.trim().to_owned(),
                release_url: release.html_url.clone(),
                setup_url: setup.browser_download_url.clone(),
                setup_size: setup.size,
                sha256_url: sha.browser_download_url.clone(),
            });
        }
    }

    best
}

/// Extracts and validates a 64-character lowercase SHA-256 hex digest from a checksum file.
pub fn parse_sha256_file(contents: &str) -> Result<String, UpdateError> {
    let token = contents
        .split_whitespace()
        .next()
        .ok_or(UpdateError::InvalidChecksumFile)?;
    if token.len() != 64 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(UpdateError::InvalidChecksumFile);
    }
    Ok(token.to_ascii_lowercase())
}

/// Compares expected and actual SHA-256 hex digests case-insensitively.
pub fn verify_sha256(expected: &str, actual: &str) -> Result<(), UpdateError> {
    let exp = expected.trim().to_ascii_lowercase();
    let act = actual.trim().to_ascii_lowercase();
    if exp.len() != 64 || !exp.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(UpdateError::InvalidChecksumFile);
    }
    if exp != act {
        return Err(UpdateError::ChecksumMismatch {
            expected: exp,
            actual: act,
        });
    }
    Ok(())
}

/// Human-readable rollback guidance shown when an update check, verification, or install fails.
pub fn rollback_note(release_url: &str) -> String {
    format!(
        "Your current RustMix installation and %APPDATA%\\RustMix\\winui_config.json configuration were preserved. If the update did not complete, download and reinstall a previous release manually from: {release_url}"
    )
}

#[cfg(target_os = "windows")]
fn hidden_command(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(target_os = "windows"))]
fn hidden_command(program: &str) -> Command {
    Command::new(program)
}

/// Queries GitHub Releases for `Nynele/RustMix` using OS-native TLS (`curl.exe`).
pub fn fetch_releases() -> Result<Vec<GitHubRelease>, UpdateError> {
    let output = hidden_command("curl.exe")
        .args([
            "-fsSL",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: RustMix-Updater",
            RELEASES_API_URL,
        ])
        .output()
        .map_err(|e| UpdateError::Network(format!("failed to invoke curl.exe: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(UpdateError::Network(stderr.trim().to_owned()));
    }
    let releases = serde_json::from_slice::<Vec<GitHubRelease>>(&output.stdout)?;
    Ok(releases)
}

/// Checks for an available update on the given channel.
pub fn check_for_update(
    current_version: &str,
    channel: UpdateChannel,
) -> Result<Option<AvailableUpdate>, UpdateError> {
    let current = SemVer::parse(current_version)?;
    let releases = fetch_releases()?;
    Ok(select_update(&releases, &current, channel))
}

const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &["github.com", "objects.githubusercontent.com"];

/// Ensures updater downloads use HTTPS and only point at GitHub release hosts.
fn validate_download_url(url: &str) -> Result<(), UpdateError> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| UpdateError::Network(format!("refusing non-HTTPS update URL: {url}")))?;
    let host_port = rest.split('/').next().unwrap_or("");
    if host_port.is_empty() || host_port.contains('@') {
        return Err(UpdateError::Network(format!(
            "invalid update download URL host: {url}"
        )));
    }
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if !ALLOWED_DOWNLOAD_HOSTS.contains(&host.as_str()) {
        return Err(UpdateError::Network(format!(
            "refusing untrusted update download host '{host}'"
        )));
    }
    Ok(())
}

/// Validates a release tag before joining it into a local directory path.
fn sanitize_release_tag(tag: &str) -> Result<&str, UpdateError> {
    if tag.is_empty()
        || tag.contains("..")
        || tag.contains('/')
        || tag.contains('\\')
        || tag.contains(':')
        || !tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
    {
        return Err(UpdateError::Install(format!(
            "refusing unsafe release tag '{tag}'"
        )));
    }
    Ok(tag)
}

fn download_file(url: &str, dest: &Path) -> Result<(), UpdateError> {
    validate_download_url(url)?;
    let dest_str = dest
        .to_str()
        .ok_or_else(|| UpdateError::Install("invalid update destination path".to_owned()))?;
    let output = hidden_command("curl.exe")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "180",
            "-H",
            "User-Agent: RustMix-Updater",
            "-o",
            dest_str,
            url,
        ])
        .output()
        .map_err(|e| UpdateError::Network(format!("failed to download asset: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(UpdateError::Network(stderr.trim().to_owned()));
    }
    Ok(())
}

fn compute_sha256_windows(path: &Path) -> Result<String, UpdateError> {
    let escaped = path.to_string_lossy().replace('\'', "''");
    let script = format!("(Get-FileHash -LiteralPath '{escaped}' -Algorithm SHA256).Hash");
    let output = hidden_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .map_err(|e| UpdateError::Install(format!("failed to compute SHA-256: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(UpdateError::Install(format!(
            "Get-FileHash failed: {}",
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim()
        .to_ascii_lowercase())
}

pub fn updates_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("RustMix").join("updates")
}

/// Downloads `RustMix-Setup.exe` and `RustMix-Setup.exe.sha256`, verifies the SHA-256 digest,
/// and returns `(installer_path, trusted_expected_sha256)` so the caller never needs to re-read
/// the checksum file from a user-writable directory.
///
/// Deletes the downloaded installer immediately if checksum verification fails.
pub fn download_and_verify(
    update: &AvailableUpdate,
    base_dir: &Path,
) -> Result<(PathBuf, String), UpdateError> {
    let safe_tag = sanitize_release_tag(&update.tag_name)?;
    let dir = base_dir.join(safe_tag);
    fs::create_dir_all(&dir)?;

    let sha_path = dir.join(SHA256_ASSET_NAME);
    let setup_path = dir.join(SETUP_ASSET_NAME);

    download_file(&update.sha256_url, &sha_path)?;
    let expected = parse_sha256_file(&fs::read_to_string(&sha_path)?)?;

    download_file(&update.setup_url, &setup_path)?;
    let actual = compute_sha256_windows(&setup_path)?;

    if let Err(err) = verify_sha256(&expected, &actual) {
        let _ = fs::remove_file(&setup_path);
        return Err(err);
    }

    Ok((setup_path, expected))
}

/// Convenience wrapper around [`launch_installer_and_restart`] using the current executable path.
pub fn launch_silent_installer(
    installer_path: &Path,
    expected_sha256: &str,
) -> Result<(), UpdateError> {
    let app_exe = std::env::current_exe()?;
    launch_installer_and_restart(
        installer_path,
        expected_sha256,
        &app_exe,
        "https://github.com/Nynele/RustMix/releases",
    )
}

/// Launches the verified NSIS installer with visible progress (`/UPDATE`) via an inline
/// PowerShell script anchored to the trusted in-memory `expected_sha256` digest.
///
/// Caller MUST flush configuration to disk and exit `RustMix` right after this returns `Ok(())`.
pub fn launch_installer_and_restart(
    installer_path: &Path,
    expected_sha256: &str,
    app_exe: &Path,
    release_url: &str,
) -> Result<(), UpdateError> {
    let dir = installer_path
        .parent()
        .ok_or_else(|| UpdateError::Install("invalid installer path".to_owned()))?;
    let log_path = dir.join("update.log");
    let trusted_sha = parse_sha256_file(expected_sha256)?;

    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let esc_url = release_url.replace('\'', "''");

    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$installer = '{installer}'
$expectedSha = '{expected_sha}'
$appExe = '{app_exe}'
$logFile = '{log_file}'
$releaseUrl = '{release_url}'

"Starting verified install: $installer /UPDATE" | Out-File -FilePath $logFile -Append -Encoding utf8
$lock = $null
try {{
    # Hold a read-share lock across verification and launch so no same-user process
    # can swap the installer bytes between the SHA-256 check and elevated execution.
    $lock = [System.IO.File]::Open($installer, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {{
        $actualSha = ([System.BitConverter]::ToString($sha.ComputeHash($lock)) -replace '-', '').ToLowerInvariant()
    }} finally {{
        $sha.Dispose()
    }}
    if ($actualSha -ne $expectedSha) {{
        throw "Installer SHA-256 mismatch right before launch (expected $expectedSha, got $actualSha)"
    }}
    $proc = Start-Process -FilePath $installer -ArgumentList '/UPDATE' -Wait -PassThru -Verb RunAs
    $code = $proc.ExitCode
    "Installer exited with code $code" | Out-File -FilePath $logFile -Append -Encoding utf8
    if ($code -eq 0) {{
        if (Test-Path -LiteralPath $appExe) {{
            Start-Process -FilePath $appExe -WorkingDirectory (Split-Path -Parent $appExe)
        }}
    }} else {{
        Add-Type -AssemblyName PresentationFramework -ErrorAction SilentlyContinue
        $msg = "RustMix update failed (installer exit code $code).`n`nYour config at %APPDATA%\RustMix\winui_config.json was preserved.`nDownload or roll back manually from:`n$releaseUrl`n`nLog: $logFile"
        [System.Windows.MessageBox]::Show($msg, 'RustMix Update Failed', 'OK', 'Warning') | Out-Null
    }}
}} catch {{
    "Update error: $($_.Exception.Message)" | Out-File -FilePath $logFile -Append -Encoding utf8
    Add-Type -AssemblyName PresentationFramework -ErrorAction SilentlyContinue
    $msg = "RustMix update could not start: $($_.Exception.Message)`n`nYour config at %APPDATA%\RustMix\winui_config.json was preserved.`nDownload or roll back manually from:`n$releaseUrl"
    [System.Windows.MessageBox]::Show($msg, 'RustMix Update Failed', 'OK', 'Warning') | Out-Null
}} finally {{
    if ($null -ne $lock) {{ $lock.Dispose() }}
}}
"#,
        installer = esc(installer_path),
        expected_sha = trusted_sha,
        app_exe = esc(app_exe),
        log_file = esc(&log_path),
        release_url = esc_url,
    );

    hidden_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .spawn()
        .map_err(|e| UpdateError::Install(format!("failed to spawn update helper: {e}")))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_release(tag: &str, prerelease: bool, draft: bool, has_sha: bool) -> GitHubRelease {
        let mut assets = vec![GitHubAsset {
            name: SETUP_ASSET_NAME.to_owned(),
            browser_download_url: format!("https://example.invalid/{tag}/RustMix-Setup.exe"),
            size: 40_000_000,
        }];
        if has_sha {
            assets.push(GitHubAsset {
                name: SHA256_ASSET_NAME.to_owned(),
                browser_download_url: format!(
                    "https://example.invalid/{tag}/RustMix-Setup.exe.sha256"
                ),
                size: 84,
            });
        }
        GitHubRelease {
            tag_name: tag.to_owned(),
            name: format!("RustMix {tag}"),
            body: "Line one\n\nLine two\nLine three\nLine four\nLine five".to_owned(),
            html_url: format!("https://github.com/Nynele/RustMix/releases/tag/{tag}"),
            draft,
            prerelease,
            assets,
        }
    }

    #[test]
    fn semver_ordering_handles_prerelease_precedence() {
        let alpha = SemVer::parse("v0.2.0-alpha.1").unwrap();
        let beta1 = SemVer::parse("v0.2.0-beta.1").unwrap();
        let beta2 = SemVer::parse("v0.2.0-beta.2").unwrap();
        let beta10 = SemVer::parse("v0.2.0-beta.10").unwrap();
        let stable = SemVer::parse("v0.2.0").unwrap();
        let patch = SemVer::parse("0.2.1+build.42").unwrap();

        assert!(alpha < beta1);
        assert!(beta1 < beta2);
        assert!(beta2 < beta10);
        assert!(beta10 < stable);
        assert!(stable < patch);
    }

    #[test]
    fn channel_selection_respects_stable_beta_and_dev() {
        let current = SemVer::parse("0.1.0").unwrap();
        let releases = vec![
            mk_release("v0.1.0", false, false, true),
            mk_release("v0.1.1", false, true, true), // draft — ignored
            mk_release("v0.2.0-beta.1", true, false, true),
            mk_release("v0.3.0-dev.4", true, false, true),
            mk_release("v0.4.0", false, false, false), // missing .sha256 — ignored
        ];

        assert!(select_update(&releases, &current, UpdateChannel::Stable).is_none());

        let beta = select_update(&releases, &current, UpdateChannel::Beta).unwrap();
        assert_eq!(beta.tag_name, "v0.2.0-beta.1");

        let dev = select_update(&releases, &current, UpdateChannel::Development).unwrap();
        assert_eq!(dev.tag_name, "v0.3.0-dev.4");
    }

    #[test]
    fn sha256_parsing_and_verification() {
        let valid = "fa55f595a7b460c79329271c4d417710db6e6b39030be89a1004084675d406ba";
        let file = format!("{}  RustMix-Setup.exe\n", valid.to_ascii_uppercase());
        let parsed = parse_sha256_file(&file).unwrap();
        assert_eq!(parsed, valid);
        assert!(verify_sha256(&parsed, valid).is_ok());
        assert!(verify_sha256(&parsed, &"0".repeat(64)).is_err());
        assert!(parse_sha256_file("not-a-hash").is_err());
    }

    #[test]
    fn validates_download_urls_and_release_tags() {
        assert!(validate_download_url("https://github.com/Nynele/RustMix/releases/download/v0.2.0-beta.2/RustMix-Setup.exe").is_ok());
        assert!(
            validate_download_url("https://objects.githubusercontent.com/abc/setup.exe").is_ok()
        );
        assert!(validate_download_url("http://github.com/Nynele/RustMix/setup.exe").is_err());
        assert!(validate_download_url("file:///C:/Windows/System32/cmd.exe").is_err());
        assert!(validate_download_url("https://evil.example/RustMix-Setup.exe").is_err());
        assert!(validate_download_url("https://github.com@evil.example/setup.exe").is_err());

        assert!(sanitize_release_tag("v0.2.0-beta.2").is_ok());
        assert!(sanitize_release_tag("v0.2.1+build.42").is_ok());
        assert!(sanitize_release_tag("").is_err());
        assert!(sanitize_release_tag("v0.3.0-..\\..\\evil").is_err());
        assert!(sanitize_release_tag("v0.3.0/evil").is_err());
        assert!(sanitize_release_tag("C:\\evil").is_err());
    }
}
