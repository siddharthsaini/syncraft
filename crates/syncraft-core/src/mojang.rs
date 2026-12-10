//! Mojang's public version manifest and vanilla server downloads.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::error::{Error, Result};
use crate::fsutil::atomic_write;
use crate::http::{Checksum, HttpClient, ProgressCallback};
use crate::models::VersionEntry;
use crate::paths::DataPaths;

pub const VERSION_MANIFEST_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

#[derive(Debug, Clone, Deserialize)]
struct Manifest {
    #[serde(default)]
    latest: Latest,
    versions: Vec<ManifestVersion>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Latest {
    #[serde(default)]
    release: String,
    #[serde(default)]
    snapshot: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ManifestVersion {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    url: String,
    #[serde(default)]
    release_time: String,
    #[serde(default)]
    sha1: String,
    #[serde(default)]
    compliance_level: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VersionJson {
    pub id: String,
    #[serde(rename = "javaVersion", default)]
    pub java_version: Option<JavaVersion>,
    #[serde(default)]
    pub downloads: VersionDownloads,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JavaVersion {
    #[serde(rename = "majorVersion")]
    pub major_version: u32,
    #[serde(rename = "component", default)]
    pub component: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct VersionDownloads {
    #[serde(default)]
    pub server: Option<DownloadInfo>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct DownloadInfo {
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDetails {
    pub id: String,
    pub java_major: u32,
    pub server: DownloadInfo,
}

#[derive(Debug, Clone)]
pub struct VersionsResult {
    pub versions: Vec<VersionEntry>,
    pub latest_release: String,
    pub latest_snapshot: String,
    pub from_cache: bool,
}

#[derive(Clone)]
pub struct MojangClient {
    http: HttpClient,
    paths: DataPaths,
    manifest_url: String,
}

impl MojangClient {
    pub fn new(http: HttpClient, paths: DataPaths) -> Self {
        Self {
            http,
            paths,
            manifest_url: VERSION_MANIFEST_URL.to_string(),
        }
    }

    /// Point the client at a different manifest. Production leaves this at Mojang's official
    /// URL; tests and offline mirrors use it.
    pub fn with_manifest_url(mut self, url: impl Into<String>) -> Self {
        self.manifest_url = url.into();
        self
    }

    pub async fn versions(&self, include_snapshots: bool) -> Result<VersionsResult> {
        let (manifest, from_cache) = self.manifest().await?;
        let latest_release = manifest.latest.release.clone();
        let latest_snapshot = manifest.latest.snapshot.clone();
        let versions = manifest
            .versions
            .into_iter()
            .filter(|v| include_snapshots || v.kind == "release")
            .map(|v| VersionEntry {
                id: v.id,
                kind: v.kind,
                release_time: v.release_time,
                url: v.url,
            })
            .collect();
        Ok(VersionsResult {
            versions,
            latest_release,
            latest_snapshot,
            from_cache,
        })
    }

    async fn manifest(&self) -> Result<(Manifest, bool)> {
        match self.http.get_json::<Manifest>(&self.manifest_url).await {
            Ok(manifest) => {
                let text = serde_json::to_vec(&ManifestCache {
                    versions: manifest
                        .versions
                        .iter()
                        .map(|v| CachedVersion {
                            id: v.id.clone(),
                            kind: v.kind.clone(),
                            url: v.url.clone(),
                            release_time: v.release_time.clone(),
                            sha1: v.sha1.clone(),
                            compliance_level: v.compliance_level,
                        })
                        .collect(),
                })?;
                atomic_write(&self.paths.manifest_cache(), &text)?;
                Ok((manifest, false))
            }
            Err(network_error) => {
                let cache = tokio::fs::read(self.paths.manifest_cache())
                    .await
                    .map_err(|_| {
                        network_error.clone().with_action(
                            "Connect to the internet once to download the Minecraft version list.",
                        )
                    })?;
                let cached: ManifestCache = serde_json::from_slice(&cache).map_err(|e| {
                    Error::storage(format!("The cached Minecraft version list is corrupt: {e}"))
                })?;
                tracing::warn!("Minecraft manifest unavailable; using cached version list");
                let manifest = Manifest {
                    latest: Latest::default(),
                    versions: cached
                        .versions
                        .into_iter()
                        .map(|v| ManifestVersion {
                            id: v.id,
                            kind: v.kind,
                            url: v.url,
                            release_time: v.release_time,
                            sha1: v.sha1,
                            compliance_level: v.compliance_level,
                        })
                        .collect(),
                };
                Ok((manifest, true))
            }
        }
    }

    pub async fn version_details(&self, id: &str) -> Result<VersionDetails> {
        let (manifest, _) = self.manifest().await?;
        let entry = manifest
            .versions
            .iter()
            .find(|v| v.id == id)
            .ok_or_else(|| {
                Error::invalid(format!(
                    "Minecraft version {id} is not in the official list."
                ))
            })?;
        let version: VersionJson = match self.http.get_json(&entry.url).await {
            Ok(version) => {
                let bytes = serde_json::to_vec(&version)?;
                atomic_write(&self.paths.version_json(id), &bytes)?;
                version
            }
            Err(err) => {
                let cached = tokio::fs::read(self.paths.version_json(id))
                    .await
                    .map_err(|_| {
                        err.with_action(
                            "Pick a version that has already been downloaded, or go online.",
                        )
                    })?;
                serde_json::from_slice(&cached).map_err(|e| {
                    Error::storage(format!("Cached version metadata is corrupt: {e}"))
                })?
            }
        };
        let server = version.downloads.server.ok_or_else(|| {
            Error::not_ready(format!(
                "Minecraft {id} has no official server download. Syncraft only supports versions with a vanilla server."
            ))
        })?;
        let major = version.java_version.map(|j| j.major_version).unwrap_or(8);
        Ok(VersionDetails {
            id: version.id,
            java_major: major,
            server,
        })
    }

    /// Return the cached vanilla server jar, downloading and verifying it when needed.
    pub async fn ensure_server_jar(
        &self,
        id: &str,
        progress: Option<ProgressCallback>,
    ) -> Result<(PathBuf, VersionDetails)> {
        let details = self.version_details(id).await?;
        let dest = self.paths.jar(id);
        if dest.exists() {
            if Checksum::Sha1(details.server.sha1.clone())
                .verify(&dest)
                .is_ok()
            {
                if let Some(cb) = &progress {
                    cb(details.server.size, Some(details.server.size));
                }
                return Ok((dest, details));
            }
            tracing::warn!("cached server jar checksum mismatch; re-downloading");
            let _ = tokio::fs::remove_file(&dest).await;
        }
        self.http
            .download(
                &details.server.url,
                &dest,
                Some(Checksum::Sha1(details.server.sha1.clone())),
                progress,
            )
            .await?;
        Ok((dest, details))
    }
}

#[derive(Serialize, Deserialize)]
struct ManifestCache {
    versions: Vec<CachedVersion>,
}

#[derive(Serialize, Deserialize)]
struct CachedVersion {
    id: String,
    kind: String,
    url: String,
    release_time: String,
    sha1: String,
    compliance_level: u32,
}

/// Map a version's required Java major to a Temurin major this platform can actually run.
/// Temurin has no JRE 8 for Apple Silicon, so Java 8 maps to 11 there, for example.
pub fn temurin_major_for(os: &str, arch: &str, requested: u32) -> u32 {
    if os == "mac" && arch == "aarch64" && requested <= 8 {
        return 11;
    }
    match requested {
        0..=10 => 8,
        11..=16 => {
            if requested == 11 {
                11
            } else {
                17
            }
        }
        17..=20 => {
            if requested == 17 {
                17
            } else {
                21
            }
        }
        21..=24 => 21,
        _ => 25,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{
      "latest": {"release": "1.21.4", "snapshot": "25w02a"},
      "versions": [
        {"id":"25w02a","type":"snapshot","url":"https://example.invalid/snap.json","time":"2025-01-08T12:00:00+00:00","releaseTime":"2025-01-08T12:00:00+00:00"},
        {"id":"1.21.4","type":"release","url":"https://example.invalid/v.json","time":"2024-12-03T10:00:00+00:00","releaseTime":"2024-12-03T10:00:00+00:00"}
      ]
    }"#;

    #[test]
    fn parses_manifest_and_filters_snapshots() {
        let manifest: Manifest = serde_json::from_str(MANIFEST).unwrap();
        let all: Vec<_> = manifest
            .versions
            .iter()
            .filter(|v| v.kind != "release")
            .collect();
        assert_eq!(all.len(), 1);
        assert_eq!(
            manifest
                .versions
                .iter()
                .filter(|v| v.kind == "release")
                .count(),
            1
        );
    }

    #[test]
    fn parses_version_without_java_as_eight() {
        let json = r#"{"id":"1.8.9","downloads":{"server":{"sha1":"abc","size":123,"url":"https://example.invalid/server.jar"}}}"#;
        let v: VersionJson = serde_json::from_str(json).unwrap();
        assert_eq!(v.java_version.map(|j| j.major_version).unwrap_or(8), 8);
    }

    #[test]
    fn parses_java_version() {
        let json = r#"{"id":"1.21.4","javaVersion":{"component":"java-runtime-delta","majorVersion":21},"downloads":{"server":{"sha1":"abc","size":123,"url":"https://example.invalid/server.jar"}}}"#;
        let v: VersionJson = serde_json::from_str(json).unwrap();
        assert_eq!(v.java_version.unwrap().major_version, 21);
    }

    #[test]
    fn maps_temurin_majors() {
        assert_eq!(temurin_major_for("mac", "aarch64", 8), 11);
        assert_eq!(temurin_major_for("linux", "x64", 8), 8);
        assert_eq!(temurin_major_for("windows", "x64", 16), 17);
        assert_eq!(temurin_major_for("linux", "aarch64", 19), 21);
        assert_eq!(temurin_major_for("linux", "x64", 24), 21);
        assert_eq!(temurin_major_for("linux", "x64", 25), 25);
    }
}
