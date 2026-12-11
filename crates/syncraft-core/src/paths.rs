//! Filesystem layout for Syncraft's per-device data.

use std::path::{Path, PathBuf};

use directories::BaseDirs;

use crate::error::{Error, Result};

/// All paths owned by Syncraft. Tests can construct this directly with [`DataPaths::at`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPaths {
    root: PathBuf,
}

impl DataPaths {
    /// Resolve the platform data directory, honouring `SYNCRAFT_DATA_DIR` for testing and
    /// portable installs.
    pub fn discover() -> Result<Self> {
        if let Some(path) = std::env::var_os("SYNCRAFT_DATA_DIR").filter(|p| !p.is_empty()) {
            return Ok(Self::at(PathBuf::from(path)));
        }
        let base = BaseDirs::new().ok_or_else(|| {
            Error::storage("Could not determine a data folder for this user.")
                .with_action("Set SYNCRAFT_DATA_DIR to a writable folder.")
        })?;
        Ok(Self::at(base.data_dir().join("syncraft")))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn app_config_file(&self) -> PathBuf {
        self.root.join("app.toml")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    pub fn manifest_cache(&self) -> PathBuf {
        self.cache_dir().join("manifest.json")
    }

    pub fn jars_dir(&self) -> PathBuf {
        self.cache_dir().join("jars")
    }

    pub fn jar(&self, version: &str) -> PathBuf {
        self.jars_dir().join(format!("{version}.jar"))
    }

    pub fn jre_dir(&self) -> PathBuf {
        self.cache_dir().join("jre")
    }

    pub fn jre(&self, major: u32) -> PathBuf {
        self.jre_dir().join(major.to_string())
    }

    pub fn versions_dir(&self) -> PathBuf {
        self.cache_dir().join("versions")
    }

    pub fn version_json(&self, version: &str) -> PathBuf {
        self.versions_dir().join(format!("{version}.json"))
    }

    pub fn worlds_dir(&self) -> PathBuf {
        self.root.join("worlds")
    }

    pub fn world_dir(&self, repo_name: &str) -> PathBuf {
        self.worlds_dir().join(repo_name)
    }

    pub fn index_file(&self) -> PathBuf {
        self.root.join("worlds.json")
    }

    /// Core-owned updater bookkeeping (`state.json`, staged downloads and the swap journal). It
    /// is separate from `config.toml` because the UI may overwrite the config at any time.
    pub fn update_dir(&self) -> PathBuf {
        self.root.join("update")
    }

    pub fn update_state_file(&self) -> PathBuf {
        self.update_dir().join("state.json")
    }

    pub fn update_downloads_dir(&self) -> PathBuf {
        self.update_dir().join("downloads")
    }

    /// Written before a binary/bundle swap and read at the next start, so a crash between the
    /// two renames restores the previous install.
    pub fn update_swap_journal(&self) -> PathBuf {
        self.update_dir().join("swap.json")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// Owner-only fallback for the session envelope when the OS keychain is unavailable.
    pub fn secrets_file(&self) -> PathBuf {
        self.root.join("secrets.json")
    }

    /// Pre-v2 fallback for the invitation OAuth token. Read once during migration into
    /// [`secrets_file`](Self::secrets_file), then removed.
    pub fn invite_secrets_file(&self) -> PathBuf {
        self.root.join("invite_secrets.json")
    }

    pub fn iroh_key_file(&self) -> PathBuf {
        self.root.join("iroh.key")
    }

    pub fn cloud_lock_file(&self) -> PathBuf {
        self.root.join("cloud.lock")
    }

    /// Key for the always-on invite endpoint, kept separate from the hosting identity so the two
    /// iroh endpoints can coexist without fighting over the same node id.
    pub fn invite_key_file(&self) -> PathBuf {
        self.root.join("invite.key")
    }

    /// Outstanding invite tickets this device issued. Host-only; never synced.
    pub fn outgoing_invites_file(&self) -> PathBuf {
        self.root.join("outgoing_invites.json")
    }

    /// Invite requests this device fetched from a friend's link. Never synced.
    pub fn incoming_invites_file(&self) -> PathBuf {
        self.root.join("incoming_invites.json")
    }

    /// Create all directories needed by a fresh install.
    pub fn ensure(&self) -> Result<()> {
        for dir in [
            self.root.clone(),
            self.cache_dir(),
            self.jars_dir(),
            self.jre_dir(),
            self.versions_dir(),
            self.worlds_dir(),
            self.logs_dir(),
            self.update_dir(),
            self.update_downloads_dir(),
        ] {
            std::fs::create_dir_all(&dir).map_err(|e| {
                Error::storage(format!("Could not create {}: {e}", dir.display()))
                    .with_action("Check that the folder is writable, or set SYNCRAFT_DATA_DIR.")
            })?;
        }
        Ok(())
    }
}
