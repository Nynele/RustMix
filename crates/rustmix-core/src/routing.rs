use serde::{Deserialize, Serialize};

use crate::channel::{ChannelId, ChannelKind};

/// Rule that assigns a process/app to a logical `RustMix` playback channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingRule {
    /// Case-insensitive executable name or substring (e.g. `"discord.exe"` or `"discord"`).
    pub executable: String,
    pub channel: ChannelId,
}

impl RoutingRule {
    pub fn new(executable: impl Into<String>, channel: ChannelId) -> Self {
        Self {
            executable: executable.into(),
            channel,
        }
    }

    /// Returns `true` when `executable_name` contains `self.executable` (ASCII case-insensitive).
    pub fn matches(&self, executable_name: &str) -> bool {
        if self.executable.is_empty() {
            return false;
        }
        executable_name
            .to_ascii_lowercase()
            .contains(&self.executable.to_ascii_lowercase())
    }

    /// Returns `true` when the target channel is a playback channel.
    pub const fn is_playback_target(&self) -> bool {
        matches!(self.channel.kind(), ChannelKind::Playback)
    }
}

/// Outcome of evaluating routing rules for a given audio session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RouteDecision {
    Matched(ChannelId),
    Default(ChannelId),
}

/// Resolve the target playback channel for `executable_name` using `rules`.
///
/// Rules that target a non-playback channel (e.g. `ChannelId::Mic`) are skipped.
pub fn resolve_route(
    rules: &[RoutingRule],
    executable_name: &str,
    fallback: ChannelId,
) -> RouteDecision {
    rules
        .iter()
        .find(|rule| rule.is_playback_target() && rule.matches(executable_name))
        .map_or(RouteDecision::Default(fallback), |rule| {
            RouteDecision::Matched(rule.channel)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_case_insensitively() {
        let rules = vec![RoutingRule::new("discord.exe", ChannelId::Chat)];
        assert_eq!(
            resolve_route(&rules, "Discord.EXE", ChannelId::Game),
            RouteDecision::Matched(ChannelId::Chat)
        );
    }

    #[test]
    fn matches_substring_case_insensitively() {
        let rules = vec![RoutingRule::new("discord", ChannelId::Chat)];
        assert_eq!(
            resolve_route(&rules, "DiscordPTB.exe", ChannelId::Game),
            RouteDecision::Matched(ChannelId::Chat)
        );
    }

    #[test]
    fn ignores_empty_rule_pattern() {
        let rules = vec![RoutingRule::new("", ChannelId::Chat)];
        assert_eq!(
            resolve_route(&rules, "spotify.exe", ChannelId::Aux),
            RouteDecision::Default(ChannelId::Aux)
        );
    }

    #[test]
    fn skips_rules_targeting_capture_channel() {
        let rules = vec![RoutingRule::new("discord", ChannelId::Mic)];
        assert_eq!(
            resolve_route(&rules, "discord.exe", ChannelId::Chat),
            RouteDecision::Default(ChannelId::Chat)
        );
    }

    #[test]
    fn falls_back_when_no_rule_matches() {
        let rules = vec![RoutingRule::new("discord.exe", ChannelId::Chat)];
        assert_eq!(
            resolve_route(&rules, "spotify.exe", ChannelId::Aux),
            RouteDecision::Default(ChannelId::Aux)
        );
    }
}
