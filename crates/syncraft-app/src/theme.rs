//! Syncraft's view of Horizon Offline Launcher's glass look (`docs/design-system.md`, "Glass").
//! The tokens and components live in [`crate::glass`]; this is the per-frame copy of the look the
//! text fields and the older helpers read.
//!
//! Syncraft draws the glass look in both appearances: dark over [`glass::PAGE`], light over its
//! washed page, with the accent the player picks. The design's preset skies and font choices
//! were part of the sunset look and are gone.

use gpui::{Global, WindowAppearance};
use syncraft_core::config::{Accent, FontChoice, ThemeMode, ThemePreset};

use crate::glass::{self, Glass};

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    /// The accent's glass colours.
    pub look: Glass,
}

impl Global for Theme {}

impl Theme {
    fn from_appearance(dark: bool, accent: Accent) -> Self {
        let look = Glass::new(glass::accent_rgb(accent), glass::TINT, glass::BLUR);
        Self { dark, look }
    }

    pub fn dark() -> Self {
        Self::from_appearance(true, Accent::Purple)
    }

    pub fn light() -> Self {
        Self::from_appearance(false, Accent::Purple)
    }

    pub fn for_prefs(
        mode: ThemeMode,
        appearance: WindowAppearance,
        accent: Accent,
        _preset: ThemePreset,
        _font: FontChoice,
    ) -> Self {
        let dark = match mode {
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
            ThemeMode::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        Self::from_appearance(dark, accent)
    }
}
