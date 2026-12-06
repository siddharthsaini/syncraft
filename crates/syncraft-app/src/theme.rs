use gpui::{Global, Hsla, WindowAppearance, rgb};
use syncraft_core::config::{Accent, FontChoice, ThemeMode};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub page: Hsla,
    pub page_deep: Hsla,
    pub panel: Hsla,
    pub panel_hover: Hsla,
    pub border: Hsla,
    pub ink: Hsla,
    pub ink_soft: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub on_accent: Hsla,
    pub accent_choice: Accent,
    pub font: FontChoice,
    pub mint: Hsla,
    pub amber: Hsla,
    pub danger: Hsla,
    pub blue: Hsla,
}

impl Global for Theme {}

impl Theme {
    pub fn dark() -> Self {
        Self {
            dark: true,
            page: rgb(0x0d0b17).into(),
            page_deep: rgb(0x080710).into(),
            panel: rgb(0x171326).into(),
            panel_hover: rgb(0x2b2246).into(),
            border: rgb(0xffffff).into(),
            ink: rgb(0xf5f2ff).into(),
            ink_soft: rgb(0xd8d1ef).into(),
            muted: rgb(0xaaa0c4).into(),
            faint: rgb(0x8d82a8).into(),
            accent: rgb(0x9b7bff).into(),
            accent_soft: rgb(0xc4b2ff).into(),
            on_accent: rgb(0x120d22).into(),
            accent_choice: Accent::Purple,
            font: FontChoice::System,
            mint: rgb(0x71e8b0).into(),
            amber: rgb(0xffc56b).into(),
            danger: rgb(0xff7d92).into(),
            blue: rgb(0x72c8ff).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            page: rgb(0xf4f1fb).into(),
            page_deep: rgb(0xe9e4f5).into(),
            panel: rgb(0xffffff).into(),
            panel_hover: rgb(0xefe9ff).into(),
            border: rgb(0x2b1b52).into(),
            ink: rgb(0x1b1330).into(),
            ink_soft: rgb(0x382b58).into(),
            muted: rgb(0x5c5274).into(),
            faint: rgb(0x72678a).into(),
            accent: rgb(0x6f4bd8).into(),
            accent_soft: rgb(0x5a37c0).into(),
            on_accent: rgb(0xffffff).into(),
            accent_choice: Accent::Purple,
            font: FontChoice::System,
            mint: rgb(0x0f8a5f).into(),
            amber: rgb(0xa86100).into(),
            danger: rgb(0xc83250).into(),
            blue: rgb(0x146fb8).into(),
        }
    }

    pub fn for_prefs(
        mode: ThemeMode,
        appearance: WindowAppearance,
        accent: Accent,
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
        theme = theme.with_accent(accent);
        theme.font = font;
        theme
    }

    pub fn with_accent(mut self, accent: Accent) -> Self {
        let (base, soft) = match (self.dark, accent) {
            (true, Accent::Purple) => (0x9b7bff, 0xc4b2ff),
            (true, Accent::Blue) => (0x65b7ff, 0xb9ddff),
            (true, Accent::Teal) => (0x51dbc8, 0xa8f3e7),
            (true, Accent::Orange) => (0xffa45e, 0xffd0a6),
            (true, Accent::Rose) => (0xff86b7, 0xffc0d7),
            (false, Accent::Purple) => (0x6f4bd8, 0x5a37c0),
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

    pub fn font_family(self) -> Option<&'static str> {
        self.font.family()
    }

    pub fn border_soft(self) -> Hsla {
        self.border.opacity(if self.dark { 0.10 } else { 0.12 })
    }

    pub fn card(self) -> Hsla {
        if self.dark {
            self.panel.opacity(0.82)
        } else {
            self.panel
        }
    }
}
