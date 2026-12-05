//! The repository files every Syncraft world carries.

use std::path::Path;

use crate::error::Result;
use crate::fsutil::atomic_write;
use crate::models::{GITATTRIBUTES, GITIGNORE};

pub const SYNCRAFT_TOML: &str = "syncraft.toml";
pub const LOCK_FILE: &str = "host.lock.json";

/// Write `.gitattributes` and `.gitignore` when a repo is being initialized. Existing files are
/// left alone so a host's additions survive.
pub fn ensure_repo_files(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let attributes = dir.join(".gitattributes");
    if !attributes.exists() {
        atomic_write(&attributes, GITATTRIBUTES.as_bytes())?;
    }
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        atomic_write(&ignore, GITIGNORE.as_bytes())?;
    }
    Ok(())
}
