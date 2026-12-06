//! GitHub App device-flow authentication, refresh, and secure token storage.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::error::{Error, Result};
use crate::fsutil::{set_private_permissions, write_private};
use crate::http::HttpClient;
use crate::secret::SecretString;

pub const KEYRING_SERVICE: &str = "syncraft";
pub const KEYRING_ACCOUNT: &str = "github";
/// Separate keychain entry for the classic OAuth token used only for repository invitations.
pub const INVITE_KEYRING_ACCOUNT: &str = "github-invites";
pub const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
pub const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
pub const DEFAULT_API_URL: &str = "https://api.github.com";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GithubUser {
    pub login: String,
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DeviceCode {
    /// The opaque device code. Never render this in the UI or logs.
    pub device_code: SecretString,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

/// Terminal outcome of a device-flow wait. Denied and Expired are distinct so callers can
/// regenerate an expired code without retrying a user's explicit denial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginWait {
    Authorized {
        user: GithubUser,
        used_fallback_store: bool,
    },
    Denied,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginPoll {
    Pending,
    SlowDown,
    Authorized {
        user: GithubUser,
        used_fallback_store: bool,
    },
    Denied,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredToken {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    token_type: String,
}

impl StoredToken {
    fn is_expiring(&self) -> bool {
        self.expires_at
            .map(|at| at <= Utc::now() + chrono::Duration::seconds(120))
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSession {
    token: StoredToken,
    user: GithubUser,
}

#[async_trait]
pub trait TokenStore: Send + Sync {
    async fn load(&self) -> Result<Option<(String, GithubUser)>>;
    /// Save a session. The bool is true when the OS keychain was unavailable and the
    /// owner-only fallback file was used.
    async fn save(&self, payload: &str) -> Result<bool>;
    async fn clear(&self) -> Result<()>;
}

pub struct KeyringTokenStore {
    fallback_path: PathBuf,
    account: String,
}

impl KeyringTokenStore {
    pub fn new(fallback_path: PathBuf) -> Self {
        Self {
            fallback_path,
            account: KEYRING_ACCOUNT.to_string(),
        }
    }

    /// A second, independent keychain item (for example the invitation OAuth token) so it never
    /// overwrites the main GitHub App session.
    pub fn with_account(account: impl Into<String>, fallback_path: PathBuf) -> Self {
        Self {
            fallback_path,
            account: account.into(),
        }
    }
}

#[async_trait]
impl TokenStore for KeyringTokenStore {
    async fn load(&self) -> Result<Option<(String, GithubUser)>> {
        let fallback = self.fallback_path.clone();
        let account = self.account.clone();
        let from_keyring = tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(KEYRING_SERVICE, &account)?;
            entry.get_password()
        })
        .await
        .map_err(|e| Error::storage(format!("Credential store task failed: {e}")))?;
        let payload = match from_keyring {
            Ok(payload) => Some(payload),
            Err(_) => tokio::fs::read_to_string(&fallback).await.ok(),
        };
        let Some(payload) = payload else {
            return Ok(None);
        };
        let session: StoredSession = serde_json::from_str(&payload)
            .map_err(|_| Error::auth("The saved GitHub session is unreadable. Sign in again."))?;
        Ok(Some((payload, session.user)))
    }

    async fn save(&self, payload: &str) -> Result<bool> {
        let payload_owned = payload.to_string();
        let account = self.account.clone();
        let keyring_result = tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(KEYRING_SERVICE, &account)?;
            entry.set_password(&payload_owned)
        })
        .await
        .map_err(|e| Error::storage(format!("Credential store task failed: {e}")))?;
        if keyring_result.is_ok() {
            let _ = tokio::fs::remove_file(&self.fallback_path).await;
            return Ok(false);
        }
        tracing::warn!("OS keychain unavailable; using a private token file");
        write_private(&self.fallback_path, payload.as_bytes())?;
        Ok(true)
    }

    async fn clear(&self) -> Result<()> {
        let account = self.account.clone();
        let deletion = tokio::task::spawn_blocking(move || {
            let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &account) else {
                // No OS store available means no keychain copy could exist.
                return Ok::<(), String>(());
            };
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(err) => Err(err.to_string()),
            }
        })
        .await
        .map_err(|e| Error::storage(format!("Credential store task failed: {e}")))?;
        if let Err(err) = deletion {
            return Err(Error::storage(format!(
                "Syncraft could not remove the GitHub token from the OS keychain: {err}"
            ))
            .with_action(
                "Remove the Syncraft entry in your OS keychain settings, then try again.",
            ));
        }
        match tokio::fs::remove_file(&self.fallback_path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// A token store that never reads or writes the OS keychain. Used by headless UI tooling so a
/// snapshot cannot block on a Keychain prompt.
#[derive(Default)]
pub struct NoopTokenStore;

#[async_trait]
impl TokenStore for NoopTokenStore {
    async fn load(&self) -> Result<Option<(String, GithubUser)>> {
        Ok(None)
    }

    async fn save(&self, _payload: &str) -> Result<bool> {
        Ok(false)
    }

    async fn clear(&self) -> Result<()> {
        Ok(())
    }
}

#[derive(Default)]
pub struct MemoryTokenStore {
    value: RwLock<Option<String>>,
}

impl MemoryTokenStore {
    /// Seed a session for headless core tests. Real code always goes through device flow.
    #[cfg(test)]
    pub async fn seed(&self, access_token: &str, user: GithubUser) {
        let session = StoredSession {
            token: StoredToken {
                access_token: access_token.to_string(),
                refresh_token: None,
                expires_at: None,
                token_type: "bearer".into(),
            },
            user,
        };
        *self.value.write().await = Some(serde_json::to_string(&session).unwrap());
    }
}

#[async_trait]
impl TokenStore for MemoryTokenStore {
    async fn load(&self) -> Result<Option<(String, GithubUser)>> {
        let value = self.value.read().await.clone();
        match value {
            Some(payload) => {
                let session: StoredSession = serde_json::from_str(&payload)?;
                Ok(Some((payload, session.user)))
            }
            None => Ok(None),
        }
    }

    async fn save(&self, payload: &str) -> Result<bool> {
        *self.value.write().await = Some(payload.to_string());
        Ok(false)
    }

    async fn clear(&self) -> Result<()> {
        *self.value.write().await = None;
        Ok(())
    }
}

impl std::fmt::Debug for AuthManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthManager")
            .field("configured", &self.client_id.is_some())
            .finish_non_exhaustive()
    }
}

pub struct AuthManager {
    http: HttpClient,
    client_id: Option<String>,
    store: Arc<dyn TokenStore>,
    session: RwLock<Option<Session>>,
    refresh_lock: tokio::sync::Mutex<()>,
    device_code_url: String,
    token_url: String,
    api_base: String,
    /// OAuth scope requested in the device flow. `None` for the GitHub App (apps use fine-grained
    /// permissions, not scopes); `Some("repo:invite")` for the invitation OAuth app.
    scope: Option<String>,
}

struct Session {
    token: StoredToken,
    user: GithubUser,
}

impl AuthManager {
    pub fn new(http: HttpClient, client_id: Option<String>, store: Arc<dyn TokenStore>) -> Self {
        Self {
            http,
            client_id,
            store,
            session: RwLock::new(None),
            refresh_lock: tokio::sync::Mutex::new(()),
            device_code_url: DEVICE_CODE_URL.to_string(),
            token_url: TOKEN_URL.to_string(),
            api_base: DEFAULT_API_URL.to_string(),
            scope: None,
        }
    }

    /// Request an OAuth scope during the device flow. Only classic OAuth apps honour this.
    pub fn with_scope(mut self, scope: &str) -> Self {
        self.scope = Some(scope.to_string());
        self
    }

    #[cfg(test)]
    pub fn with_endpoints(mut self, device_code_url: &str, token_url: &str) -> Self {
        self.device_code_url = device_code_url.to_string();
        self.token_url = token_url.to_string();
        self
    }

    pub fn with_api_base(mut self, api_base: &str) -> Self {
        self.api_base = api_base.to_string();
        self
    }

    pub fn configured(&self) -> bool {
        self.client_id.is_some()
    }

    pub fn client_id(&self) -> Result<&str> {
        self.client_id
            .as_deref()
            .ok_or_else(Error::github_not_configured)
    }

    pub async fn user(&self) -> Option<GithubUser> {
        self.session.read().await.as_ref().map(|s| s.user.clone())
    }

    pub async fn restore(&self) -> Result<Option<GithubUser>> {
        let Some((payload, _user)) = self.store.load().await? else {
            return Ok(None);
        };
        let mut session: StoredSession = serde_json::from_str(&payload)
            .map_err(|_| Error::auth("The saved GitHub session is unreadable. Sign in again."))?;
        if session.token.access_token.is_empty() {
            return Ok(None);
        }
        if session.token.is_expiring() {
            if let Some(refresh_token) = session.token.refresh_token.clone() {
                tracing::info!("refreshing an expiring GitHub user token");
                let refreshed =
                    tokio::time::timeout(Duration::from_secs(10), self.refresh(&refresh_token))
                        .await
                        .map_err(|_| {
                            Error::network("GitHub did not respond while refreshing your session.")
                        })??;
                session.token = refreshed;
                self.persist(&session).await?;
            } else {
                tracing::warn!("GitHub token is expiring and no refresh token is available");
                return Ok(None);
            }
        }
        let fetched = tokio::time::timeout(
            Duration::from_secs(8),
            self.fetch_user(&session.token.access_token),
        )
        .await
        .map_err(|_| {
            Error::network("GitHub did not respond while checking your saved session.")
                .with_action("Check your connection; Syncraft will keep working locally.")
        })?;
        match fetched {
            Ok(user) => {
                session.user = user.clone();
                *self.session.write().await = Some(Session {
                    token: session.token,
                    user: user.clone(),
                });
                self.persist(
                    &(StoredSession {
                        token: self.session.read().await.as_ref().unwrap().token.clone(),
                        user: user.clone(),
                    }),
                )
                .await?;
                Ok(Some(user))
            }
            Err(err) if err.kind == crate::error::ErrorKind::Auth => {
                let _ = self.store.clear().await;
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    pub async fn start_device_flow(&self) -> Result<DeviceCode> {
        let client_id = self.client_id()?;
        let mut form = vec![("client_id", client_id)];
        if let Some(scope) = self.scope.as_deref() {
            form.push(("scope", scope));
        }
        let response = self
            .http
            .raw()
            .post(&self.device_code_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, crate::http::USER_AGENT_VALUE)
            .form(&form)
            .send()
            .await?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            return Err(Error::auth(format!(
                "GitHub did not start the sign-in flow (HTTP {}). Check that Device Flow is enabled for the app.",
                status.as_u16()
            )));
        }
        #[derive(Deserialize)]
        struct Raw {
            device_code: String,
            user_code: String,
            verification_uri: String,
            expires_in: u64,
            interval: u64,
        }
        let raw: Raw = serde_json::from_str(&text).map_err(|_| {
            Error::auth("GitHub returned an unexpected sign-in response. Check the App's Device Flow setting.")
        })?;
        Ok(DeviceCode {
            device_code: SecretString::new(raw.device_code),
            user_code: raw.user_code,
            verification_uri: raw.verification_uri,
            expires_in: raw.expires_in,
            interval: raw.interval.max(5),
        })
    }

    /// Poll once. The caller should wait `interval`/`slow_down` seconds between calls.
    pub async fn poll_once(&self, device: &DeviceCode) -> Result<LoginPoll> {
        let client_id = self.client_id()?;
        let response = self
            .http
            .raw()
            .post(&self.token_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, crate::http::USER_AGENT_VALUE)
            .form(&[
                ("client_id", client_id),
                ("device_code", device.device_code.expose()),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ])
            .send()
            .await?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            return Err(Error::auth(format!(
                "GitHub sign-in polling failed (HTTP {}). Try signing in again.",
                status.as_u16()
            )));
        }
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            access_token: Option<String>,
            #[serde(default)]
            refresh_token: Option<String>,
            #[serde(default)]
            expires_in: Option<u64>,
            #[serde(default)]
            token_type: String,
            #[serde(default)]
            error: Option<String>,
            #[serde(default)]
            error_description: Option<String>,
        }
        let raw: Raw = serde_json::from_str(&text).unwrap_or(Raw {
            access_token: None,
            refresh_token: None,
            expires_in: None,
            token_type: String::new(),
            error: Some("parse_error".into()),
            error_description: Some("GitHub returned an unexpected token response.".into()),
        });
        if let Some(token) = raw.access_token {
            let token = StoredToken {
                access_token: token,
                refresh_token: raw.refresh_token,
                expires_at: raw.expires_in.map(|secs| {
                    Utc::now() + chrono::Duration::seconds(secs.saturating_sub(60) as i64)
                }),
                token_type: raw.token_type,
            };
            let user = self.fetch_user(&token.access_token).await?;
            let session = StoredSession {
                token,
                user: user.clone(),
            };
            let used_fallback_store = self.persist(&session).await?;
            *self.session.write().await = Some(Session {
                token: session.token,
                user: user.clone(),
            });
            return Ok(LoginPoll::Authorized {
                user,
                used_fallback_store,
            });
        }
        match raw.error.as_deref() {
            Some("authorization_pending") => Ok(LoginPoll::Pending),
            Some("slow_down") => Ok(LoginPoll::SlowDown),
            Some("expired_token") | Some("token_expired") => Ok(LoginPoll::Expired),
            Some("access_denied") => Ok(LoginPoll::Denied),
            Some("device_flow_disabled") => Err(Error::config(
                "Device Flow is disabled for this GitHub App.",
            )
            .with_action("Enable Device Flow in the GitHub App settings.")),
            Some("incorrect_client_credentials") => Err(Error::github_not_configured()),
            other => Err(Error::auth(format!(
                "GitHub sign-in failed: {}{}",
                other.unwrap_or("unknown error"),
                raw.error_description
                    .map(|d| format!(" ({d})"))
                    .unwrap_or_default()
            ))),
        }
    }

    /// Poll until the device code is authorized, denied, or expires.
    pub async fn wait_for_login(&self, device: &DeviceCode) -> Result<LoginWait> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(device.expires_in);
        let mut interval = Duration::from_secs(device.interval.max(5));
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Ok(LoginWait::Expired);
            }
            match self.poll_once(device).await? {
                LoginPoll::Authorized {
                    user,
                    used_fallback_store,
                } => {
                    return Ok(LoginWait::Authorized {
                        user,
                        used_fallback_store,
                    });
                }
                LoginPoll::Denied => return Ok(LoginWait::Denied),
                LoginPoll::Expired => return Ok(LoginWait::Expired),
                LoginPoll::SlowDown => interval += Duration::from_secs(5),
                LoginPoll::Pending => {}
            }
            tokio::time::sleep(interval).await;
        }
    }

    pub async fn token(&self) -> Result<SecretString> {
        let needs_refresh = {
            let guard = self.session.read().await;
            let session = guard.as_ref().ok_or_else(Error::not_signed_in)?;
            session.token.is_expiring()
        };
        if needs_refresh {
            // Refresh tokens rotate and are single-use. Without this lock two concurrent API
            // calls can race the same token and one of them gets signed out.
            let _refresh_guard = self.refresh_lock.lock().await;
            let (still_needs_refresh, refresh) = {
                let guard = self.session.read().await;
                let session = guard.as_ref().ok_or_else(Error::not_signed_in)?;
                (
                    session.token.is_expiring(),
                    session.token.refresh_token.clone(),
                )
            };
            if still_needs_refresh {
                let refresh = refresh.ok_or_else(|| {
                    Error::auth("Your GitHub session expired. Sign in again.")
                        .with_action("Sign in with GitHub.")
                })?;
                let token = self.refresh(&refresh).await?;
                let mut guard = self.session.write().await;
                let current = guard.as_mut().ok_or_else(Error::not_signed_in)?;
                current.token = token;
                let payload = StoredSession {
                    token: current.token.clone(),
                    user: current.user.clone(),
                };
                drop(guard);
                self.persist(&payload).await?;
            }
        }
        let guard = self.session.read().await;
        Ok(SecretString::new(
            guard
                .as_ref()
                .ok_or_else(Error::not_signed_in)?
                .token
                .access_token
                .clone(),
        ))
    }

    async fn refresh(&self, refresh_token: &str) -> Result<StoredToken> {
        let client_id = self.client_id()?;
        let response = self
            .http
            .raw()
            .post(&self.token_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, crate::http::USER_AGENT_VALUE)
            .form(&[
                ("client_id", client_id),
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
            ])
            .send()
            .await?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            return Err(Error::auth(
                "Could not refresh the GitHub session. Sign in again.",
            ));
        }
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            access_token: Option<String>,
            #[serde(default)]
            refresh_token: Option<String>,
            #[serde(default)]
            expires_in: Option<u64>,
            #[serde(default)]
            token_type: String,
            #[serde(default)]
            error: Option<String>,
        }
        let raw: Raw = serde_json::from_str(&text)
            .map_err(|_| Error::auth("GitHub returned an unexpected refresh response."))?;
        if let Some(token) = raw.access_token {
            return Ok(StoredToken {
                access_token: token,
                refresh_token: raw.refresh_token.or(Some(refresh_token.to_string())),
                expires_at: raw.expires_in.map(|secs| {
                    Utc::now() + chrono::Duration::seconds(secs.saturating_sub(60) as i64)
                }),
                token_type: raw.token_type,
            });
        }
        Err(Error::auth(format!(
            "Could not refresh the GitHub session{}. Sign in again.",
            raw.error.map(|e| format!(" ({e})")).unwrap_or_default()
        )))
    }

    async fn fetch_user(&self, token: &str) -> Result<GithubUser> {
        let url = format!("{}/user", self.api_base);
        self.http
            .request_json(
                reqwest::Method::GET,
                &url,
                token,
                None,
                "application/vnd.github+json",
            )
            .await
    }

    async fn persist(&self, session: &StoredSession) -> Result<bool> {
        let payload = serde_json::to_string(session)?;
        self.store.save(&payload).await
    }

    pub async fn logout(&self) -> Result<()> {
        *self.session.write().await = None;
        self.store.clear().await
    }
}

/// Unix timestamp helper used in diagnostics without rendering dates.
pub fn token_expiry_label(expires_at: Option<DateTime<Utc>>) -> String {
    match expires_at {
        Some(at) => at.to_rfc3339(),
        None => "no expiry".to_string(),
    }
}

pub fn fallback_file_warning(path: &std::path::Path) -> String {
    format!(
        "The OS keychain is unavailable, so Syncraft saved your GitHub token in {} with owner-only permissions.",
        path.display()
    )
}

#[allow(dead_code)]
fn _ensure_permissions(path: &std::path::Path) {
    let _ = set_private_permissions(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "network: starts a real GitHub device flow (does not authorize it)"]
    async fn bundled_client_id_starts_device_flow() {
        let id = crate::config::BUNDLED_GITHUB_CLIENT_ID.expect("bundled Client ID");
        let auth = AuthManager::new(
            HttpClient::new().unwrap(),
            Some(id.to_string()),
            Arc::new(MemoryTokenStore::default()),
        );
        let code = auth.start_device_flow().await.unwrap();
        assert_eq!(code.verification_uri, "https://github.com/login/device");
        assert!(!code.user_code.is_empty());
        assert!(!code.device_code.is_empty());
    }

    #[test]
    fn token_never_appears_in_debug() {
        let secret = SecretString::new("ghu_secret");
        assert_eq!(format!("{secret:?}"), "SecretString([redacted])");
        assert!(!format!("{secret:?}").contains("ghu_"));
    }

    #[test]
    fn expiring_tokens_are_detected() {
        let token = StoredToken {
            access_token: "x".into(),
            refresh_token: None,
            expires_at: Some(Utc::now() + chrono::Duration::seconds(10)),
            token_type: "bearer".into(),
        };
        assert!(token.is_expiring());
        let token = StoredToken {
            expires_at: None,
            ..token
        };
        assert!(!token.is_expiring());
    }
}

#[cfg(test)]
mod flow_tests {
    use std::sync::Arc;

    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn invite_flow_requests_the_repo_invite_scope() {
        let server = MockServer::start().await;
        // The invitation device flow must ask for `repo:invite`, otherwise the OAuth token cannot
        // see private repository invitations before acceptance.
        Mock::given(method("POST"))
            .and(path("/login/device/code"))
            .and(wiremock::matchers::body_string_contains(
                "scope=repo%3Ainvite",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "device_code": "invite-device",
                "user_code": "INVT-1234",
                "verification_uri": "https://github.com/login/device",
                "expires_in": 900,
                "interval": 1
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/login/oauth/access_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "gho_invite_token",
                "token_type": "bearer",
                "scope": "repo:invite"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/user"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "login": "alice", "id": 1, "name": "Alice"
            })))
            .mount(&server)
            .await;

        let store = Arc::new(MemoryTokenStore::default());
        let auth = AuthManager::new(
            HttpClient::new().unwrap(),
            Some("invite-client-id".into()),
            store.clone(),
        )
        .with_scope("repo:invite")
        .with_endpoints(
            &format!("{}/login/device/code", server.uri()),
            &format!("{}/login/oauth/access_token", server.uri()),
        )
        .with_api_base(&server.uri());
        let code = auth.start_device_flow().await.unwrap();
        let poll = auth.poll_once(&code).await.unwrap();
        assert!(matches!(poll, LoginPoll::Authorized { .. }));
        let payload = store.load().await.unwrap().unwrap().0;
        assert!(payload.contains("gho_invite_token"));
    }

    #[tokio::test]
    async fn device_flow_authorizes_and_persists() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/login/device/code"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "device_code": "device-secret",
                "user_code": "ABCD-1234",
                "verification_uri": "https://github.com/login/device",
                "expires_in": 900,
                "interval": 1
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/login/oauth/access_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "ghu_test_token",
                "token_type": "bearer",
                "scope": ""
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/user"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "login": "alice", "id": 1, "name": "Alice"
            })))
            .mount(&server)
            .await;

        let store = Arc::new(MemoryTokenStore::default());
        let auth = AuthManager::new(
            HttpClient::new().unwrap(),
            Some("client-id".into()),
            store.clone(),
        )
        .with_endpoints(
            &format!("{}/login/device/code", server.uri()),
            &format!("{}/login/oauth/access_token", server.uri()),
        )
        .with_api_base(&server.uri());
        let code = auth.start_device_flow().await.unwrap();
        assert_eq!(code.user_code, "ABCD-1234");
        assert_eq!(code.device_code.expose(), "device-secret");
        let poll = auth.poll_once(&code).await.unwrap();
        match poll {
            LoginPoll::Authorized {
                user,
                used_fallback_store,
            } => {
                assert_eq!(user.login, "alice");
                assert!(!used_fallback_store);
            }
            other => panic!("expected authorized, got {other:?}"),
        }
        assert!(store.load().await.unwrap().is_some());
        assert!(auth.token().await.is_ok());
        assert!(!format!("{auth:?}").contains("token"));
    }
}
