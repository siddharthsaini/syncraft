//! Staging and atomically swapping an installed copy.
//!
//! The rules are the same on every OS:
//! 1. extract/copy the new build **next to** the install (same filesystem, so the rename is
//!    atomic and never copies across devices);
//! 2. write a journal describing the two renames;
//! 3. rename the old build to `.old`, then the new one into place;
//! 4. spawn the new process, keeping `.old` until the next successful `Core::load`.
//!
//! A crash between steps 3 and 4 is recovered from the journal at the next start: if the target
//! is missing and `.old` exists, `.old` is renamed back. A failed spawn rolls back immediately.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil::atomic_write;
use crate::paths::DataPaths;

use super::install::{InstallKind, InstallTarget, RelaunchPlan, Relauncher};
use super::manifest::PlatformAsset;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as platform;

/// A prepared replacement: the new executable (or `.app` bundle) already sits on the same
/// filesystem as the install and is ready to rename into place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub version: String,
    pub kind: InstallKind,
    /// The new executable (Windows/Linux) or `.app` bundle (macOS).
    pub payload: PathBuf,
    pub target: InstallTarget,
}

#[derive(Debug, Serialize, Deserialize)]
struct SwapJournal {
    target: PathBuf,
    old: PathBuf,
    payload: PathBuf,
    version: String,
}

/// Extract/copy the downloaded asset beside the install. Called while hosting continues, so a
/// bad archive fails before anything is stopped.
pub fn stage(
    asset: &PlatformAsset,
    archive: &Path,
    target: &InstallTarget,
    version: &str,
) -> Result<Staged> {
    if !target.kind.self_updatable() {
        return Err(Error::storage(format!(
            "This Syncraft is {} installed, so it cannot replace itself.",
            target.kind.label()
        ))
        .with_action("Open the release page and install the new version the same way you installed this one."));
    }
    platform::stage(asset, archive, target, version)
}

/// Rename the old build away and the staged one into place. Returns the executable to launch.
pub fn swap(staged: &Staged, paths: &DataPaths) -> Result<PathBuf> {
    let target = staged.target.replace_path().to_path_buf();
    let old = staged.target.old_path();
    let journal = SwapJournal {
        target: target.clone(),
        old: old.clone(),
        payload: staged.payload.clone(),
        version: staged.version.clone(),
    };
    // The journal is written before the first rename. If the process dies after this point, the
    // next start restores the old build.
    atomic_write(
        &paths.update_swap_journal(),
        &serde_json::to_vec_pretty(&journal)?,
    )?;

    if old.exists() {
        remove_path(&old)?;
    }
    if target.exists() {
        std::fs::rename(&target, &old).map_err(|e| {
            Error::storage(format!(
                "Could not move the current Syncraft aside ({}): {e}",
                target.display()
            ))
            .with_action("Check that the Syncraft folder is writable, then try again.")
        })?;
    }

    if let Err(err) = std::fs::rename(&staged.payload, &target) {
        // Put the old build back immediately; the app keeps running from it.
        if old.exists() && !target.exists() {
            let _ = std::fs::rename(&old, &target);
        }
        let _ = std::fs::remove_file(paths.update_swap_journal());
        return Err(Error::storage(format!(
            "Could not put the new Syncraft in place ({}): {err}",
            target.display()
        ))
        .with_action("The current version is still installed. Try again."));
    }

    Ok(staged.target.exe.clone())
}

/// Undo a completed swap after the relauncher failed. The current process keeps running from
/// the old build, so the install must go back to it.
pub fn rollback(staged: &Staged) {
    let target = staged.target.replace_path();
    let old = staged.target.old_path();
    if old.exists() {
        let _ = remove_path(target);
        if let Err(err) = std::fs::rename(&old, target) {
            tracing::error!(%err, "could not restore the previous Syncraft after a failed relaunch");
        }
    }
}

pub fn relaunch(relauncher: &dyn Relauncher, staged: &Staged, wait_pid: u32) -> Result<()> {
    relauncher.relaunch(&RelaunchPlan {
        exe: staged.target.exe.clone(),
        bundle: staged.target.bundle.clone(),
        wait_pid,
    })
}

/// Remove the journal after a spawn succeeded: the new build is running, and `.old` is only
/// housekeeping for the next start.
pub fn clear_journal(paths: &DataPaths) {
    let _ = std::fs::remove_file(paths.update_swap_journal());
}

/// The startup half of crash safety. If the previous process died mid-swap, restore whichever
/// build is still present, then drop the journal. Called before `Core::load` succeeds in the
/// sense that no fallible startup step remains after it.
pub fn recover_interrupted_swap(paths: &DataPaths) {
    let journal_path = paths.update_swap_journal();
    let Ok(text) = std::fs::read_to_string(&journal_path) else {
        return;
    };
    let journal: SwapJournal = match serde_json::from_str(&text) {
        Ok(journal) => journal,
        Err(err) => {
            tracing::warn!(error = %err, "ignoring a corrupt update swap journal");
            let _ = std::fs::remove_file(&journal_path);
            return;
        }
    };
    if !journal.target.exists() && journal.old.exists() {
        if let Some(parent) = journal.target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::rename(&journal.old, &journal.target) {
            Ok(()) => tracing::warn!(
                version = %journal.version,
                "recovered the previous Syncraft after an interrupted update"
            ),
            Err(err) => tracing::error!(
                %err,
                version = %journal.version,
                "could not recover the previous Syncraft after an interrupted update"
            ),
        }
    }
    let _ = remove_path(&journal.payload);
    let _ = std::fs::remove_file(&journal_path);
}

/// Called at the end of a successful `Core::load`: remove `.old` and stale staging folders. The
/// new build is known to start, so the previous copy is no longer needed.
pub fn finalize_install_startup(paths: &DataPaths, target: &InstallTarget) {
    recover_interrupted_swap(paths);
    let current = target.replace_path();
    let old = target.old_path();
    if current.exists() && old.exists() {
        match remove_path(&old) {
            Ok(()) => {
                tracing::info!("removed the previous Syncraft copy after a successful update")
            }
            Err(err) => tracing::warn!(%err, "could not remove the previous Syncraft copy"),
        }
    }
    cleanup_staging(target);
    let _ = std::fs::remove_dir_all(paths.update_downloads_dir());
}

fn cleanup_staging(target: &InstallTarget) {
    let Some(parent) = stage_parent(target) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".syncraft-update-") {
            let _ = remove_path(&entry.path());
        }
    }
}

fn stage_parent(target: &InstallTarget) -> Option<&Path> {
    target
        .bundle
        .as_deref()
        .and_then(Path::parent)
        .or_else(|| target.exe.parent())
}

fn remove_path(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path)?,
        Ok(_) => std::fs::remove_file(path)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    Ok(())
}

/// A staging folder beside the install. Same filesystem, so the final rename is atomic; the
/// leading dot and prefix let startup remove leftovers.
fn staging_dir(target: &InstallTarget, version: &str) -> Result<PathBuf> {
    let parent = stage_parent(target).ok_or_else(|| {
        Error::storage("Could not find the folder Syncraft is installed in.")
            .with_action("Install Syncraft somewhere writable, then try again.")
    })?;
    let safe: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let dir = parent.join(format!(".syncraft-update-{safe}"));
    // Never mix a new extraction with leftovers from an interrupted one (which could otherwise
    // leave extra files in a bundle that is about to be swapped in).
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Throw away a staged payload that will never be applied (skipped, superseded or after a
/// failed apply). Startup cleanup catches anything left behind by a crash.
pub fn discard(staged: &Staged) {
    let _ = remove_path(&staged.payload);
    let mut current = staged.payload.parent();
    for _ in 0..4 {
        let Some(path) = current else { break };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.starts_with(".syncraft-update-") {
            let _ = remove_path(path);
            break;
        }
        current = path.parent();
    }
}

/// Find `name` anywhere in an extracted tree (release archives usually have a single top folder).
#[cfg(target_os = "linux")]
fn find_named(root: &Path, name: &str) -> Option<PathBuf> {
    walkdir::WalkDir::new(root)
        .max_depth(3)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .find(|entry| entry.file_type().is_file() && entry.file_name() == name)
        .map(|entry| entry.into_path())
}

/// Find an extracted `.app` bundle.
#[cfg(target_os = "macos")]
fn find_app_bundle(root: &Path) -> Option<PathBuf> {
    walkdir::WalkDir::new(root)
        .max_depth(2)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .find(|entry| {
            entry.file_type().is_dir()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "app")
        })
        .map(|entry| entry.into_path())
}
