use gpui::{Global, Hsla, WindowAppearance, rgb};
use syncraft_core::config::{Accent, FontChoice, ThemeMode, ThemePreset};

pub const FONT_UI: &str = "Bricolage Grotesque";
pub const FONT_DISPLAY: &str = "Bricolage Grotesque Display";
pub const FONT_MONO: &str = "Geist Mono";

/// Continuous-ish rounded corners ("squircle"): controls, plates and fields.
pub const RADIUS_SM: f32 = 8.0;
pub const RADIUS_MD: f32 = 12.0;
pub const RADIUS_LG: f32 = 16.0;

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub page: Hsla,
    pub page_deep: Hsla,
    pub panel: Hsla,
    pub panel_hover: Hsla,
    pub card_hi: Hsla,
    pub border: Hsla,
    pub rule: Hsla,
    pub ink: Hsla,
    pub ink_soft: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub on_accent: Hsla,
    pub accent_choice: Accent,
    pub preset: ThemePreset,
    pub font: FontChoice,
    pub mint: Hsla,
    pub amber: Hsla,
    pub danger: Hsla,
    pub blue: Hsla,
    /// The night/dawn sky, top to horizon.
    pub sky: [Hsla; 6],
    pub sun: Hsla,
}

impl Global for Theme {}

impl Theme {
    pub fn dark() -> Self {
        Self {
            dark: true,
            page: rgb(0x0e0b26).into(),
            page_deep: rgb(0x0a0820).into(),
            panel: rgb(0x15112e).into(),
            panel_hover: rgb(0x231c4a).into(),
            card_hi: rgb(0x231c4a).into(),
            border: rgb(0xb9acff).into(),
            rule: rgb(0xb9acff).opacity(0.10).into(),
            ink: rgb(0xf4f2ff).into(),
            ink_soft: rgb(0xcfc9ea).into(),
            muted: rgb(0xa59fc6).into(),
            faint: rgb(0x8a84a8).into(),
            accent: rgb(0x7656fa).into(),
            accent_soft: rgb(0xa08cff).into(),
            on_accent: rgb(0xffffff).into(),
            accent_choice: Accent::Purple,
            preset: ThemePreset::Horizon,
            font: FontChoice::System,
            mint: rgb(0x5fd39a).into(),
            amber: rgb(0xf5b45a).into(),
            danger: rgb(0xff8a78).into(),
            blue: rgb(0x9db8ff).into(),
            sky: [
                rgb(0x07061a).into(),
                rgb(0x140f38).into(),
                rgb(0x2a1656).into(),
                rgb(0x5b2a78).into(),
                rgb(0xb0477d).into(),
                rgb(0xf08a5d).into(),
            ],
            sun: rgb(0xffe28c).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            page: rgb(0xe9e6f6).into(),
            page_deep: rgb(0xe1ddf1).into(),
            panel: rgb(0xfdfcff).into(),
            panel_hover: rgb(0xffffff).into(),
            card_hi: rgb(0xffffff).into(),
            border: rgb(0x3b2f78).into(),
            rule: rgb(0x3b2f78).opacity(0.10).into(),
            ink: rgb(0x1b1530).into(),
            ink_soft: rgb(0x3b3354).into(),
            muted: rgb(0x585071).into(),
            faint: rgb(0x6d6387).into(),
            accent: rgb(0x5b3fd6).into(),
            accent_soft: rgb(0x5333c9).into(),
            on_accent: rgb(0xffffff).into(),
            accent_choice: Accent::Purple,
            preset: ThemePreset::Horizon,
            font: FontChoice::System,
            mint: rgb(0x136336).into(),
            amber: rgb(0x7a4f00).into(),
            danger: rgb(0xa3301d).into(),
            blue: rgb(0x1f5fae).into(),
            sky: [
                rgb(0xc9d3f2).into(),
                rgb(0xdcd8f3).into(),
                rgb(0xead5ec).into(),
                rgb(0xf5d3d8).into(),
                rgb(0xf9d6bd).into(),
                rgb(0xfbe4c6).into(),
            ],
            sun: rgb(0xfffbea).into(),
        }
    }

    pub fn for_prefs(
        mode: ThemeMode,
        appearance: WindowAppearance,
        accent: Accent,
        preset: ThemePreset,
        font: FontChoice,
    ) -> Self {
        let mut theme = match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark => Self::dark(),
            ThemeMode::System => match appearance {
                WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
                _ => Self::dark(),
            },
        };
        if theme.dark {
            theme = theme.with_preset(preset);
        }
        theme = theme.with_accent(accent);
        theme.preset = preset;
        theme.font = font;
        theme
    }

    pub fn with_accent(mut self, accent: Accent) -> Self {
        let (base, soft) = match (self.dark, accent) {
            (true, Accent::Purple) => (0x7656fa, 0xa08cff),
            (true, Accent::Blue) => (0x65b7ff, 0xb9ddff),
            (true, Accent::Teal) => (0x51dbc8, 0xa8f3e7),
            (true, Accent::Orange) => (0xffa45e, 0xffd0a6),
            (true, Accent::Rose) => (0xff86b7, 0xffc0d7),
            (false, Accent::Purple) => (0x5b3fd6, 0x5333c9),
            (false, Accent::Blue) => (0x2563eb, 0x1d4ed8),
            (false, Accent::Teal) => (0x0f766e, 0x115e59),
            (false, Accent::Orange) => (0xc2410c, 0x9a3412),
            (false, Accent::Rose) => (0xbe185d, 0x9d174d),
        };
        self.accent = rgb(base).into();
        self.accent_soft = rgb(soft).into();
        self.accent_choice = accent;
        self
    }

    /// Apply a reference palette. Dawn keeps its sky; the extra presets are
    /// dark-only, matching the reference launcher's Appearance cards.
    pub fn with_preset(mut self, preset: ThemePreset) -> Self {
        if !self.dark {
            self.preset = preset;
            return self;
        }
        let (
            page,
            side,
            panel,
            panel_hover,
            border,
            ink,
            ink_soft,
            muted,
            faint,
            accent,
            accent_soft,
            sky,
            sun,
        ) = match preset {
            ThemePreset::Horizon => return self,
            ThemePreset::Sunrise => (
                0x1a0e1c,
                0x140a17,
                0x281529,
                0x381d37,
                0x70365c,
                0xfff0f6,
                0xd8b4c6,
                0xbc92a8,
                0xa97f96,
                0xec4880,
                0xff9dbb,
                [0x1a0e1c, 0x2a1428, 0x471c38, 0x76274b, 0xb43b5d, 0xe86b6f],
                0xffd4a3,
            ),
            ThemePreset::HyprNeon => (
                0x08090d,
                0x05060a,
                0x101219,
                0x181c26,
                0x2a3448,
                0xecf8ff,
                0xb5c9d8,
                0x7e91a8,
                0x687c93,
                0x00d4ff,
                0x7be9ff,
                [0x05070d, 0x080c16, 0x0d1422, 0x122033, 0x18304a, 0x1d4b63],
                0xb9f7ff,
            ),
            ThemePreset::DeepOcean => (
                0x091622,
                0x06111b,
                0x0e2132,
                0x142e44,
                0x245272,
                0xe8f8fa,
                0xb6d5db,
                0x82acba,
                0x6b96a6,
                0x14b8a6,
                0x6fe8dc,
                [0x06121c, 0x0a1d2d, 0x0f2b42, 0x15445c, 0x1b6074, 0x2a8790],
                0xc9ffe8,
            ),
        };
        self.page = rgb(page).into();
        self.page_deep = rgb(side).into();
        self.panel = rgb(panel).into();
        self.panel_hover = rgb(panel_hover).into();
        self.card_hi = rgb(panel_hover).into();
        self.border = rgb(border).into();
        self.rule = rgb(border).opacity(0.10).into();
        self.ink = rgb(ink).into();
        self.ink_soft = rgb(ink_soft).into();
        self.muted = rgb(muted).into();
        self.faint = rgb(faint).into();
        self.accent = rgb(accent).into();
        self.accent_soft = rgb(accent_soft).into();
        self.sky = sky.map(|c| rgb(c).into());
        self.sun = rgb(sun).into();
        self.preset = preset;
        self
    }

    pub fn font_family(self) -> Option<&'static str> {
        self.font.family()
    }

    pub fn border_soft(self) -> Hsla {
        self.border.opacity(0.12)
    }

    pub fn card(self) -> Hsla {
        if self.dark {
            self.panel.opacity(0.94)
        } else {
            self.panel
        }
    }
}
