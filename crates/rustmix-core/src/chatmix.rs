use serde::{Deserialize, Serialize};

use crate::channel::ChannelId;

/// Balance control between the Game and Chat channels.
///
/// `balance` is in `-1.0..=1.0`:
/// - `-1.0`: full Game, Chat muted (0.0)
/// - `0.0`: both Game and Chat at full gain (1.0)
/// - `1.0`: full Chat, Game muted (0.0)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChatMix {
    balance: f32,
}

impl Default for ChatMix {
    fn default() -> Self {
        Self { balance: 0.0 }
    }
}

impl ChatMix {
    pub const fn new(balance: f32) -> Self {
        Self {
            balance: balance.clamp(-1.0, 1.0),
        }
    }

    pub const fn balance(self) -> f32 {
        self.balance
    }

    /// Returns `(game_gain, chat_gain)` in `0.0..=1.0`.
    pub fn gains(self) -> (f32, f32) {
        let game = (1.0 - self.balance.max(0.0)).clamp(0.0, 1.0);
        let chat = (1.0 + self.balance.min(0.0)).clamp(0.0, 1.0);
        (game, chat)
    }

    /// Returns the `ChatMix` attenuation factor for `channel`.
    /// Applies only to `Game` and `Chat`; all other channels return `1.0`.
    pub fn factor_for(self, channel: ChannelId) -> f32 {
        let (game, chat) = self.gains();
        match channel {
            ChannelId::Game => game,
            ChannelId::Chat => chat,
            _ => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_is_unity_for_both() {
        let (game, chat) = ChatMix::default().gains();
        assert!((game - 1.0).abs() < f32::EPSILON);
        assert!((chat - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn full_game_mutes_chat() {
        let (game, chat) = ChatMix::new(-1.0).gains();
        assert!((game - 1.0).abs() < f32::EPSILON);
        assert!(chat.abs() < f32::EPSILON);
    }

    #[test]
    fn full_chat_mutes_game() {
        let (game, chat) = ChatMix::new(1.0).gains();
        assert!(game.abs() < f32::EPSILON);
        assert!((chat - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn balance_is_clamped() {
        let mix = ChatMix::new(3.0);
        assert!((mix.balance() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn factor_for_only_affects_game_and_chat() {
        let mix = ChatMix::new(1.0);
        assert!(mix.factor_for(ChannelId::Game).abs() < f32::EPSILON);
        assert!((mix.factor_for(ChannelId::Chat) - 1.0).abs() < f32::EPSILON);
        assert!((mix.factor_for(ChannelId::Media) - 1.0).abs() < f32::EPSILON);
        assert!((mix.factor_for(ChannelId::Aux) - 1.0).abs() < f32::EPSILON);
        assert!((mix.factor_for(ChannelId::Mic) - 1.0).abs() < f32::EPSILON);
        assert!((mix.factor_for(ChannelId::Master) - 1.0).abs() < f32::EPSILON);
    }
}
