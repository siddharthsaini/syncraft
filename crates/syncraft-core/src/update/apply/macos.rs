//! macOS: the asset is a tar.gz containing a complete `Syncraft.app` bundle.
//!
//! `current_exe()` is `<bundle>/Contents/MacOS/Syncraft`, so the bundle root is three levels up.
//! The archive is extracted beside the bundle (same filesystem), the old bundle is renamed to
//! `.old`, and the new one is moved into place. `rename` preserves modes, symlinks and the
//! ad-hoc code signature; only the quarantine xattr is stripped so Gatekeeper does not re-prompt
//! for a build the user already ran.

use std::path::Path;

use crate::error::{Error, Result};
use crate::jre::extract_tar_gz;

use super::{Staged, find_app_bundle, staging_dir};
use crate::update::install::InstallTarget;
use crate::update::manifest::PlatformAsset;

pub const BUNDLE_ID: &str = "app.syncraft.desktop";

pub fn stage(
    asset: &PlatformAsset,
    archive: &Path,
    target: &InstallTarget,
    version: &str,
) -> Result<Staged> {
    if asset.format != "app.tar.gz" {
        return Err(Error::storage(format!(
            "The macOS update is a {:?} asset; expected an .app.tar.gz.",
            asset.format
        )));
    }
    let bundle = target.bundle.as_deref().ok_or_else(|| {
        Error::storage("This copy of Syncraft does not look like an .app bundle.")
            .with_action("Install the new version from the release page.")
    })?;
    let guard = staging_dir(target, version)?;
    let extracted = guard.path().join("extracted");
    std::fs::create_dir_all(&extracted)?;
    extract_tar_gz(archive, &extracted)?;

    let mut payload = find_app_bundle(&extracted).ok_or_else(|| {
        Error::storage("The macOS update does not contain a Syncraft.app bundle.")
            .with_action("The release is malformed; report it and install manually.")
    })?;

    verify_bundle(&payload)?;
    // Keep the installed bundle's name so the relaunch path and Finder identity stay stable.
    if let (Some(expected), Some(actual)) = (
        bundle.file_name(),
        payload.file_name().map(|name| name.to_os_string()),
    ) && actual != expected
    {
        let renamed = payload.with_file_name(expected);
        std::fs::rename(&payload, &renamed)?;
        payload = renamed;
    }

    // A downloaded archive can carry com.apple.quarantine; the app the user already ran did not.
    // Best-effort: xattr is part of the base system, and a failure only means Gatekeeper may ask.
    let _ = std::process::Command::new("xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&payload)
        .status();
    // Ad-hoc signatures survive the tar round-trip; log (do not fail) if one did not, because
    // the client's trust is the ed25519 manifest, not the OS signature.
    if let Ok(output) = std::process::Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&payload)
        .output()
        && !output.status.success()
    {
        tracing::warn!(
            "the downloaded app bundle's code signature did not verify; the manifest signature is authoritative"
        );
    }

    let _ = guard.disarm();
    Ok(Staged {
        version: version.to_string(),
        kind: target.kind,
        payload,
        target: target.clone(),
    })
}

fn verify_bundle(bundle: &Path) -> Result<()> {
    let plist = bundle.join("Contents/Info.plist");
    let text = std::fs::read_to_string(&plist).map_err(|e| {
        Error::storage(format!(
            "The downloaded app bundle has no readable Info.plist ({}): {e}",
            plist.display()
        ))
    })?;
    if !text.contains(BUNDLE_ID) {
        return Err(Error::storage(format!(
            "The downloaded app bundle is not Syncraft ({BUNDLE_ID} is missing)."
        )));
    }
    let exe = bundle.join("Contents/MacOS/Syncraft");
    if !exe.is_file() {
        return Err(Error::storage(
            "The downloaded app bundle has no Syncraft executable.",
        ));
    }
    Ok(())
}
