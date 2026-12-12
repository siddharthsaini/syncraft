//! Shared HTTP and streaming-download plumbing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{ACCEPT, USER_AGENT};
use reqwest::{Client, Method, Response, StatusCode};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::error::{Error, Result};

pub const USER_AGENT_VALUE: &str = "siddharthsaini/syncraft";
/// Cap non-success HTTP response bodies so large HTML error pages cannot exhaust memory.
const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;
const MAX_ERROR_DETAIL_CHARS: usize = 240;

/// The only hosts the self-updater talks to. GitHub serves release assets directly from
/// `github.com` and redirects them to one of the two asset hosts.
pub const UPDATE_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// A restrictive transport for the updater: HTTPS only, at most five redirects, every hop on the
/// allowlist, and a read timeout instead of a whole-request timeout (assets can be large but a
/// stalled socket must not hang for minutes).
#[derive(Debug, Clone)]
struct UpdateTransport {
    hosts: Vec<String>,
    /// Only the test seam (`CoreOptions::update_manifest_url` / `update_latest_release_url`
    /// pointing at a local wiremock server) turns this on. Production always uses `for_updates`.
    allow_http: bool,
    /// Client whose redirect policy stops right before downloading GitHub's release HTML page so
    /// `/releases/latest` resolves its `Location` tag in a single tiny hop.
    release_client: Client,
}

pub type ProgressCallback = Arc<dyn Fn(u64, Option<u64>) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checksum {
    Sha1(String),
    Sha256(String),
}

impl Checksum {
    pub fn verify(&self, path: &Path) -> Result<()> {
        let actual = match self {
            Self::Sha1(_) => crate::fsutil::sha1_file(path)?,
            Self::Sha256(expected) => sha256_file(path, expected)?,
        };
        let expected = match self {
            Self::Sha1(value) | Self::Sha256(value) => value.to_ascii_lowercase(),
        };
        if actual.to_ascii_lowercase() != expected {
            return Err(Error::network(format!(
                "The download was corrupted (checksum mismatch: expected {expected}, got {actual}). Try again."
            )));
        }
        Ok(())
    }
}

fn sha256_file(path: &Path, _expected: &str) -> Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[derive(Clone)]
pub struct HttpClient {
    client: Client,
    update: Option<UpdateTransport>,
}

impl HttpClient {
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .user_agent(USER_AGENT_VALUE)
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(300))
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()
            .map_err(|e| Error::network(format!("Could not start the HTTP client: {e}")))?;
        Ok(Self {
            client,
            update: None,
        })
    }

    /// The updater's transport: HTTPS only, five redirects at most, every redirect host checked,
    /// a connect timeout and a per-read timeout instead of a 300 s whole-request deadline.
    pub fn for_updates() -> Result<Self> {
        let hosts = UPDATE_HOSTS.iter().map(|host| host.to_string()).collect();
        Self::update_client(hosts, false)
    }

    /// Test seam used only when `CoreOptions::update_manifest_url` or
    /// `CoreOptions::update_latest_release_url` points at a local wiremock server: the URL host
    /// is trusted and plain HTTP is allowed. Never reachable from production defaults.
    pub fn for_update_tests(host: &str) -> Result<Self> {
        Self::update_client(vec![host.to_string()], true)
    }

    pub fn for_update_tests_hosts(hosts: Vec<String>) -> Result<Self> {
        Self::update_client(hosts, true)
    }

    fn update_client(hosts: Vec<String>, allow_http: bool) -> Result<Self> {
        let policy_hosts = hosts.clone();
        let policy = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects");
            }
            if !url_allowed(attempt.url(), &policy_hosts, allow_http) {
                return attempt.error("redirect to a host Syncraft does not update from");
            }
            attempt.follow()
        });
        let client = Client::builder()
            .user_agent(USER_AGENT_VALUE)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .https_only(!allow_http)
            .redirect(policy)
            .build()
            .map_err(|e| Error::network(format!("Could not start the HTTP client: {e}")))?;
        let release_policy_hosts = hosts.clone();
        let release_policy = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects");
            }
            if !url_allowed(attempt.url(), &release_policy_hosts, allow_http) {
                return attempt.error("redirect to a host Syncraft does not update from");
            }
            // Only follow canonical redirects to another `/releases/latest`; stop on
            // `/releases/tag/<tag>` (or `/releases` or `/login`) so we inspect `Location` without
            // downloading an HTML page.
            if is_releases_latest_url(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        });
        let release_client = Client::builder()
            .user_agent(USER_AGENT_VALUE)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .https_only(!allow_http)
            .redirect(release_policy)
            .build()
            .map_err(|e| Error::network(format!("Could not start the HTTP client: {e}")))?;
        Ok(Self {
            client,
            update: Some(UpdateTransport {
                hosts,
                allow_http,
                release_client,
            }),
        })
    }

    /// Whether a URL may be fetched for an update. Scheme, credentials and host are all checked;
    /// an update client with no policy never reaches this from production code.
    pub fn allows_update_url(&self, raw: &str) -> bool {
        let Some(update) = self.update.as_ref() else {
            return false;
        };
        let Ok(url) = reqwest::Url::parse(raw) else {
            return false;
        };
        url_allowed(&url, &update.hosts, update.allow_http)
    }

    /// Whether this transport was built by the test seam (plain HTTP and a local host).
    pub fn update_allows_http(&self) -> bool {
        self.update.as_ref().is_some_and(|update| update.allow_http)
    }

    pub fn raw(&self) -> &Client {
        &self.client
    }

    pub fn raw_release(&self) -> Option<&Client> {
        self.update.as_ref().map(|update| &update.release_client)
    }

    pub async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        let response = self.get(url).await?;
        let bytes = response.bytes().await?;
        serde_json::from_slice(&bytes)
            .map_err(|e| Error::network(format!("The server returned unexpected JSON: {e}")))
    }

    pub async fn get(&self, url: &str) -> Result<Response> {
        let response = self
            .client
            .get(url)
            .header(ACCEPT, "application/json")
            .send()
            .await?;
        Self::ensure_success(response).await
    }

    pub(crate) async fn ensure_success(response: Response) -> Result<Response> {
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status();
        let body = if matches!(
            status,
            StatusCode::NOT_FOUND | StatusCode::TOO_MANY_REQUESTS
        ) || status.is_server_error()
        {
            String::new()
        } else {
            read_error_body(response).await
        };
        Err(http_status_error(status, &body))
    }

    /// Download to `destination`, retrying transient failures up to three times.
    /// The checksum is verified before the file is moved into place.
    pub async fn download(
        &self,
        url: &str,
        destination: &Path,
        checksum: Option<Checksum>,
        progress: Option<ProgressCallback>,
    ) -> Result<()> {
        self.download_with_limit(url, destination, checksum, progress, None)
            .await
    }

    /// Download to `destination`, enforcing an optional upper byte limit mid-stream before
    /// verification or moving into place.
    pub async fn download_with_limit(
        &self,
        url: &str,
        destination: &Path,
        checksum: Option<Checksum>,
        progress: Option<ProgressCallback>,
        max_bytes: Option<u64>,
    ) -> Result<()> {
        if let (Some(parent), Some(checksum)) = (destination.parent(), checksum.as_ref()) {
            tokio::fs::create_dir_all(parent).await?;
            if tokio::fs::try_exists(destination).await.unwrap_or(false) {
                let len = tokio::fs::metadata(destination)
                    .await
                    .map(|m| m.len())
                    .unwrap_or(0);
                let size_ok = max_bytes.is_none_or(|limit| len <= limit);
                if size_ok {
                    let check = checksum.clone();
                    let dest = destination.to_path_buf();
                    let verified = tokio::task::spawn_blocking(move || check.verify(&dest))
                        .await
                        .ok()
                        .is_some_and(|r| r.is_ok());
                    if verified {
                        if let Some(cb) = &progress {
                            cb(len, Some(len));
                        }
                        return Ok(());
                    }
                }
            }
        }
        let mut last_error = None;
        for attempt in 0..3u32 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
            }
            match self
                .download_once(
                    url,
                    destination,
                    checksum.as_ref(),
                    progress.clone(),
                    max_bytes,
                )
                .await
            {
                Ok(()) => return Ok(()),
                Err(attempt_err) => {
                    let retryable = attempt_err.retryable
                        && matches!(attempt_err.error.kind, crate::error::ErrorKind::Network);
                    last_error = Some(attempt_err.error);
                    if !retryable {
                        break;
                    }
                }
            }
        }
        Err(last_error.unwrap_or_else(|| Error::network("Download failed.")))
    }

    async fn download_once(
        &self,
        url: &str,
        destination: &Path,
        checksum: Option<&Checksum>,
        progress: Option<ProgressCallback>,
        max_bytes: Option<u64>,
    ) -> std::result::Result<(), DownloadAttemptError> {
        let response = self.client.get(url).send().await.map_err(Error::from)?;
        let response = Self::ensure_success(response).await?;
        let total = response.content_length();
        if let (Some(limit), Some(declared)) = (max_bytes, total)
            && declared > limit
        {
            return Err(DownloadAttemptError::fatal(Error::network(
                "The download is larger than Syncraft will accept.",
            )));
        }
        let parent = destination.parent().unwrap_or_else(|| Path::new("."));
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(Error::from)?;
        let tmp = parent.join(format!(".download-{}.part", uuid::Uuid::new_v4()));
        let result: std::result::Result<(), DownloadAttemptError> = async {
            let mut file = tokio::fs::File::create(&tmp).await.map_err(Error::from)?;
            let mut stream = response.bytes_stream();
            let mut downloaded = 0u64;
            if let Some(cb) = &progress {
                cb(0, total);
            }
            while let Some(chunk) = stream.next().await {
                let chunk =
                    chunk.map_err(|e| Error::network(format!("Download interrupted: {e}")))?;
                let next_total = downloaded.saturating_add(chunk.len() as u64);
                if let Some(limit) = max_bytes
                    && next_total > limit
                {
                    return Err(DownloadAttemptError::fatal(Error::network(
                        "The download is larger than Syncraft will accept.",
                    )));
                }
                file.write_all(&chunk).await.map_err(Error::from)?;
                downloaded = next_total;
                if let Some(cb) = &progress {
                    cb(downloaded, total);
                }
            }
            file.flush().await.map_err(Error::from)?;
            file.sync_all().await.map_err(Error::from)?;
            drop(file);
            if let Some(checksum) = checksum {
                let check = checksum.clone();
                let path = tmp.clone();
                tokio::task::spawn_blocking(move || check.verify(&path))
                    .await
                    .map_err(|e| Error::storage(format!("Download verification failed: {e}")))??;
            }
            // Windows cannot rename over an existing file.
            if tokio::fs::try_exists(destination).await.unwrap_or(false) {
                tokio::fs::remove_file(destination)
                    .await
                    .map_err(Error::from)?;
            }
            tokio::fs::rename(&tmp, destination)
                .await
                .map_err(Error::from)?;
            if let Some(cb) = &progress {
                cb(downloaded, total);
            }
            Ok(())
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        result
    }

    pub async fn request_json<T: DeserializeOwned>(
        &self,
        method: Method,
        url: &str,
        token: &str,
        body: Option<&serde_json::Value>,
        accept: &str,
    ) -> Result<T> {
        let bytes = self.request_bytes(method, url, token, body, accept).await?;
        serde_json::from_slice(&bytes)
            .map_err(|e| Error::github(format!("GitHub returned unexpected JSON: {e}")))
    }

    pub async fn request_bytes(
        &self,
        method: Method,
        url: &str,
        token: &str,
        body: Option<&serde_json::Value>,
        accept: &str,
    ) -> Result<Vec<u8>> {
        let (_, bytes) = self
            .request_status(method, url, token, body, accept)
            .await?;
        Ok(bytes)
    }

    /// Perform a GitHub request and return its status and body. Errors include the status so
    /// callers can treat 404/409 specially.
    pub async fn request_status(
        &self,
        method: Method,
        url: &str,
        token: &str,
        body: Option<&serde_json::Value>,
        accept: &str,
    ) -> Result<(StatusCode, Vec<u8>)> {
        let mut request = self
            .client
            .request(method, url)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header(ACCEPT, accept)
            .header("X-GitHub-Api-Version", "2026-03-10")
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await?;
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.bytes().await?;
        if !status.is_success() {
            return Err(github_status_error(status, &headers, &bytes));
        }
        Ok((status, bytes.to_vec()))
    }
}

fn url_allowed(url: &reqwest::Url, hosts: &[String], allow_http: bool) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let scheme_ok = url.scheme() == "https" || (allow_http && url.scheme() == "http");
    if !scheme_ok {
        return false;
    }
    if !allow_http && !matches!(url.port(), None | Some(443)) {
        return false;
    }
    url.host_str()
        .map(|host| {
            hosts
                .iter()
                .any(|allowed| host.eq_ignore_ascii_case(allowed))
        })
        .unwrap_or(false)
}

fn is_releases_latest_url(url: &reqwest::Url) -> bool {
    let Some(segments) = url.path_segments() else {
        return false;
    };
    let segments: Vec<&str> = segments.filter(|s| !s.is_empty()).collect();
    let len = segments.len();
    len >= 2 && segments[len - 2] == "releases" && segments[len - 1] == "latest"
}

async fn read_error_body(response: Response) -> String {
    let mut out = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(Ok(chunk)) = stream.next().await {
        let remaining = MAX_ERROR_BODY_BYTES.saturating_sub(out.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        out.extend_from_slice(&chunk[..take]);
        if out.len() >= MAX_ERROR_BODY_BYTES {
            break;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn http_status_error(status: StatusCode, body: &str) -> Error {
    let first_line = body.lines().next().unwrap_or("").trim();
    let detail: String = first_line.chars().take(MAX_ERROR_DETAIL_CHARS).collect();
    let error = match status {
        StatusCode::NOT_FOUND => Error::network("The requested file was not found (HTTP 404).")
            .with_action("Check your connection, or pick a different Minecraft version."),
        StatusCode::TOO_MANY_REQUESTS => Error::network(
            "The server is rate-limiting requests. Syncraft will not hammer it; wait a minute and retry.",
        ),
        s if s.is_server_error() => Error::network(format!(
            "The server is having trouble (HTTP {}). Try again shortly.",
            s.as_u16()
        )),
        s => Error::network(format!("HTTP {}: {detail}", s.as_u16())),
    };
    error.with_status(status.as_u16())
}

fn github_status_error(
    status: StatusCode,
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
) -> Error {
    let text = String::from_utf8_lossy(body);
    let message = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("message")
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.lines().next().unwrap_or("").to_string());
    let error = match status {
        StatusCode::UNAUTHORIZED => {
            Error::auth("GitHub rejected the saved sign-in. Sign in again to refresh access.")
                .with_action("Sign out, then sign in with GitHub.")
        }
        StatusCode::FORBIDDEN => {
            if let Some(reset) = headers
                .get("x-ratelimit-reset")
                .and_then(|v| v.to_str().ok())
            {
                Error::github(format!(
                    "GitHub denied the request or the rate limit was reached (resets at Unix time {reset}): {message}"
                ))
                .with_action("Wait for the rate limit to reset, or check the GitHub App permissions.")
            } else {
                Error::github(format!("GitHub denied the request: {message}"))
                    .with_action("Check that the Syncraft GitHub App has the required permissions.")
            }
        }
        StatusCode::NOT_FOUND => Error::github(format!(
            "GitHub could not find that repository or file. If you were invited, accept the invitation first. ({message})"
        )),
        StatusCode::CONFLICT => Error::conflict(format!(
            "GitHub rejected the update because the file changed remotely. Refresh and try again. ({message})"
        )),
        s => Error::github(format!("GitHub API error (HTTP {}): {message}", s.as_u16())),
    };
    error.with_status(status.as_u16())
}

struct DownloadAttemptError {
    error: Error,
    retryable: bool,
}

impl DownloadAttemptError {
    fn fatal(error: Error) -> Self {
        Self {
            error,
            retryable: false,
        }
    }
}

impl From<Error> for DownloadAttemptError {
    fn from(error: Error) -> Self {
        Self {
            error,
            retryable: true,
        }
    }
}

pub fn temp_download_path(parent: &Path, hint: &str) -> PathBuf {
    let safe: String = hint
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    parent.join(format!(".stage-{}-{safe}", uuid::Uuid::new_v4()))
}
