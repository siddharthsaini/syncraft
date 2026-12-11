//! Network side of the updater: fetch and verify the signed manifest, then the release asset.
//!
//! The signature is verified over the exact bytes **before** they are parsed. Downloads reuse
//! [`HttpClient::download`] so transient failures retry and the SHA-256 is checked before the
//! file is moved into place.

use std::path::Path;

use chrono::Utc;
use ed25519_dalek::VerifyingKey;
use futures_util::StreamExt;
use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_NONE_MATCH};

use crate::error::{Error, Result};
use crate::http::{Checksum, HttpClient, ProgressCallback};

use super::manifest::{MAX_ASSET_BYTES, MAX_MANIFEST_BYTES, Manifest, PlatformAsset};
use super::verify::verify_manifest;

const MAX_SIGNATURE_BYTES: u64 = 4 * 1024;

pub enum ManifestFetch {
    /// The server answered `304 Not Modified`; the cached manifest is still current.
    NotModified,
    Fresh {
        manifest: Manifest,
        etag: Option<String>,
    },
}

/// The detached signature lives next to the manifest: `latest.json.sig`.
pub fn signature_url(manifest_url: &str) -> String {
    format!("{manifest_url}.sig")
}

/// Fetch `latest.json`, then `latest.json.sig`, verify the signature over the manifest bytes, and
/// only then parse and validate the manifest.
pub async fn fetch_manifest(
    http: &HttpClient,
    manifest_url: &str,
    keys: &[VerifyingKey],
    etag: Option<&str>,
) -> Result<ManifestFetch> {
    if !http.allows_update_url(manifest_url) {
        return Err(Error::network(
            "The update manifest URL is not an allowed HTTPS GitHub address.",
        ));
    }
    let mut request = http.raw().get(manifest_url);
    if let Some(etag) = etag.filter(|value| !value.trim().is_empty()) {
        request = request.header(IF_NONE_MATCH, etag);
    }
    let response = request.send().await?;
    if response.status() == StatusCode::NOT_MODIFIED {
        return Ok(ManifestFetch::NotModified);
    }
    let response = ensure_success(response).await?;
    let response_etag = response
        .headers()
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = read_limited(response, MAX_MANIFEST_BYTES, "update manifest").await?;

    let signature = fetch_signature(http, &signature_url(manifest_url)).await?;
    verify_manifest(keys, &bytes, &signature)?;

    // Only now may the bytes be interpreted.
    let manifest = Manifest::parse_with(&bytes, http.update_allows_http())?;
    Ok(ManifestFetch::Fresh {
        manifest,
        etag: response_etag,
    })
}

async fn fetch_signature(http: &HttpClient, url: &str) -> Result<Vec<u8>> {
    if !http.allows_update_url(url) {
        return Err(Error::network(
            "The update signature URL is not an allowed HTTPS GitHub address.",
        ));
    }
    let response = http.raw().get(url).send().await?;
    let response = ensure_success(response).await?;
    read_limited(response, MAX_SIGNATURE_BYTES, "update signature").await
}

async fn ensure_success(response: reqwest::Response) -> Result<reqwest::Response> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    Err(crate::http::http_status_error(status, &body).with_action(
        "Check your connection; if the release was just published, try again in a minute.",
    ))
}

async fn read_limited(response: reqwest::Response, limit: u64, what: &str) -> Result<Vec<u8>> {
    if let Some(length) = response.content_length()
        && length > limit
    {
        return Err(Error::network(format!(
            "The {what} is too large; refusing it."
        )));
    }
    let mut out = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| Error::network(format!("Download interrupted: {e}")))?;
        if out.len() as u64 + chunk.len() as u64 > limit {
            return Err(Error::network(format!(
                "The {what} is too large; refusing it."
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Download and verify a release asset to `destination`. The manifest's hash is checked before
/// the file is moved into place; the declared size and an absolute cap are checked afterwards
/// (the manifest is signed, so a lying size is only possible for a server that also fails the
/// hash check).
pub async fn download_asset(
    http: &HttpClient,
    asset: &PlatformAsset,
    destination: &Path,
    progress: Option<ProgressCallback>,
) -> Result<()> {
    if !http.allows_update_url(&asset.url) {
        return Err(Error::network(
            "The update download is not hosted on an allowed HTTPS GitHub address.",
        ));
    }
    if asset.size > MAX_ASSET_BYTES {
        return Err(Error::network(
            "The update download is larger than Syncraft will accept.",
        ));
    }
    let limit = if asset.size > 0 {
        asset.size.min(MAX_ASSET_BYTES)
    } else {
        MAX_ASSET_BYTES
    };
    let checksum = Checksum::Sha256(asset.sha256.clone());
    http.download_with_limit(
        &asset.url,
        destination,
        Some(checksum),
        progress,
        Some(limit),
    )
    .await?;
    let actual = tokio::fs::metadata(destination).await?.len();
    if actual == 0 {
        let _ = tokio::fs::remove_file(destination).await;
        return Err(Error::network("The update download was empty."));
    }
    if actual > MAX_ASSET_BYTES {
        let _ = tokio::fs::remove_file(destination).await;
        return Err(Error::network(
            "The update download is larger than Syncraft will accept.",
        ));
    }
    if asset.size > 0 && actual != asset.size {
        let _ = tokio::fs::remove_file(destination).await;
        return Err(Error::network(format!(
            "The update download is the wrong size (expected {} bytes, got {actual}).",
            asset.size
        )));
    }
    Ok(())
}

/// `2026-…` timestamps for the artifact and state file.
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
