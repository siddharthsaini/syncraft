//! Linux: the asset is a tar.gz containing the bare `syncraft-app`.
//!
//! The new binary is written beside the running one (or beside `$APPIMAGE`), made executable,
//! and atomically renamed over the target. A running Unix executable can be replaced this way:
//! the old inode stays alive until the process exits.

use std::path::Path;

use crate::error::{Error, Result};
use crate::jre::extract_tar_gz;

use super::{Staged, find_named, staging_dir};
use crate::update::install::InstallTarget;
use crate::update::manifest::PlatformAsset;

pub fn stage(
    asset: &PlatformAsset,
    archive: &Path,
    target: &InstallTarget,
    version: &str,
) -> Result<Staged> {
    if asset.format != "tar.gz" {
        return Err(Error::storage(format!(
            "The Linux update is a {:?} asset; expected a .tar.gz.",
            asset.format
        )));
    }
    let entry = asset
        .entry
        .as_deref()
        .filter(|entry| !entry.trim().is_empty())
        .unwrap_or("syncraft-app");
    let guard = staging_dir(target, version)?;
    let extracted = guard.path().join("extracted");
    std::fs::create_dir_all(&extracted)?;
    // The shared extractor refuses absolute paths, `..`, writes through symlinks and escaping
    // symlinks, so a hostile archive cannot touch anything outside this folder.
    extract_tar_gz(archive, &extracted)?;
    let payload = find_named(&extracted, entry).ok_or_else(|| {
        Error::storage(format!(
            "The Linux update does not contain {entry}; refusing to install it."
        ))
        .with_action("The release is malformed; report it and install manually.")
    })?;
    chmod_executable(&payload)?;
    let _ = guard.disarm();
    Ok(Staged {
        version: version.to_string(),
        kind: target.kind,
        payload,
        target: target.clone(),
    })
}

fn chmod_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions)?;
    Ok(())
}
