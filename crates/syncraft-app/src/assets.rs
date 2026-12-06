use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub const LOGO_DARK: &str = "logos/logo-dark.png";
pub const LOGO_LIGHT: &str = "logos/logo-light.png";

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            LOGO_DARK => Ok(Some(Cow::Borrowed(include_bytes!("../logo-dark.png")))),
            LOGO_LIGHT => Ok(Some(Cow::Borrowed(include_bytes!("../logo-light.png")))),
            _ => Ok(None),
        }
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![LOGO_DARK.into(), LOGO_LIGHT.into()])
    }
}
