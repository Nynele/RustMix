use serde::{Deserialize, Deserializer, Serialize};

use crate::channel::ChannelId;

/// Normalizes a balance value to `-1.0..=1.0`, mapping non-finite values to `0.0`.
const fn normalize_balance(balance: f32) -> f32 {
    if balance.is_finite() {
        balance.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn deserialize_balance<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = f32::deserialize(deserializer)?;
    if !value.is_finite() || !(-1.0..=1.0).contains(&value) {
        return Err(serde::de::Error::custom(format!(
            "chatmix balance {value} is out of range (-1.0..=1.0)"
        )));
    }
    Ok(value)
}

/// Balance control between the Game and Chat channels.
///
/// `balance` is in `-1.0..=1.0`:
/// - `-1.0`: full Game, Chat muted (0.0)
/// - `0.0`: both Game and Chat at full gain (1.0)
/// - `1.0`: full Chat, Game muted (0.0)
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatMix {
    #[serde(deserialize_with = "deserialize_balance")]
    balance: f32,
}

impl ChatMix {
    pub const fn new(balance: f32) -> Self {
        Self {
            balance: normalize_balance(balance),
        }
    }

    pub const fn balance(self) -> f32 {
        self.balance
    }

    /// Returns `(game_gain, chat_gain)` in `0.0..=1.0`.
    pub const fn gains(self) -> (f32, f32) {
        let game = if self.balance > 0.0 {
            1.0 - self.balance
        } else {
            1.0
        };
        let chat = if self.balance < 0.0 {
            1.0 + self.balance
        } else {
            1.0
        };
        (game.clamp(0.0, 1.0), chat.clamp(0.0, 1.0))
    }

    /// Returns the `ChatMix` attenuation factor for `channel`.
    /// Applies only to `Game` and `Chat`; all other channels return `1.0`.
    pub const fn factor_for(self, channel: ChannelId) -> f32 {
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
    fn nan_balance_normalizes_to_center() {
        let mix = ChatMix::new(f32::NAN);
        assert!(mix.balance().abs() < f32::EPSILON);
        assert_eq!(mix.gains(), (1.0, 1.0));
    }

    #[test]
    fn deserialize_rejects_out_of_range_balance() {
        let err = serde_json::from_str::<ChatMix>(r#"{"balance": 2.5}"#);
        assert!(err.is_err());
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
