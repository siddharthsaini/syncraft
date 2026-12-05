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

    pub fn user_cache(&self) -> PathBuf {
        self.cache_dir().join("usercache.json")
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

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn secrets_file(&self) -> PathBuf {
        self.root.join("secrets.json")
    }

    pub fn iroh_key_file(&self) -> PathBuf {
        self.root.join("iroh.key")
    }

    pub fn cloud_lock_file(&self) -> PathBuf {
        self.root.join("cloud.lock")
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
        ] {
            std::fs::create_dir_all(&dir).map_err(|e| {
                Error::storage(format!("Could not create {}: {e}", dir.display()))
                    .with_action("Check that the folder is writable, or set SYNCRAFT_DATA_DIR.")
            })?;
        }
        Ok(())
    }
}
