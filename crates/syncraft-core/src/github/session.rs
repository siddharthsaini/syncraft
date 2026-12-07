//! Session storage for both GitHub sessions.
//!
//! Tokens live in one OS keychain item (`syncraft/session`), with an owner-only `secrets.json`
//! as the fallback when no keychain is available. Keeping both sessions in one item means the OS
//! authorizes one item instead of two, and a normal launch performs one read and no writes: the
//! item is rewritten only when a token is created, refreshed, or removed.
//!
//! The pre-envelope layout (`syncraft/github` plus `syncraft/github-invites`, or the
//! `secrets.json` / `invite_secrets.json` fallback files) is migrated into the single item on
//! first load.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, RwLock};

use crate::error::{Error, Result};
use crate::fsutil::write_private;
use crate::github::auth::{
    GithubUser, INVITE_KEYRING_ACCOUNT, KEYRING_ACCOUNT, KEYRING_SERVICE, StoredSession, TokenStore,
};

/// Current on-disk envelope version.
pub const SESSION_VERSION: u32 = 2;

/// Keychain account for the single session item.
pub const SESSION_KEYRING_ACCOUNT: &str = "session";

/// The complete set of saved GitHub sessions. Each slot holds the raw session JSON, keeping the
/// envelope independent of the auth module's internal types.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sessions {
    #[serde(default = "current_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<serde_json::Value>,
}

fn current_version() -> u32 {
    SESSION_VERSION
}

impl Default for Sessions {
    fn default() -> Self {
        Self {
            version: SESSION_VERSION,
            app: None,
            invite: None,
        }
    }
}

impl Sessions {
    pub fn is_empty(&self) -> bool {
        self.app.is_none() && self.invite.is_none()
    }
}

/// Which of the two GitHub sessions an operation targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    App,
    Invite,
}

impl Slot {
    fn value(self, sessions: &Sessions) -> Option<&serde_json::Value> {
        match self {
            Self::App => sessions.app.as_ref(),
            Self::Invite => sessions.invite.as_ref(),
        }
    }

    fn set(self, sessions: &mut Sessions, value: Option<serde_json::Value>) {
        match self {
            Self::App => sessions.app = value,
            Self::Invite => sessions.invite = value,
        }
    }
}

/// The durable half of the vault: one OS keychain item, with a private file as the fallback when
/// no keychain is available.
#[async_trait]
pub trait SessionStore: Send + Sync {
    async fn load(&self) -> Result<Option<Sessions>>;
    /// Save the whole envelope. The bool is true when the OS keychain was unavailable and the
    /// owner-only fallback file was used.
    async fn save(&self, sessions: &Sessions) -> Result<bool>;
    async fn clear(&self) -> Result<()>;
}

/// The keychain operations the store needs. Split out so migration and the fallback path can be
/// exercised with an in-memory backend; production uses [`OsKeychain`].
#[async_trait]
pub trait SessionKeychain: Send + Sync {
    /// The payload for an account, or `None` when it is absent or the OS store is unavailable.
    async fn get(&self, account: &str) -> Option<String>;
    /// Store a payload. False means the OS store is unavailable; the caller uses its fallback.
    async fn set(&self, account: &str, payload: &str) -> bool;
    async fn delete(&self, account: &str) -> std::result::Result<(), String>;
}

/// The real OS keychain. `keyring`'s v1 mode selects the platform store at compile time:
/// Keychain on macOS, Credential Manager on Windows, Secret Service on Linux/BSD.
pub struct OsKeychain;

#[async_trait]
impl SessionKeychain for OsKeychain {
    async fn get(&self, account: &str) -> Option<String> {
        let account = account.to_string();
        let result = tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(KEYRING_SERVICE, &account)?;
            entry.get_password()
        })
        .await;
        match result {
            Ok(Ok(payload)) => Some(payload),
            Ok(Err(keyring::Error::NoEntry)) => None,
            Ok(Err(err)) => {
                tracing::warn!(
                    error = %err,
                    "could not read a saved GitHub session from the OS keychain"
                );
                None
            }
            Err(err) => {
                tracing::warn!(error = %err, "credential store task failed");
                None
            }
        }
    }

    async fn set(&self, account: &str, payload: &str) -> bool {
        let account = account.to_string();
        let payload = payload.to_string();
        tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(KEYRING_SERVICE, &account)?;
            entry.set_password(&payload)
        })
        .await
        .map(|result| result.is_ok())
        .unwrap_or(false)
    }

    async fn delete(&self, account: &str) -> std::result::Result<(), String> {
        let account = account.to_string();
        tokio::task::spawn_blocking(move || {
            let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &account) else {
                // No OS store available means no keychain copy could exist.
                return Ok(());
            };
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(err) => Err(err.to_string()),
            }
        })
        .await
        .map_err(|e| format!("Credential store task failed: {e}"))?
    }
}

/// Production store: `syncraft/session` in the OS keychain, `secrets.json` as the fallback.
pub struct KeyringSessionStore {
    fallback_path: PathBuf,
    /// Pre-envelope fallback for the invitation token, removed after a successful migration.
    legacy_invite_path: PathBuf,
    keychain: Arc<dyn SessionKeychain>,
}

impl KeyringSessionStore {
    pub fn new(fallback_path: PathBuf, legacy_invite_path: PathBuf) -> Self {
        Self::with_keychain(fallback_path, legacy_invite_path, Arc::new(OsKeychain))
    }

    /// Inject a keychain backend. Used by the session-storage E2E test; production uses
    /// [`KeyringSessionStore::new`].
    pub fn with_keychain(
        fallback_path: PathBuf,
        legacy_invite_path: PathBuf,
        keychain: Arc<dyn SessionKeychain>,
    ) -> Self {
        Self {
            fallback_path,
            legacy_invite_path,
            keychain,
        }
    }

    async fn load(&self) -> Result<Option<Sessions>> {
        let mut corrupt = false;

        // A keychain copy always wins over the fallback file; the file only exists on machines
        // without a usable keychain.
        if let Some(payload) = self.keychain.get(SESSION_KEYRING_ACCOUNT).await {
            match parse_envelope(&payload) {
                // A fallback file is left alone until the next successful save: it may hold a
                // newer token written while the keychain was unavailable.
                Some(sessions) => return Ok(Some(sessions)),
                None => corrupt = true,
            }
        } else if let Some(payload) = read_file(&self.fallback_path).await {
            if let Some(mut sessions) = parse_envelope(&payload) {
                // Finish an interrupted upgrade: the invitation token may still be in its own
                // fallback file.
                if sessions.invite.is_none()
                    && let Some(invite) = self.read_legacy_invite().await
                {
                    sessions.invite = Some(serde_json::to_value(invite)?);
                    if self.save(&sessions).await.is_ok() {
                        let _ = tokio::fs::remove_file(&self.legacy_invite_path).await;
                    }
                }
                return Ok(Some(sessions));
            }
            if let Some(session) = parse_session(&payload) {
                // Pre-envelope fallback: a bare GitHub App session in `secrets.json`, with the
                // invitation session (if any) in `invite_secrets.json`.
                let mut sessions = Sessions {
                    app: Some(serde_json::to_value(session)?),
                    ..Sessions::default()
                };
                if let Some(invite) = self.read_legacy_invite().await {
                    sessions.invite = Some(serde_json::to_value(invite)?);
                }
                if self.save(&sessions).await.is_ok() {
                    let _ = tokio::fs::remove_file(&self.legacy_invite_path).await;
                }
                return Ok(Some(sessions));
            }
            corrupt = true;
        }

        match self.migrate_legacy().await {
            Ok(Some(sessions)) => Ok(Some(sessions)),
            Ok(None) if corrupt => Err(Error::auth(
                "The saved GitHub session is unreadable. Sign in again.",
            )),
            Ok(None) => Ok(None),
            Err(err) => {
                tracing::warn!(error = %err, "could not migrate the saved GitHub session");
                Ok(None)
            }
        }
    }

    async fn save(&self, sessions: &Sessions) -> Result<bool> {
        let payload = serde_json::to_string(sessions)?;
        if self.keychain.set(SESSION_KEYRING_ACCOUNT, &payload).await {
            self.remove_fallback_files().await;
            return Ok(false);
        }
        tracing::warn!("OS keychain unavailable; using a private token file");
        write_private(&self.fallback_path, payload.as_bytes())?;
        Ok(true)
    }

    async fn clear(&self) -> Result<()> {
        // Clear the current item first, then any copies a migration could not remove.
        if let Err(err) = self.keychain.delete(SESSION_KEYRING_ACCOUNT).await {
            return Err(Error::storage(format!(
                "Syncraft could not remove the GitHub token from the OS keychain: {err}"
            ))
            .with_action(
                "Remove the Syncraft entry in your OS keychain settings, then try again.",
            ));
        }
        for account in [KEYRING_ACCOUNT, INVITE_KEYRING_ACCOUNT] {
            let _ = self.keychain.delete(account).await;
        }
        self.remove_fallback_files().await;
        Ok(())
    }

    /// Merge the pre-envelope keychain items and fallback files into one envelope. Best effort: a
    /// failure to write the new item still returns the sessions so this run stays signed in.
    async fn migrate_legacy(&self) -> Result<Option<Sessions>> {
        let mut sessions = Sessions::default();
        for (account, slot) in [
            (KEYRING_ACCOUNT, Slot::App),
            (INVITE_KEYRING_ACCOUNT, Slot::Invite),
        ] {
            if let Some(session) = self
                .keychain
                .get(account)
                .await
                .and_then(|payload| parse_session(&payload))
            {
                slot.set(&mut sessions, Some(serde_json::to_value(session)?));
            }
        }
        if sessions.app.is_none()
            && let Some(session) = read_file(&self.fallback_path)
                .await
                .and_then(|payload| parse_session(&payload))
        {
            sessions.app = Some(serde_json::to_value(session)?);
        }
        if sessions.invite.is_none()
            && let Some(session) = self.read_legacy_invite().await
        {
            sessions.invite = Some(serde_json::to_value(session)?);
        }
        if sessions.is_empty() {
            return Ok(None);
        }
        if self.save(&sessions).await.is_ok() {
            for account in [KEYRING_ACCOUNT, INVITE_KEYRING_ACCOUNT] {
                let _ = self.keychain.delete(account).await;
            }
            let _ = tokio::fs::remove_file(&self.legacy_invite_path).await;
        }
        Ok(Some(sessions))
    }

    async fn read_legacy_invite(&self) -> Option<StoredSession> {
        read_file(&self.legacy_invite_path)
            .await
            .and_then(|payload| parse_session(&payload))
    }

    async fn remove_fallback_files(&self) {
        let _ = tokio::fs::remove_file(&self.fallback_path).await;
        let _ = tokio::fs::remove_file(&self.legacy_invite_path).await;
    }
}

#[async_trait]
impl SessionStore for KeyringSessionStore {
    async fn load(&self) -> Result<Option<Sessions>> {
        KeyringSessionStore::load(self).await
    }

    async fn save(&self, sessions: &Sessions) -> Result<bool> {
        KeyringSessionStore::save(self, sessions).await
    }

    async fn clear(&self) -> Result<()> {
        KeyringSessionStore::clear(self).await
    }
}

/// In-memory owner of the envelope. Both auth managers share one vault so a token refresh in one
/// slot can never clobber the other slot, and the store is read exactly once at startup.
pub struct SessionVault {
    store: Arc<dyn SessionStore>,
    sessions: RwLock<Sessions>,
    /// Serializes read-modify-write cycles on the envelope.
    write: Mutex<()>,
}

impl SessionVault {
    pub fn new(store: Arc<dyn SessionStore>, sessions: Sessions) -> Arc<Self> {
        Arc::new(Self {
            store,
            sessions: RwLock::new(sessions),
            write: Mutex::new(()),
        })
    }

    pub fn token_store(self: &Arc<Self>, slot: Slot) -> Arc<dyn TokenStore> {
        Arc::new(VaultTokenStore {
            vault: self.clone(),
            slot,
        })
    }

    async fn load_slot(&self, slot: Slot) -> Result<Option<(String, GithubUser)>> {
        let sessions = self.sessions.read().await;
        let Some(value) = slot.value(&sessions) else {
            return Ok(None);
        };
        let session: StoredSession = serde_json::from_value(value.clone())
            .map_err(|_| Error::auth("The saved GitHub session is unreadable. Sign in again."))?;
        let payload = serde_json::to_string(&session)?;
        Ok(Some((payload, session.user.clone())))
    }

    async fn save_slot(&self, slot: Slot, value: Option<serde_json::Value>) -> Result<bool> {
        let _guard = self.write.lock().await;
        let mut sessions = self.sessions.write().await;
        slot.set(&mut sessions, value);
        if sessions.is_empty() {
            // Do not leave an empty, still-authorized keychain item behind.
            self.store.clear().await?;
            return Ok(false);
        }
        sessions.version = SESSION_VERSION;
        self.store.save(&sessions).await
    }
}

struct VaultTokenStore {
    vault: Arc<SessionVault>,
    slot: Slot,
}

#[async_trait]
impl TokenStore for VaultTokenStore {
    async fn load(&self) -> Result<Option<(String, GithubUser)>> {
        self.vault.load_slot(self.slot).await
    }

    async fn save(&self, payload: &str) -> Result<bool> {
        let session: StoredSession = serde_json::from_str(payload)
            .map_err(|_| Error::storage("Syncraft produced an unreadable GitHub session."))?;
        let value = serde_json::to_value(session)?;
        self.vault.save_slot(self.slot, Some(value)).await
    }

    async fn clear(&self) -> Result<()> {
        self.vault.save_slot(self.slot, None).await.map(|_| ())
    }
}

fn parse_envelope(payload: &str) -> Option<Sessions> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    let object = value.as_object()?;
    if !(object.contains_key("version")
        || object.contains_key("app")
        || object.contains_key("invite"))
    {
        return None;
    }
    let mut sessions: Sessions = serde_json::from_value(value).ok()?;
    sessions.version = SESSION_VERSION;
    Some(sessions)
}

fn parse_session(payload: &str) -> Option<StoredSession> {
    serde_json::from_str(payload).ok()
}

async fn read_file(path: &Path) -> Option<String> {
    tokio::fs::read_to_string(path).await.ok()
}
