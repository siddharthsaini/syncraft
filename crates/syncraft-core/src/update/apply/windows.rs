//! Windows: the release asset is the raw `Syncraft.exe` that already ships beside the zip.
//!
//! Windows permits renaming a running executable, which is what makes an in-place swap possible:
//! `Syncraft.exe` becomes `Syncraft.exe.old`, then the new bytes are renamed to `Syncraft.exe`.
//! The old file is deleted after the next successful start.

use std::path::Path;

use crate::error::{Error, Result};

use super::{Staged, staging_dir};
use crate::update::install::InstallTarget;
use crate::update::manifest::PlatformAsset;

pub fn stage(
    asset: &PlatformAsset,
    archive: &Path,
    target: &InstallTarget,
    version: &str,
) -> Result<Staged> {
    if asset.format != "exe" {
        return Err(Error::storage(format!(
            "The Windows update is a {:?} asset; expected a raw .exe.",
            asset.format
        )));
    }
    let guard = staging_dir(target, version)?;
    let name = target
        .exe
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("Syncraft.exe"));
    let payload = guard.path().join(name);
    std::fs::copy(archive, &payload)?;
    let _ = guard.disarm();
    Ok(Staged {
        version: version.to_string(),
        kind: target.kind,
        payload,
        target: target.clone(),
    })
}
