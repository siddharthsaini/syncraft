use gpui::{Global, Hsla, WindowAppearance, rgb};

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
            mint: rgb(0x0f8a5f).into(),
            amber: rgb(0xa86100).into(),
            danger: rgb(0xc83250).into(),
            blue: rgb(0x146fb8).into(),
        }
    }

    pub fn for_mode(mode: syncraft_core::config::ThemeMode, appearance: WindowAppearance) -> Self {
        match mode {
            syncraft_core::config::ThemeMode::Light => Self::light(),
            syncraft_core::config::ThemeMode::Dark => Self::dark(),
            syncraft_core::config::ThemeMode::System => match appearance {
                WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
                _ => Self::dark(),
            },
        }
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
