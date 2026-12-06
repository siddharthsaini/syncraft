//! Enforce the network invariants in `server.properties` before every start.

use std::path::Path;

use crate::error::{Error, Result};
use crate::fsutil::atomic_write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnforcedProperties {
    pub server_port: u16,
    pub motd: Option<String>,
}

pub fn properties_path(world_dir: &Path) -> std::path::PathBuf {
    world_dir.join("server.properties")
}

/// Read the current `server.properties` into a key/value map, ignoring comments.
pub fn read(world_dir: &Path) -> std::collections::BTreeMap<String, String> {
    let existing = std::fs::read_to_string(properties_path(world_dir)).unwrap_or_default();
    existing
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            line.split_once('=')
                .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        })
        .collect()
}

/// Merge keys into `server.properties`, preserving comments and unrelated settings.
pub fn merge(world_dir: &Path, values: &std::collections::BTreeMap<String, String>) -> Result<()> {
    std::fs::create_dir_all(world_dir)?;
    let path = properties_path(world_dir);
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            lines.push(line.to_string());
            continue;
        }
        let Some((key, _)) = line.split_once('=') else {
            lines.push(line.to_string());
            continue;
        };
        let key = key.trim().to_string();
        if let Some(value) = values.get(&key) {
            if seen.contains(&key) {
                continue;
            }
            seen.push(key.clone());
            lines.push(format!("{key}={value}"));
        } else {
            lines.push(line.to_string());
        }
    }
    for (key, value) in values {
        if !seen.contains(key) {
            lines.push(format!("{key}={value}"));
        }
    }
    let mut text = lines.join("\n");
    text.push('\n');
    atomic_write(&path, text.as_bytes())?;
    Ok(())
}

/// Rewrite only the keys Syncraft owns. Comments and unrelated user settings survive.
pub fn enforce(
    world_dir: &Path,
    server_port: u16,
    motd: Option<&str>,
) -> Result<EnforcedProperties> {
    if server_port == 0 {
        return Err(Error::invalid("Server port must be between 1 and 65535."));
    }
    std::fs::create_dir_all(world_dir)?;
    let path = properties_path(world_dir);
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let desired: &[(&str, String)] = &[
        ("server-ip", "127.0.0.1".to_string()),
        ("server-port", server_port.to_string()),
        ("white-list", "false".to_string()),
        ("enforce-whitelist", "false".to_string()),
    ];
    let motd_desired = motd.map(|m| m.replace(['\n', '\r'], " ").trim().to_string());
    let mut lines: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            lines.push(line.to_string());
            continue;
        }
        let Some((key, _)) = line.split_once('=') else {
            lines.push(line.to_string());
            continue;
        };
        let key = key.trim();
        let replacement = desired
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| {
                if key == "motd" {
                    motd_desired.clone()
                } else {
                    None
                }
            });
        if let Some(value) = replacement {
            if seen.contains(&key) {
                // A duplicate key is ambiguous; keep only the first enforced occurrence.
                continue;
            }
            seen.push(
                desired
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(k, _)| *k)
                    .unwrap_or("motd"),
            );
            lines.push(format!("{key}={value}"));
        } else {
            lines.push(line.to_string());
        }
    }
    for (key, value) in desired {
        if !seen.contains(key) {
            lines.push(format!("{key}={value}"));
        }
    }
    if let Some(motd) = &motd_desired
        && !seen.contains(&"motd")
    {
        lines.push(format!("motd={motd}"));
    }
    let mut text = lines.join("\n");
    text.push('\n');
    atomic_write(&path, text.as_bytes())?;
    Ok(EnforcedProperties {
        server_port,
        motd: motd_desired,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_values_and_keeps_comments() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            properties_path(dir.path()),
            "# my settings\nmotd=Old\nonline-mode=false\nmax-players=10\nserver-port=25565\n",
        )
        .unwrap();
        enforce(dir.path(), 25570, Some("Friends SMP")).unwrap();
        let text = std::fs::read_to_string(properties_path(dir.path())).unwrap();
        assert!(text.contains("# my settings"));
        assert!(text.contains("server-ip=127.0.0.1"));
        assert!(text.contains("server-port=25570"));
        assert!(text.contains("online-mode=false"));
        assert!(text.contains("white-list=false"));
        assert!(text.contains("enforce-whitelist=false"));
        assert!(text.contains("max-players=10"));
        assert!(text.contains("motd=Friends SMP"));
        assert!(!text.contains("online-mode=true"));
    }

    #[test]
    fn creates_file_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        enforce(dir.path(), 25565, None).unwrap();
        let text = std::fs::read_to_string(properties_path(dir.path())).unwrap();
        assert!(text.contains("server-ip=127.0.0.1"));
    }

    #[test]
    fn strips_newlines_from_motd() {
        let dir = tempfile::tempdir().unwrap();
        enforce(dir.path(), 25565, Some("hello\nserver-port=9999")).unwrap();
        let text = std::fs::read_to_string(properties_path(dir.path())).unwrap();
        assert!(text.contains("motd=hello server-port=9999"));
        assert!(!text.contains("\nserver-port=9999\n"));
    }
}
