//! The updater's own small state file (`<data>/update/state.json`).
//!
//! It deliberately does not live in `DeviceConfig`: `Core::save_config` replaces the whole
//! in-memory config with the UI's copy, so a field written by the core could be overwritten by a
//! stale UI snapshot. Only the user's `auto_update_check` toggle belongs in the config.

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::fsutil::atomic_write;
use crate::paths::DataPaths;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UpdateStateFile {
    /// An optional version the user asked Syncraft not to offer again.
    #[serde(default)]
    pub skipped_version: Option<String>,
    /// Replay protection: a manifest older than this is rejected.
    #[serde(default)]
    pub last_manifest_published_at: Option<String>,
    /// HTTP ETag of the last accepted manifest, for conditional checks.
    #[serde(default)]
    pub last_etag: Option<String>,
    /// The last accepted `min_supported_version`, so an offline launch still knows a forced
    /// update is required.
    #[serde(default)]
    pub min_supported_version: Option<String>,
    #[serde(default)]
    pub last_checked: Option<String>,
    /// The last accepted version/notes, so the forced modal can explain itself while offline.
    #[serde(default)]
    pub cached_version: Option<String>,
    #[serde(default)]
    pub cached_notes: Option<String>,
    #[serde(default)]
    pub cached_notes_url: Option<String>,
    /// Whether the cached forced state came from a manifest that has a usable platform asset.
    #[serde(default)]
    pub cached_forced: bool,
}

impl UpdateStateFile {
    /// A missing or corrupt file is not fatal: the updater simply starts fresh.
    pub fn load(paths: &DataPaths) -> Self {
        let path = paths.update_state_file();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str(&text) {
            Ok(state) => state,
            Err(err) => {
                tracing::warn!(error = %err, "ignoring a corrupt update state file");
                Self::default()
            }
        }
    }

    pub fn save(&self, paths: &DataPaths) -> Result<()> {
        let text = serde_json::to_vec_pretty(self)?;
        atomic_write(&paths.update_state_file(), &text)
    }
}
