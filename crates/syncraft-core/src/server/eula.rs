//! The Minecraft EULA gate. Syncraft never writes `eula.txt` until the user accepts.

use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::fsutil::atomic_write;

pub const EULA_URL: &str = "https://aka.ms/MinecraftEULA";
pub const EULA_FILE_NAME: &str = "eula.txt";

pub fn eula_path(world_dir: &Path) -> PathBuf {
    world_dir.join(EULA_FILE_NAME)
}

pub fn is_accepted(world_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(eula_path(world_dir)) else {
        return false;
    };
    text.lines().any(|line| {
        let line = line.trim();
        !line.starts_with('#')
            && line
                .split_once('=')
                .map(|(k, v)| {
                    k.trim().eq_ignore_ascii_case("eula") && v.trim().eq_ignore_ascii_case("true")
                })
                .unwrap_or(false)
    })
}

pub fn accept(world_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(world_dir)?;
    let body = format!(
        "# Accepted in Syncraft. The Minecraft EULA is at {EULA_URL}\n# By setting eula=true you agree to the Minecraft EULA.\neula=true\n"
    );
    atomic_write(&eula_path(world_dir), body.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eula_is_only_written_after_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_accepted(dir.path()));
        accept(dir.path()).unwrap();
        assert!(is_accepted(dir.path()));
    }

    #[test]
    fn comments_and_false_do_not_count() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(eula_path(dir.path()), "# eula=true\neula=false\n").unwrap();
        assert!(!is_accepted(dir.path()));
    }
}
