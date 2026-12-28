//! Device Manager state, history tracking, exclusions, and auto-switch priority resolution (RMX-19).
//!
//! 100% original RustMix logic; tracks every physical playback/capture endpoint ever observed
//! (including disconnected historical devices), permanently auto-excludes virtual `RustMix - *`
//! endpoints to prevent audio feedback loops, supports user-blocked devices, drag-to-reorder
//! per-channel priority lists, and automatic fallback switching.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_DM_REVISION: AtomicU64 = AtomicU64::new(0);

use rustmix_core::ChannelId;
use serde::{Deserialize, Serialize};

/// Windows-style physical connector classification for an audio endpoint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceConnector {
    Bluetooth,
    Usb,
    HdmiDisplay,
    Headphones,
    Headset,
    Microphone,
    Webcam,
    Speakers,
    Optical,
    #[default]
    Generic,
}

impl DeviceConnector {
    /// Segoe Fluent Icons glyph matching Windows 11 Sound settings.
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Bluetooth => "\u{E702}",
            Self::Usb => "\u{ECF0}",
            Self::HdmiDisplay => "\u{E7F4}",
            Self::Headphones => "\u{E7F6}",
            Self::Headset => "\u{E95B}",
            Self::Microphone => "\u{E720}",
            Self::Webcam => "\u{E714}",
            Self::Speakers | Self::Generic => "\u{E7F5}",
            Self::Optical => "\u{E950}",
        }
    }

    /// Short localized label describing the connector type.
    pub const fn label(self, es: bool) -> &'static str {
        match self {
            Self::Bluetooth => "Bluetooth",
            Self::Usb => "USB",
            Self::HdmiDisplay => "HDMI / DP",
            Self::Headphones => {
                if es {
                    "Auriculares"
                } else {
                    "Headphones"
                }
            }
            Self::Headset => {
                if es {
                    "Auricular c/ mic."
                } else {
                    "Headset"
                }
            }
            Self::Microphone => {
                if es {
                    "Micrófono"
                } else {
                    "Microphone"
                }
            }
            Self::Webcam => {
                if es {
                    "Cámara"
                } else {
                    "Camera"
                }
            }
            Self::Speakers => {
                if es {
                    "Altavoces"
                } else {
                    "Speakers"
                }
            }
            Self::Optical => {
                if es {
                    "Digital / Óptico"
                } else {
                    "Digital / Optical"
                }
            }
            Self::Generic => "Audio",
        }
    }
}

/// Generically infer an endpoint's physical connector from Windows bus/interface metadata
/// and standard endpoint naming patterns (never hardcoding device brands).
pub fn infer_connector(name: &str, bus_hint: Option<&str>, is_capture: bool) -> DeviceConnector {
    let lower_name = name.to_ascii_lowercase();
    let lower_bus = bus_hint.unwrap_or("").to_ascii_lowercase();
    let combined = format!("{lower_name} {lower_bus}");

    if combined.contains("bthenum")
        || combined.contains("bthhfenum")
        || combined.contains("bthle")
        || combined.contains("bluetooth")
        || combined.contains("a2dp")
        || combined.contains("hands-free")
        || combined.contains("avrcp")
        || lower_name.contains("buds")
        || lower_name.contains("airpods")
        || (lower_name.contains("wireless") && !lower_bus.contains("usb"))
    {
        return DeviceConnector::Bluetooth;
    }
    if lower_name.contains("webcam")
        || lower_name.contains("camera")
        || lower_name.contains("iriun")
        || lower_name.contains("camo")
        || lower_name.contains("obs virtual")
    {
        return DeviceConnector::Webcam;
    }
    if combined.contains("s/pdif")
        || combined.contains("spdif")
        || combined.contains("optical")
        || combined.contains("toslink")
        || lower_name.contains("digital output")
        || lower_name.contains("digital audio")
    {
        return DeviceConnector::Optical;
    }
    if combined.contains("nvidia high definition")
        || combined.contains("amd high definition")
        || combined.contains("intel(r) display")
        || combined.contains("display audio")
        || combined.contains("hdmi")
        || combined.contains("displayport")
    {
        return DeviceConnector::HdmiDisplay;
    }
    if lower_bus.contains("usb") || lower_name.contains("usb") || lower_bus.contains("uac") {
        return DeviceConnector::Usb;
    }
    if lower_name.contains("headset") {
        return DeviceConnector::Headset;
    }
    if lower_name.contains("headphone")
        || lower_name.contains("auricular")
        || lower_name.contains("earphone")
        || lower_name.contains("earbud")
    {
        return DeviceConnector::Headphones;
    }
    if is_capture
        || lower_name.contains("microphone")
        || lower_name.contains("micrófono")
        || lower_name.contains("line in")
    {
        return DeviceConnector::Microphone;
    }
    if lower_name.contains("speaker")
        || lower_name.contains("altavoz")
        || lower_name.contains("realtek")
    {
        return DeviceConnector::Speakers;
    }
    DeviceConnector::Generic
}

/// A physical audio endpoint remembered across sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHistoryEntry {
    pub name: String,
    pub is_capture: bool,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub connector: DeviceConnector,
}

/// Persisted Device Manager configuration & device history.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceManagerState {
    #[serde(default = "default_true")]
    pub auto_switch_fallback: bool,
    #[serde(default)]
    pub use_same_output_device: bool,
    #[serde(default)]
    pub only_connected_devices: bool,
    /// User-excluded device names (matched case-insensitively).
    #[serde(default)]
    pub excluded_devices: Vec<String>,
    /// All physical playback devices ever seen (connected + disconnected).
    #[serde(default)]
    pub playback_history: Vec<DeviceHistoryEntry>,
    /// All physical capture devices ever seen (connected + disconnected).
    #[serde(default)]
    pub capture_history: Vec<DeviceHistoryEntry>,
    /// Ordered priority list (highest priority first) per channel.
    #[serde(default)]
    pub channel_priority: HashMap<ChannelId, Vec<String>>,
    /// Monotonic save revision used to prevent a stale dedicated file from overriding a newer
    /// embedded copy after a failed dedicated write.
    #[serde(default)]
    pub revision: u64,
}

const fn default_true() -> bool {
    true
}

impl Default for DeviceManagerState {
    fn default() -> Self {
        Self {
            auto_switch_fallback: true,
            use_same_output_device: false,
            only_connected_devices: false,
            excluded_devices: Vec::new(),
            playback_history: Vec::new(),
            capture_history: Vec::new(),
            channel_priority: HashMap::new(),
            revision: 0,
        }
    }
}

/// Permanently auto-excluded virtual endpoints so RustMix never loops into itself.
pub fn is_virtual_rustmix_device(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("rustmix - ") || lower.starts_with("rustmix ")
}

impl DeviceManagerState {
    /// Stable per-user path outside the installation directory (`%APPDATA%\RustMix\device_manager.json`,
    /// falling back to `%LOCALAPPDATA%\RustMix\device_manager.json` — never the exe/install dir).
    pub fn stable_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("LOCALAPPDATA"))
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map_or_else(std::env::temp_dir, PathBuf::from);
        base.join("RustMix").join("device_manager.json")
    }

    /// Legacy candidate paths checked during automatic migration on update/restart.
    pub fn legacy_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let p = PathBuf::from(local)
                .join("RustMix")
                .join("device_manager.json");
            if p != Self::stable_path() {
                paths.push(p);
            }
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let p = dir.join("device_manager.json");
            if p != Self::stable_path() && !paths.contains(&p) {
                paths.push(p);
            }
        }
        paths
    }

    /// Returns the next monotonic persistence revision and advances the process counter.
    pub fn next_revision() -> u64 {
        NEXT_DM_REVISION.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn observe_revision(rev: u64) {
        NEXT_DM_REVISION.fetch_max(rev, Ordering::AcqRel);
    }

    /// Returns `true` when no history, exclusions, or priority lists have been recorded yet.
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.excluded_devices.is_empty()
            && self.playback_history.is_empty()
            && self.capture_history.is_empty()
            && self.channel_priority.is_empty()
    }

    /// Atomically write Device Manager state (`tmp` + `sync_all` + `rename`) so crashes or
    /// installer `taskkill /F` can never truncate or wipe user preferences.
    ///
    /// On any failure (write, sync, or rename), removes the temporary file and returns the error
    /// without touching the existing destination file.
    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        let write_result = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, path)?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        Self::observe_revision(self.revision);
        Ok(())
    }

    /// Save to the stable per-user path outside the installation directory.
    pub fn save_stable(&self) -> std::io::Result<()> {
        self.save_to_path(&Self::stable_path())
    }

    /// Load from `primary`, migrating from `legacy_files` or `embedded_fallback` when missing
    /// or unreadable.
    ///
    /// - Toggle-only states (empty device lists) are preserved in all paths.
    /// - If `embedded_fallback` carries a strictly newer `revision` than `primary` (e.g. a prior
    ///   dedicated write failed while the embedded save succeeded), the newer embedded state wins
    ///   and is re-persisted to `primary`.
    /// - Once `primary` parses cleanly, legacy files never retake ownership.
    pub fn load_with_migration(
        primary: &Path,
        legacy_files: &[PathBuf],
        embedded_fallback: Option<&Self>,
    ) -> Self {
        let primary_state = fs::read_to_string(primary)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok());

        if let Some(primary_parsed) = primary_state {
            if let Some(embedded) = embedded_fallback
                && embedded.revision > primary_parsed.revision
            {
                Self::observe_revision(embedded.revision);
                let _ = embedded.save_to_path(primary);
                return embedded.clone();
            }
            Self::observe_revision(primary_parsed.revision);
            return primary_parsed;
        }

        for legacy in legacy_files {
            if let Ok(raw) = fs::read_to_string(legacy)
                && let Ok(parsed) = serde_json::from_str::<Self>(&raw)
            {
                Self::observe_revision(parsed.revision);
                let _ = parsed.save_to_path(primary);
                return parsed;
            }
        }
        if let Some(embedded) = embedded_fallback {
            Self::observe_revision(embedded.revision);
            let _ = embedded.save_to_path(primary);
            return embedded.clone();
        }
        Self::default()
    }

    /// Returns `true` if a device is permanently auto-excluded or blocked by the user.
    pub fn is_excluded(&self, name: &str) -> bool {
        if is_virtual_rustmix_device(name) {
            return true;
        }
        let needle = name.trim().to_ascii_lowercase();
        self.excluded_devices
            .iter()
            .any(|e| e.trim().to_ascii_lowercase() == needle)
    }

    /// Block a physical device so auto-switch never selects it and it moves to Excluded devices.
    pub fn exclude_device(&mut self, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() || is_virtual_rustmix_device(trimmed) {
            return;
        }
        if !self.is_excluded(trimmed) {
            self.excluded_devices.push(trimmed.to_owned());
        }
    }

    /// Restore a previously excluded device back into active priority candidacy.
    pub fn restore_device(&mut self, name: &str) {
        let needle = name.trim().to_ascii_lowercase();
        self.excluded_devices
            .retain(|e| e.trim().to_ascii_lowercase() != needle);
    }

    /// Update connected/disconnected status for all historical devices and append any
    /// newly discovered real physical devices to history and channel priority lists.
    pub fn sync_connected_devices(&mut self, playback: &[String], capture: &[String]) {
        self.sync_connected_devices_partial(Some(playback), Some(capture));
    }

    /// Update only the endpoint flow(s) that refreshed cleanly so a failed capture
    /// or playback enumeration never overwrites history with stale data.
    pub fn sync_connected_devices_partial(
        &mut self,
        playback: Option<&[String]>,
        capture: Option<&[String]>,
    ) {
        if let Some(pb) = playback {
            sync_history_vec(&mut self.playback_history, pb, false);
            let playback_channels = [
                ChannelId::Master,
                ChannelId::Game,
                ChannelId::Chat,
                ChannelId::Media,
                ChannelId::Aux,
            ];
            for ch in playback_channels {
                let list = self.channel_priority.entry(ch).or_default();
                append_missing_unique(list, &self.playback_history);
            }
        }

        if let Some(cap) = capture {
            sync_history_vec(&mut self.capture_history, cap, true);
            let mic_list = self.channel_priority.entry(ChannelId::Mic).or_default();
            append_missing_unique(mic_list, &self.capture_history);
        }
    }

    /// Merge all Windows endpoints across every state (`ACTIVE`, `UNPLUGGED`, `NOTPRESENT`,
    /// `DISABLED`) so historical disconnected Bluetooth/USB devices appear automatically.
    pub fn merge_all_endpoints(&mut self, playback: &[(String, bool)], capture: &[(String, bool)]) {
        let pb_bus: Vec<(String, bool, String)> = playback
            .iter()
            .map(|(n, c)| (n.clone(), *c, String::new()))
            .collect();
        let cap_bus: Vec<(String, bool, String)> = capture
            .iter()
            .map(|(n, c)| (n.clone(), *c, String::new()))
            .collect();
        self.merge_all_endpoints_with_bus(&pb_bus, &cap_bus);
    }

    /// Merge all Windows endpoints along with their bus/interface hint so connector icons
    /// reflect real Windows metadata (`BTHENUM`, `USB`, `HDMI`, etc.) even after disconnect.
    pub fn merge_all_endpoints_with_bus(
        &mut self,
        playback: &[(String, bool, String)],
        capture: &[(String, bool, String)],
    ) {
        self.merge_endpoints_with_bus_partial(Some(playback), Some(capture));
    }

    /// Merge only the endpoint flow(s) that enumerated cleanly so a failed capture
    /// or playback enumeration never touches the other flow's history or connectors.
    pub fn merge_endpoints_with_bus_partial(
        &mut self,
        playback: Option<&[(String, bool, String)]>,
        capture: Option<&[(String, bool, String)]>,
    ) {
        if let Some(pb) = playback {
            let dedup_pb = dedup_endpoint_batch(pb);
            for (name, connected, bus_hint) in &dedup_pb {
                merge_history_entry(
                    &mut self.playback_history,
                    name,
                    false,
                    *connected,
                    bus_hint,
                );
            }
            let playback_channels = [
                ChannelId::Master,
                ChannelId::Game,
                ChannelId::Chat,
                ChannelId::Media,
                ChannelId::Aux,
            ];
            for ch in playback_channels {
                let list = self.channel_priority.entry(ch).or_default();
                append_missing_unique(list, &self.playback_history);
            }
        }
        if let Some(cap) = capture {
            let dedup_cap = dedup_endpoint_batch(cap);
            for (name, connected, bus_hint) in &dedup_cap {
                merge_history_entry(&mut self.capture_history, name, true, *connected, bus_hint);
            }
            let mic_list = self.channel_priority.entry(ChannelId::Mic).or_default();
            append_missing_unique(mic_list, &self.capture_history);
        }
    }

    /// Return the ordered priority entries for a channel, optionally hiding disconnected ones.
    pub fn priority_entries_for(&self, channel: ChannelId) -> Vec<DeviceHistoryEntry> {
        let history = if channel == ChannelId::Mic {
            &self.capture_history
        } else {
            &self.playback_history
        };
        let ordered = self.channel_priority.get(&channel);
        let mut out = Vec::new();
        if let Some(names) = ordered {
            for name in names {
                if self.is_excluded(name) {
                    continue;
                }
                let existing = history.iter().find(|h| h.name.eq_ignore_ascii_case(name));
                let connected = existing.is_some_and(|h| h.connected);
                let connector = existing
                    .map(|h| h.connector)
                    .filter(|c| *c != DeviceConnector::Generic)
                    .unwrap_or_else(|| infer_connector(name, None, channel == ChannelId::Mic));
                if self.only_connected_devices && !connected {
                    continue;
                }
                out.push(DeviceHistoryEntry {
                    name: name.clone(),
                    is_capture: channel == ChannelId::Mic,
                    connected,
                    connector,
                });
            }
        }
        // Include any historical non-excluded device not yet present in `channel_priority`.
        for entry in history {
            if self.is_excluded(&entry.name) {
                continue;
            }
            if self.only_connected_devices && !entry.connected {
                continue;
            }
            if !out.iter().any(|e| e.name.eq_ignore_ascii_case(&entry.name)) {
                out.push(entry.clone());
            }
        }
        out
    }

    /// Reorder a device within a channel's priority list (`from` -> `to`, clamped cleanly).
    pub fn move_priority(&mut self, channel: ChannelId, from_name: &str, to_index: usize) {
        let list = self.channel_priority.entry(channel).or_default();
        let Some(from_idx) = list.iter().position(|n| n.eq_ignore_ascii_case(from_name)) else {
            return;
        };
        if list.is_empty() {
            return;
        }
        let target = to_index.min(list.len().saturating_sub(1));
        if from_idx == target {
            return;
        }
        let item = list.remove(from_idx);
        list.insert(target, item);
    }

    /// Reorder `from_name` relative to `target_name` in a channel's priority list.
    ///
    /// Works accurately even when excluded or disconnected devices sit between them:
    /// dragging downward places `from_name` right after `target_name`, and dragging upward
    /// places `from_name` right before `target_name`.
    pub fn move_priority_to_target(
        &mut self,
        channel: ChannelId,
        from_name: &str,
        target_name: &str,
    ) {
        if from_name.eq_ignore_ascii_case(target_name) {
            return;
        }
        let list = self.channel_priority.entry(channel).or_default();
        let Some(from_idx) = list.iter().position(|n| n.eq_ignore_ascii_case(from_name)) else {
            return;
        };
        let Some(target_idx) = list
            .iter()
            .position(|n| n.eq_ignore_ascii_case(target_name))
        else {
            return;
        };
        let item = list.remove(from_idx);
        // Removing `from_idx` when `from_idx < target_idx` shifts `target_name` left by 1,
        // so inserting at `target_idx` places `item` immediately AFTER `target_name`.
        list.insert(target_idx, item);
    }

    /// Move a device one step earlier (`-1`) or later (`+1`) relative to visible entries.
    pub fn nudge_priority(&mut self, channel: ChannelId, name: &str, delta: isize) {
        let visible = self.priority_entries_for(channel);
        let Some(vis_idx) = visible
            .iter()
            .position(|e| e.name.eq_ignore_ascii_case(name))
        else {
            return;
        };
        let next_vis =
            (vis_idx as isize + delta).clamp(0, visible.len().saturating_sub(1) as isize) as usize;
        if next_vis == vis_idx {
            return;
        }
        let target_name = visible[next_vis].name.clone();
        self.move_priority_to_target(channel, name, &target_name);
    }

    /// Promote a non-excluded physical device to the front of `channel`'s priority list
    /// so manual selections stick across hotplug and restarts.
    pub fn promote_priority(&mut self, channel: ChannelId, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() || is_virtual_rustmix_device(trimmed) || self.is_excluded(trimmed) {
            return;
        }
        let list = self.channel_priority.entry(channel).or_default();
        if let Some(pos) = list.iter().position(|n| n.eq_ignore_ascii_case(trimmed)) {
<<<<<<< HEAD
=======
            if pos == 0 {
                return;
            }
>>>>>>> origin/fix/unplug-ui-priority-sync
            let item = list.remove(pos);
            list.insert(0, item);
        } else {
            list.insert(0, trimmed.to_owned());
        }
    }

    /// Choose the highest-priority connected, non-excluded physical device for `channel`.
    pub fn resolve_best_device(
        &self,
        channel: ChannelId,
        connected_names: &[String],
    ) -> Option<String> {
        if let Some(ordered) = self.channel_priority.get(&channel) {
            for candidate in ordered {
                if self.is_excluded(candidate) {
                    continue;
                }
                if let Some(live) = connected_names
                    .iter()
                    .find(|n| n.eq_ignore_ascii_case(candidate))
                {
                    return Some(live.clone());
                }
            }
        }
        connected_names
            .iter()
            .find(|n| !self.is_excluded(n))
            .cloned()
    }

    /// Return the remembered connector type for a device name.
    pub fn connector_for(&self, name: &str, is_capture: bool) -> DeviceConnector {
        let history = if is_capture {
            &self.capture_history
        } else {
            &self.playback_history
        };
        history
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.connector)
            .filter(|c| *c != DeviceConnector::Generic)
            .unwrap_or_else(|| {
                // Also check the opposite list in case excluded list mixes capture/playback.
                let other = if is_capture {
                    &self.playback_history
                } else {
                    &self.capture_history
                };
                other
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case(name))
                    .map(|h| h.connector)
                    .filter(|c| *c != DeviceConnector::Generic)
                    .unwrap_or_else(|| infer_connector(name, None, is_capture))
            })
    }

    /// Filter a live device name list to exclude blocked and virtual devices.
    pub fn filter_allowed(&self, names: &[String]) -> Vec<String> {
        names
            .iter()
            .filter(|n| !self.is_excluded(n))
            .cloned()
            .collect()
    }
}

fn sync_history_vec(history: &mut Vec<DeviceHistoryEntry>, live: &[String], is_capture: bool) {
    for entry in history.iter_mut() {
        entry.connected = false;
    }
    for name in live {
        let trimmed = name.trim();
        if trimmed.is_empty() || is_virtual_rustmix_device(trimmed) {
            continue;
        }
        if let Some(existing) = history
            .iter_mut()
            .find(|h| h.name.eq_ignore_ascii_case(trimmed))
        {
            existing.connected = true;
            if existing.connector == DeviceConnector::Generic {
                existing.connector = infer_connector(trimmed, None, is_capture);
            }
        } else {
            history.push(DeviceHistoryEntry {
                name: trimmed.to_owned(),
                is_capture,
                connected: true,
                connector: infer_connector(trimmed, None, is_capture),
            });
        }
    }
}

fn merge_history_entry(
    history: &mut Vec<DeviceHistoryEntry>,
    name: &str,
    is_capture: bool,
    connected: bool,
    bus_hint: &str,
) {
    let trimmed = name.trim();
    if trimmed.is_empty() || is_virtual_rustmix_device(trimmed) {
        return;
    }
    let bus = (!bus_hint.trim().is_empty()).then_some(bus_hint);
    let detected = infer_connector(trimmed, bus, is_capture);
    if let Some(existing) = history
        .iter_mut()
        .find(|h| h.name.eq_ignore_ascii_case(trimmed))
    {
        existing.connected = connected;
        if bus.is_some() || existing.connector == DeviceConnector::Generic {
            existing.connector = detected;
        }
    } else {
        history.push(DeviceHistoryEntry {
            name: trimmed.to_owned(),
            is_capture,
            connected,
            connector: detected,
        });
    }
}

fn dedup_endpoint_batch(entries: &[(String, bool, String)]) -> Vec<(String, bool, String)> {
    let mut out: Vec<(String, bool, String)> = Vec::with_capacity(entries.len());
    for (name, connected, bus_hint) in entries {
        let trimmed = name.trim();
        if trimmed.is_empty() || is_virtual_rustmix_device(trimmed) {
            continue;
        }
        if let Some(existing) = out
            .iter_mut()
            .find(|(n, _, _)| n.eq_ignore_ascii_case(trimmed))
        {
            if *connected {
                if !existing.1 && !bus_hint.trim().is_empty() {
                    existing.2 = bus_hint.clone();
                }
                existing.1 = true;
            }
            if existing.2.trim().is_empty() && !bus_hint.trim().is_empty() {
                existing.2 = bus_hint.clone();
            }
        } else {
            out.push((trimmed.to_owned(), *connected, bus_hint.clone()));
        }
    }
    out
}

fn append_missing_unique(list: &mut Vec<String>, history: &[DeviceHistoryEntry]) {
    for entry in history {
        if !is_virtual_rustmix_device(&entry.name)
            && !list.iter().any(|n| n.eq_ignore_ascii_case(&entry.name))
        {
            list.push(entry.name.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_disconnected_devices_and_excludes_virtual() {
        let mut dm = DeviceManagerState::default();
        dm.sync_connected_devices(
            &[
                "Headphones (Nothing Headphone (a))".to_owned(),
                "Speakers (RustMix - Game)".to_owned(),
                "MAG 274QF".to_owned(),
            ],
            &["Krom Kapsule Microphone".to_owned()],
        );
        // Disconnect headphones
        dm.sync_connected_devices(&["MAG 274QF".to_owned()], &[]);

        let entries = dm.priority_entries_for(ChannelId::Master);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "Headphones (Nothing Headphone (a))");
        assert!(!entries[0].connected);
        assert_eq!(entries[1].name, "MAG 274QF");
        assert!(entries[1].connected);
        assert!(dm.is_excluded("Speakers (RustMix - Game)"));
    }

    #[test]
    fn auto_switch_fallback_skips_disconnected_and_excluded() {
        let mut dm = DeviceManagerState::default();
        let all = vec![
            "Headphones (Nothing Headphone (a))".to_owned(),
            "Headphones (Krom Kapsule Microphone)".to_owned(),
            "MAG 274QF".to_owned(),
        ];
        dm.sync_connected_devices(&all, &[]);
        dm.exclude_device("Headphones (Krom Kapsule Microphone)");

        // All connected -> highest non-excluded
        assert_eq!(
            dm.resolve_best_device(ChannelId::Game, &all).as_deref(),
            Some("Headphones (Nothing Headphone (a))")
        );

        // Headphones disconnected -> skips excluded Krom jack, picks MAG 274QF
        let after_disconnect = vec![
            "Headphones (Krom Kapsule Microphone)".to_owned(),
            "MAG 274QF".to_owned(),
        ];
        assert_eq!(
            dm.resolve_best_device(ChannelId::Game, &after_disconnect)
                .as_deref(),
            Some("MAG 274QF")
        );

        // Reconnect headphones -> switches back to highest priority
        assert_eq!(
            dm.resolve_best_device(ChannelId::Game, &all).as_deref(),
            Some("Headphones (Nothing Headphone (a))")
        );
    }

    #[test]
    fn reorder_priority_and_restore_excluded() {
        let mut dm = DeviceManagerState::default();
        dm.sync_connected_devices(
            &[
                "Headset A".to_owned(),
                "Speakers B".to_owned(),
                "Monitor C".to_owned(),
            ],
            &[],
        );
        dm.move_priority(ChannelId::Media, "Monitor C", 0);
        let order = dm.priority_entries_for(ChannelId::Media);
        assert_eq!(order[0].name, "Monitor C");

        dm.exclude_device("Monitor C");
        assert!(dm.is_excluded("Monitor C"));
        assert_eq!(
            dm.resolve_best_device(
                ChannelId::Media,
                &[
                    "Headset A".to_owned(),
                    "Speakers B".to_owned(),
                    "Monitor C".to_owned()
                ]
            )
            .as_deref(),
            Some("Headset A")
        );

        dm.restore_device("Monitor C");
        assert!(!dm.is_excluded("Monitor C"));
        assert_eq!(
            dm.resolve_best_device(
                ChannelId::Media,
                &[
                    "Headset A".to_owned(),
                    "Speakers B".to_owned(),
                    "Monitor C".to_owned()
                ]
            )
            .as_deref(),
            Some("Monitor C")
        );
    }

    #[test]
    fn infers_windows_connector_icons_generically() {
        assert_eq!(
            infer_connector("Headphones (BT Device)", Some("BTHENUM"), false),
            DeviceConnector::Bluetooth
        );
        assert_eq!(
            infer_connector("Microphone (USB Audio)", Some("USB"), true),
            DeviceConnector::Usb
        );
        assert_eq!(
            infer_connector(
                "Monitor (NVIDIA High Definition Audio)",
                Some("HDAUDIO"),
                false
            ),
            DeviceConnector::HdmiDisplay
        );
        assert_eq!(
            infer_connector("Realtek Digital Output", None, false),
            DeviceConnector::Optical
        );
        assert_eq!(
            infer_connector("Microphone (Virtual Webcam)", None, true),
            DeviceConnector::Webcam
        );
        assert_eq!(
            infer_connector("Speakers (Realtek(R) Audio)", Some("HDAUDIO"), false),
            DeviceConnector::Speakers
        );
    }

    #[test]
    fn downward_and_upward_reorder_skip_excluded_devices() {
        let mut dm = DeviceManagerState::default();
        dm.sync_connected_devices(
            &[
                "Display A".to_owned(),
                "Hidden Excl 1".to_owned(),
                "Hidden Excl 2".to_owned(),
                "Headphones B".to_owned(),
                "Display C".to_owned(),
            ],
            &[],
        );
        dm.exclude_device("Hidden Excl 1");
        dm.exclude_device("Hidden Excl 2");

        // Drag row 0 ("Display A") downward onto visible row 1 ("Headphones B")
        dm.move_priority_to_target(ChannelId::Master, "Display A", "Headphones B");
        let names_after_down: Vec<String> = dm
            .priority_entries_for(ChannelId::Master)
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(
            names_after_down,
            vec!["Headphones B", "Display A", "Display C"]
        );

        // Drag "Headphones B" downward past "Display C"
        dm.move_priority_to_target(ChannelId::Master, "Headphones B", "Display C");
        let names_after_down2: Vec<String> = dm
            .priority_entries_for(ChannelId::Master)
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(
            names_after_down2,
            vec!["Display A", "Display C", "Headphones B"]
        );

        // Drag "Headphones B" upward onto "Display A"
        dm.move_priority_to_target(ChannelId::Master, "Headphones B", "Display A");
        let names_after_up: Vec<String> = dm
            .priority_entries_for(ChannelId::Master)
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(
            names_after_up,
            vec!["Headphones B", "Display A", "Display C"]
        );

        // Nudge downward from 0 -> 1 skips excluded devices
        dm.nudge_priority(ChannelId::Master, "Headphones B", 1);
        let names_after_nudge: Vec<String> = dm
            .priority_entries_for(ChannelId::Master)
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(
            names_after_nudge,
            vec!["Display A", "Headphones B", "Display C"]
        );
    }

    #[test]
    fn persists_and_migrates_across_updates_and_restarts() {
        let base =
            std::env::temp_dir().join(format!("rustmix_dm_persist_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let primary = base.join("roaming").join("device_manager.json");
        let legacy = base.join("local").join("device_manager.json");

        // 1. Legacy dev config saved before update -> migrates automatically into primary beta store.
        let mut original = DeviceManagerState {
            auto_switch_fallback: false,
            only_connected_devices: true,
            ..DeviceManagerState::default()
        };
        original.sync_connected_devices(
            &["Headphones A".to_owned(), "Display B".to_owned()],
            &["USB Mic".to_owned()],
        );
        original.exclude_device("Display B");
        original.save_to_path(&legacy).expect("save legacy");

        let migrated =
            DeviceManagerState::load_with_migration(&primary, std::slice::from_ref(&legacy), None);
        assert!(
            primary.exists(),
            "migrated state must be written to primary"
        );
        assert!(!migrated.auto_switch_fallback);
        assert!(migrated.only_connected_devices);
        assert!(migrated.is_excluded("Display B"));

        // 2. Restart loads straight from primary even if legacy is removed.
        let _ = fs::remove_file(&legacy);
        let reloaded = DeviceManagerState::load_with_migration(&primary, &[], None);
        assert!(!reloaded.auto_switch_fallback);
        assert!(reloaded.is_excluded("Display B"));
        assert_eq!(
            reloaded.priority_entries_for(ChannelId::Master)[0].name,
            "Headphones A"
        );

        // 3. Corrupted primary falls back to embedded winui_config copy without wiping data.
        fs::write(&primary, "{not-valid-json").expect("corrupt primary");
        let recovered = DeviceManagerState::load_with_migration(&primary, &[], Some(&original));
        assert!(recovered.is_excluded("Display B"));
        assert!(!recovered.auto_switch_fallback);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn save_to_path_propagates_errors_and_cleans_tmp() {
        let base = std::env::temp_dir().join(format!("rustmix_dm_err_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir_target = base.join("device_manager.json");
        fs::create_dir_all(&dir_target).expect("create dir target");

        let dm = DeviceManagerState::default();
        let err = dm.save_to_path(&dir_target);
        assert!(err.is_err(), "saving over a directory must return Err");
        assert!(
            !dir_target.with_extension("json.tmp").exists(),
            "temporary file must be cleaned up on failure"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn retains_toggle_only_state_and_prevents_stale_primary_resurrection() {
        let base = std::env::temp_dir().join(format!("rustmix_dm_rev_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let primary = base.join("roaming").join("device_manager.json");
        let legacy = base.join("local").join("device_manager.json");

        // Primary has toggle-only state at rev 5 (empty lists).
        let primary_dm = DeviceManagerState {
            auto_switch_fallback: false,
            only_connected_devices: true,
            revision: 5,
            ..DeviceManagerState::default()
        };
        primary_dm.save_to_path(&primary).expect("save primary");

        // Legacy has older populated state — must never retake ownership.
        let mut legacy_dm = DeviceManagerState {
            revision: 2,
            ..DeviceManagerState::default()
        };
        legacy_dm.exclude_device("Old Device");
        legacy_dm.save_to_path(&legacy).expect("save legacy");

        let loaded =
            DeviceManagerState::load_with_migration(&primary, std::slice::from_ref(&legacy), None);
        assert!(!loaded.auto_switch_fallback);
        assert!(loaded.only_connected_devices);
        assert_eq!(loaded.excluded_devices, Vec::<String>::new());

        // Newer embedded state (e.g. dedicated save failed while embedded succeeded) wins and
        // updates primary so stale preferences cannot resurrect on subsequent restarts.
        let mut embedded_newer = DeviceManagerState {
            auto_switch_fallback: true,
            revision: 6,
            ..DeviceManagerState::default()
        };
        embedded_newer.exclude_device("New Excluded");
        let recovered = DeviceManagerState::load_with_migration(
            &primary,
            std::slice::from_ref(&legacy),
            Some(&embedded_newer),
        );
        assert_eq!(recovered.revision, 6);
        assert!(recovered.is_excluded("New Excluded"));

        let reloaded = DeviceManagerState::load_with_migration(&primary, &[], None);
        assert_eq!(reloaded.revision, 6);
        assert!(reloaded.is_excluded("New Excluded"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn partial_sync_and_merge_leave_failed_flow_untouched() {
        let mut dm = DeviceManagerState::default();
        dm.sync_connected_devices(&["Speakers".to_owned()], &["Mic A".to_owned()]);
        dm.merge_all_endpoints_with_bus(
            &[("Speakers".to_owned(), true, "HDAUDIO".to_owned())],
            &[("Mic A".to_owned(), true, "USB".to_owned())],
        );

        // Playback refreshes with a new device; capture fails (None).
        dm.sync_connected_devices_partial(Some(&["Headphones".to_owned()]), None);
        dm.merge_endpoints_with_bus_partial(
            Some(&[("Headphones".to_owned(), true, "BTHENUM".to_owned())]),
            None,
        );

        // Playback updated cleanly: Speakers disconnected, Headphones connected.
        assert!(
            dm.playback_history
                .iter()
                .any(|e| e.name == "Speakers" && !e.connected)
        );
        assert!(
            dm.playback_history
                .iter()
                .any(|e| e.name == "Headphones" && e.connected)
        );
        // Capture untouched: Mic A remains connected with original USB connector.
        assert_eq!(dm.capture_history.len(), 1);
        assert_eq!(dm.capture_history[0].name, "Mic A");
        assert!(dm.capture_history[0].connected);
        assert_eq!(dm.capture_history[0].connector, DeviceConnector::Usb);

        // Capture succeeds while playback fails (None): playback stays untouched.
        dm.sync_connected_devices_partial(None, Some(&["Mic B".to_owned()]));
        assert!(
            dm.capture_history
                .iter()
                .any(|e| e.name == "Mic A" && !e.connected)
        );
        assert!(
            dm.capture_history
                .iter()
                .any(|e| e.name == "Mic B" && e.connected)
        );
        assert!(
            dm.playback_history
                .iter()
                .any(|e| e.name == "Headphones" && e.connected)
        );

    fn multi_state_duplicates_keep_connected_and_unique() {
        let mut dm = DeviceManagerState::default();
        dm.merge_all_endpoints_with_bus(
            &[
                (
                    "Headphones (Nothing Headphone (a))".to_owned(),
                    true,
                    "BTHENUM".to_owned(),
                ),
                (
                    "headphones (nothing headphone (a))".to_owned(),
                    false,
                    "OLD".to_owned(),
                ),
            ],
            &[
                ("RustMix Mic 300".to_owned(), false, String::new()),
                ("RustMix Mic 300".to_owned(), true, "USB".to_owned()),
            ],
        );
        // Physical headphones appear once and remain connected despite trailing NOTPRESENT entry.
        assert_eq!(dm.playback_history.len(), 1);
        assert!(dm.playback_history[0].connected);
        assert_eq!(dm.playback_history[0].connector, DeviceConnector::Bluetooth);
        // Virtual RustMix Mic 300 is auto-excluded and never duplicated in history.
        assert_eq!(dm.capture_history, []);

        // When no ACTIVE record exists in the next batch, connected flips to false.
        dm.merge_all_endpoints_with_bus(
            &[(
                "Headphones (Nothing Headphone (a))".to_owned(),
                false,
                "BTHENUM".to_owned(),
            )],
            &[],
        );
        assert_eq!(dm.playback_history.len(), 1);
        assert!(!dm.playback_history[0].connected);
    }

    #[test]
    fn promote_priority_moves_device_to_front_and_skips_excluded_or_virtual() {
        let mut dm = DeviceManagerState::default();
        dm.sync_connected_devices(
            &[
                "Realtek HD Audio 2nd output".to_owned(),
                "Headphones (Krom)".to_owned(),
                "Speakers (RustMix - Game)".to_owned(),
            ],
            &[],
        );
        dm.exclude_device("Speakers (Excluded)");

        dm.promote_priority(ChannelId::Master, "Headphones (Krom)");
        assert_eq!(
            dm.channel_priority[&ChannelId::Master][0],
            "Headphones (Krom)"
        );

        // Excluded and virtual devices must not jump to front.
        dm.promote_priority(ChannelId::Master, "Speakers (Excluded)");
        dm.promote_priority(ChannelId::Master, "Speakers (RustMix - Game)");
        assert_eq!(
            dm.channel_priority[&ChannelId::Master][0],
            "Headphones (Krom)"
        );
    }

    #[test]
    fn live_sync_after_merge_refreshes_stale_playback_history_connected() {
        let mut dm = DeviceManagerState::default();
        // Merge reports Realtek as connected (stale endpoint metadata).
        dm.merge_all_endpoints_with_bus(
            &[
                (
                    "Realtek HD Audio 2nd output".to_owned(),
                    true,
                    "HDAUDIO".to_owned(),
                ),
                ("Headphones (Krom)".to_owned(), true, "USB".to_owned()),
            ],
            &[],
        );
        // Live active enumeration shows only Krom is plugged in.
        dm.sync_connected_devices_partial(Some(&["Headphones (Krom)".to_owned()]), None);

        let realtek = dm
            .playback_history
            .iter()
            .find(|e| e.name == "Realtek HD Audio 2nd output")
            .expect("realtek in history");
        let krom = dm
            .playback_history
            .iter()
            .find(|e| e.name == "Headphones (Krom)")
            .expect("krom in history");
        assert!(
            !realtek.connected,
            "unplugged Realtek must be marked disconnected"
        );
        assert!(krom.connected, "live Krom must stay connected");
    }
}
