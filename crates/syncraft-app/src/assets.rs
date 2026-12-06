use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};

pub const LOGO_DARK: &str = "logos/logo-dark.png";
pub const LOGO_LIGHT: &str = "logos/logo-light.png";

// Bundled under the SIL Open Font License; licences sit beside the files.
pub const FONT_BRICOLAGE_REGULAR: &[u8] = include_bytes!("../fonts/BricolageGrotesque-Regular.ttf");
pub const FONT_BRICOLAGE_MEDIUM: &[u8] = include_bytes!("../fonts/BricolageGrotesque-Medium.ttf");
pub const FONT_BRICOLAGE_SEMIBOLD: &[u8] =
    include_bytes!("../fonts/BricolageGrotesque-SemiBold.ttf");
pub const FONT_BRICOLAGE_BOLD: &[u8] = include_bytes!("../fonts/BricolageGrotesque-Bold.ttf");
pub const FONT_BRICOLAGE_DISPLAY_BOLD: &[u8] =
    include_bytes!("../fonts/BricolageGrotesqueDisplay-Bold.ttf");
pub const FONT_GEIST_MONO: &[u8] = include_bytes!("../fonts/GeistMono-Regular.ttf");

pub fn install_fonts(cx: &App) {
    cx.text_system()
        .add_fonts(vec![
            Cow::Borrowed(FONT_GEIST_MONO),
            Cow::Borrowed(FONT_BRICOLAGE_REGULAR),
            Cow::Borrowed(FONT_BRICOLAGE_MEDIUM),
            Cow::Borrowed(FONT_BRICOLAGE_SEMIBOLD),
            Cow::Borrowed(FONT_BRICOLAGE_BOLD),
            Cow::Borrowed(FONT_BRICOLAGE_DISPLAY_BOLD),
        ])
        .expect("bundled Syncraft fonts");
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            LOGO_DARK => Ok(Some(Cow::Borrowed(include_bytes!(
                "../logo/icon-dark/macos/AppIcon128.png"
            )))),
            LOGO_LIGHT => Ok(Some(Cow::Borrowed(include_bytes!(
                "../logo/icon-light/macos/AppIcon128.png"
            )))),
            _ => Ok(None),
        }
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![LOGO_DARK.into(), LOGO_LIGHT.into()])
    }
}
