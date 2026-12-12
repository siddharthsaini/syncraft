//! The signed update manifest (`latest.json`, schema 1) and its validation.
//!
//! The manifest is only parsed after its signature has been verified, and then every field that
//! decides whether (and how) an update runs is validated here: the schema, the channel, the
//! semantic versions, the RFC 3339 timestamp, and every platform asset's URL, hash and size.

use std::collections::BTreeMap;

use chrono::{DateTime, FixedOffset};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The only manifest schema this build understands.
pub const MANIFEST_SCHEMA: u32 = 1;
/// The only channel acted on. Pre-releases never reach stable users because `releases/latest`
/// skips them, and a manifest that claims another channel is ignored.
pub const STABLE_CHANNEL: &str = "stable";
/// A manifest is a few kilobytes; anything larger is not ours.
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
/// A release asset is a desktop app, not a game; refuse anything absurd before downloading.
pub const MAX_ASSET_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub schema: u32,
    pub channel: String,
    pub version: String,
    pub published_at: String,
    #[serde(default)]
    pub mandatory: bool,
    #[serde(default)]
    pub min_supported_version: Option<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub notes_url: Option<String>,
    #[serde(default)]
    pub platforms: BTreeMap<String, PlatformAsset>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlatformAsset {
    pub url: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub format: String,
    /// The executable's path inside a `tar.gz` (Linux). Ignored by the other formats.
    #[serde(default)]
    pub entry: Option<String>,
}

impl Manifest {
    /// Parse already-verified bytes. Callers must verify the signature first; this function is
    /// deliberately not reachable without the bytes having passed [`crate::update::verify`].
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Self::parse_with(bytes, false)
    }

    /// `allow_http` exists only for the local wiremock seam; production always passes `false`
    /// and `HttpClient::for_updates` is HTTPS-only as a second line of defence.
    pub fn parse_with(bytes: &[u8], allow_http: bool) -> Result<Self> {
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(Error::network(
                "The update manifest is unreasonably large; refusing it.",
            ));
        }
        let manifest: Self = serde_json::from_slice(bytes).map_err(|e| {
            Error::network(format!("The update manifest is not valid JSON: {e}"))
                .with_action("The release is malformed; report it or wait for a fixed release.")
        })?;
        manifest.validate_with(allow_http)?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_with(false)
    }

    pub fn validate_with(&self, allow_http: bool) -> Result<()> {
        if self.schema != MANIFEST_SCHEMA {
            return Err(Error::network(format!(
                "This update manifest uses schema {} but this Syncraft understands schema {MANIFEST_SCHEMA}.",
                self.schema
            ))
            .with_action("Update Syncraft manually, or wait for a release that targets your version."));
        }
        if self.channel.trim().is_empty() {
            return Err(Error::network("The update manifest has no channel."));
        }
        let version = self.version()?;
        self.published_at()?;
        if let Some(minimum) = self.min_supported()?
            && minimum.cmp_precedence(&version).is_gt()
        {
            return Err(Error::network(format!(
                "The update manifest says v{minimum} is the minimum supported version but offers v{version}."
            )));
        }
        if let Some(url) = &self.notes_url {
            let parsed = reqwest::Url::parse(url).map_err(|_| {
                Error::network("The update notes link is not a valid HTTPS URL; refusing it.")
            })?;
            if parsed.scheme() != "https"
                || parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || !matches!(parsed.port(), None | Some(443))
            {
                return Err(Error::network(
                    "The update notes link is not a valid HTTPS URL; refusing it.",
                ));
            }
        }
        for (platform, asset) in &self.platforms {
            let parsed = reqwest::Url::parse(&asset.url).map_err(|_| {
                Error::network(format!(
                    "The {platform} update URL is not valid; refusing it."
                ))
            })?;
            let scheme_ok = parsed.scheme() == "https" || (allow_http && parsed.scheme() == "http");
            if !scheme_ok
                || parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(Error::network(format!(
                    "The {platform} update is not served over HTTPS; refusing it."
                )));
            }
            if asset.sha256.len() != 64 || !asset.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(Error::network(format!(
                    "The {platform} update has no valid SHA-256 hash; refusing it."
                )));
            }
            if asset.size > MAX_ASSET_BYTES {
                return Err(Error::network(format!(
                    "The {platform} update is larger than Syncraft will download."
                )));
            }
            if asset.format.trim().is_empty() {
                return Err(Error::network(format!(
                    "The {platform} update has no format; refusing it."
                )));
            }
            if asset.format == "tar.gz"
                && !asset.entry.as_deref().is_some_and(|entry| {
                    crate::fsutil::safe_relative_path(std::path::Path::new(entry))
                })
            {
                return Err(Error::network(format!(
                    "The {platform} update is a tar archive with no valid entry point; refusing it."
                )));
            }
        }
        Ok(())
    }

    pub fn version(&self) -> Result<Version> {
        Version::parse(self.version.trim()).map_err(|e| {
            Error::network(format!(
                "The update manifest has an invalid version ({:?}): {e}",
                self.version
            ))
        })
    }

    pub fn published_at(&self) -> Result<DateTime<FixedOffset>> {
        DateTime::parse_from_rfc3339(self.published_at.trim()).map_err(|e| {
            Error::network(format!(
                "The update manifest has an invalid published_at ({:?}): {e}",
                self.published_at
            ))
        })
    }

    pub fn min_supported(&self) -> Result<Option<Version>> {
        match self.min_supported_version.as_deref().map(str::trim) {
            None | Some("") => Ok(None),
            Some(value) => Version::parse(value).map(Some).map_err(|e| {
                Error::network(format!(
                    "The update manifest has an invalid min_supported_version ({value:?}): {e}"
                ))
            }),
        }
    }

    pub fn notes_or_default(&self) -> String {
        let notes = self.notes.trim();
        if notes.is_empty() {
            format!(
                "Syncraft {} is available. It includes the latest fixes and improvements.",
                self.version
            )
        } else {
            notes.to_string()
        }
    }

    /// The manifest key for the platform this build runs on. Unknown platforms get a stable key
    /// so the manifest can still be inspected (there will simply be no asset for them).
    pub fn platform_key() -> &'static str {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            "windows-x86_64"
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            "macos-aarch64"
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            "macos-x86_64"
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            "linux-x86_64"
        }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        {
            "linux-aarch64"
        }
        #[cfg(not(any(
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
        )))]
        {
            "unsupported"
        }
    }

    pub fn asset(&self, platform: &str) -> Option<&PlatformAsset> {
        self.platforms.get(platform)
    }

    pub fn platform_asset(&self) -> Option<&PlatformAsset> {
        self.asset(Self::platform_key())
    }
}
