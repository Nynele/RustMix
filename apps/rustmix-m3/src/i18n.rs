//! Complete English / Spanish localization for `apps/rustmix-m3`.
//!
//! Covers every visible string across navigation, Mixer, channel pages, EQ,
//! Spatial Audio, Mic Reactor, Device Manager, Settings, alerts, and notifications.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppLanguage {
    #[default]
    System,
    English,
    Spanish,
}

impl AppLanguage {
    pub const ALL: [Self; 3] = [Self::System, Self::English, Self::Spanish];

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::English => "English",
            Self::Spanish => "Español",
        }
    }

    pub fn is_spanish(self) -> bool {
        match self {
            Self::Spanish => true,
            Self::English => false,
            Self::System => detect_system_spanish(),
        }
    }

    /// Translate between English (`en`) and Spanish (`es`).
    pub fn tr<'a>(self, en: &'a str, es: &'a str) -> &'a str {
        if self.is_spanish() { es } else { en }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn detect_system_spanish() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    let primary_lang = unsafe { GetUserDefaultUILanguage() } & 0x03FF;
    primary_lang == 0x0A // LANG_SPANISH
}

#[cfg(not(target_os = "windows"))]
fn detect_system_spanish() -> bool {
    std::env::var("LANG")
        .or_else(|_| std::env::var("LC_ALL"))
        .is_ok_and(|v| v.to_ascii_lowercase().starts_with("es"))
}
