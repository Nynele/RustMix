use serde::{Deserialize, Serialize};

use crate::channel::ChannelId;

/// Rule that assigns a process/app to a logical `RustMix` channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingRule {
    /// Case-insensitive executable name or substring (e.g. `"discord.exe"`).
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

    pub fn matches(&self, executable_name: &str) -> bool {
        self.executable.eq_ignore_ascii_case(executable_name)
    }
}

/// Outcome of evaluating routing rules for a given audio session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RouteDecision {
    Matched(ChannelId),
    Default(ChannelId),
}

/// Resolve the target channel for `executable_name` using `rules`.
pub fn resolve_route(
    rules: &[RoutingRule],
    executable_name: &str,
    fallback: ChannelId,
) -> RouteDecision {
    rules
        .iter()
        .find(|rule| rule.matches(executable_name))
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
    fn falls_back_when_no_rule_matches() {
        let rules = vec![RoutingRule::new("discord.exe", ChannelId::Chat)];
        assert_eq!(
            resolve_route(&rules, "spotify.exe", ChannelId::Aux),
            RouteDecision::Default(ChannelId::Aux)
        );
    }
}
