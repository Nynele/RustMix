//! Device Manager state, history tracking, exclusions, and auto-switch priority resolution (RMX-19).
//!
//! 100% original RustMix logic; tracks every physical playback/capture endpoint ever observed
//! (including disconnected historical devices), permanently auto-excludes virtual `RustMix - *`
//! endpoints to prevent audio feedback loops, supports user-blocked devices, drag-to-reorder
//! per-channel priority lists, and automatic fallback switching.

use std::collections::HashMap;

use rustmix_core::ChannelId;
use serde::{Deserialize, Serialize};

/// A physical audio endpoint remembered across sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHistoryEntry {
    pub name: String,
    pub is_capture: bool,
    #[serde(default)]
    pub connected: bool,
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
        }
    }
}

/// Permanently auto-excluded virtual endpoints so RustMix never loops into itself.
pub fn is_virtual_rustmix_device(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("rustmix - ") || lower.starts_with("rustmix ")
}

impl DeviceManagerState {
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
        sync_history_vec(&mut self.playback_history, playback, false);
        sync_history_vec(&mut self.capture_history, capture, true);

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

        let mic_list = self.channel_priority.entry(ChannelId::Mic).or_default();
        append_missing_unique(mic_list, &self.capture_history);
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
                let connected = history
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case(name))
                    .is_some_and(|h| h.connected);
                if self.only_connected_devices && !connected {
                    continue;
                }
                out.push(DeviceHistoryEntry {
                    name: name.clone(),
                    is_capture: channel == ChannelId::Mic,
                    connected,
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

    /// Move a device one step earlier (`-1`) or later (`+1`) in a channel's priority list.
    pub fn nudge_priority(&mut self, channel: ChannelId, name: &str, delta: isize) {
        let Some(list) = self.channel_priority.get(&channel) else {
            return;
        };
        let Some(idx) = list.iter().position(|n| n.eq_ignore_ascii_case(name)) else {
            return;
        };
        let next = (idx as isize + delta).clamp(0, list.len().saturating_sub(1) as isize) as usize;
        self.move_priority(channel, name, next);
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
        } else {
            history.push(DeviceHistoryEntry {
                name: trimmed.to_owned(),
                is_capture,
                connected: true,
            });
        }
    }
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
}
