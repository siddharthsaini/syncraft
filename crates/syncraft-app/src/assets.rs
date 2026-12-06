use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};

pub const LOGO_MAIN: &str = "logos/logo-main.png";

// Bundled under the SIL Open Font License; licences sit beside the files. Geist and Bricolage's
// display and heading cuts come from Horizon Offline Launcher's `horizon-theme` crate (MIT).
pub const FONT_BRICOLAGE_REGULAR: &[u8] = include_bytes!("../fonts/BricolageGrotesque-Regular.ttf");
pub const FONT_BRICOLAGE_MEDIUM: &[u8] = include_bytes!("../fonts/BricolageGrotesque-Medium.ttf");
pub const FONT_BRICOLAGE_SEMIBOLD: &[u8] =
    include_bytes!("../fonts/BricolageGrotesque-SemiBold.ttf");
pub const FONT_BRICOLAGE_BOLD: &[u8] = include_bytes!("../fonts/BricolageGrotesque-Bold.ttf");
pub const FONT_BRICOLAGE_DISPLAY_BOLD: &[u8] =
    include_bytes!("../fonts/BricolageGrotesqueDisplay-Bold.ttf");
pub const FONT_BRICOLAGE_DISPLAY_SEMIBOLD: &[u8] =
    include_bytes!("../fonts/BricolageGrotesqueDisplay-SemiBold.ttf");
pub const FONT_BRICOLAGE_HEADING_SEMIBOLD: &[u8] =
    include_bytes!("../fonts/BricolageGrotesqueHeading-SemiBold.ttf");
pub const FONT_GEIST_REGULAR: &[u8] = include_bytes!("../fonts/Geist-Regular.ttf");
pub const FONT_GEIST_MEDIUM: &[u8] = include_bytes!("../fonts/Geist-Medium.ttf");
pub const FONT_GEIST_SEMIBOLD: &[u8] = include_bytes!("../fonts/Geist-SemiBold.ttf");
pub const FONT_GEIST_MONO: &[u8] = include_bytes!("../fonts/GeistMono-Regular.ttf");

pub fn install_fonts(cx: &App) {
    cx.text_system()
        .add_fonts(vec![
            Cow::Borrowed(FONT_GEIST_REGULAR),
            Cow::Borrowed(FONT_GEIST_MEDIUM),
            Cow::Borrowed(FONT_GEIST_SEMIBOLD),
            Cow::Borrowed(FONT_GEIST_MONO),
            Cow::Borrowed(FONT_BRICOLAGE_REGULAR),
            Cow::Borrowed(FONT_BRICOLAGE_MEDIUM),
            Cow::Borrowed(FONT_BRICOLAGE_SEMIBOLD),
            Cow::Borrowed(FONT_BRICOLAGE_BOLD),
            Cow::Borrowed(FONT_BRICOLAGE_DISPLAY_BOLD),
            Cow::Borrowed(FONT_BRICOLAGE_DISPLAY_SEMIBOLD),
            Cow::Borrowed(FONT_BRICOLAGE_HEADING_SEMIBOLD),
        ])
        .expect("bundled Syncraft fonts");
}

/// The glass look's Hugeicons (MIT, `icons/glass/LICENSE-hugeicons.txt`): the ones the design's
/// mockup uses, stroked 1.6 in the text colour.
macro_rules! glass_icons {
    ($($name:literal),* $(,)?) => {
        pub const GLASS_ICON_NAMES: &[&str] = &[$($name),*];

        fn glass_icon(path: &str) -> Option<Cow<'static, [u8]>> {
            $(
                if path == concat!("icons/glass/", $name, ".svg") {
                    return Some(Cow::Borrowed(include_bytes!(concat!(
                        "../icons/glass/",
                        $name,
                        ".svg"
                    ))));
                }
            )*
            None
        }
    };
}

glass_icons!(
    "ai-chat-02",
    "arrow-down-01",
    "arrow-right-01",
    "cancel-01",
    "color-picker",
    "computer",
    "computer-terminal-01",
    "copy-01",
    "dashboard-square-01",
    "delete-02",
    "discord",
    "download-04",
    "earth",
    "favourite",
    "folder-01",
    "game-controller-01",
    "github",
    "globe-02",
    "image-01",
    "information-circle",
    "link-01",
    "minus-sign",
    "more-horizontal",
    "more-vertical",
    "package-01",
    "pencil-edit-02",
    "play",
    "plus-sign",
    "puzzle",
    "refresh",
    "search-01",
    "sliders-horizontal",
    "stop",
    "tick-02",
    "upload-04",
    "user",
    "user-add-01",
    "user-multiple-02",
    "view",
    "view-off-slash",
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(icon) = glass_icon(path) {
            return Ok(Some(icon));
        }
        match path {
            LOGO_MAIN => Ok(Some(Cow::Borrowed(include_bytes!("../logo/logo-main.png")))),
            _ => Ok(None),
        }
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        let mut paths = vec![LOGO_MAIN.into()];
        for name in GLASS_ICON_NAMES {
            paths.push(format!("icons/glass/{name}.svg").into());
        }
        Ok(paths)
    }
}
