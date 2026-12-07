//! E2E: both GitHub sessions live in one vault item; startup is one read and zero writes, and
//! writes happen only when a token is created, refreshed, or removed.
//!
//! Run with:
//!
//! ```sh
//! cargo test -p syncraft-core --test session_vault -- --nocapture
//! ```
//!
//! Passing the test writes a repeatable artifact to `target/test-artifacts/session-vault.json`
//! with the observed session-store operation counts for each scenario.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use syncraft_core::github::auth::{AuthManager, LoginPoll};
use syncraft_core::github::session::{
    KeyringSessionStore, SessionKeychain, SessionStore, SessionVault, Sessions, Slot,
};
use syncraft_core::http::HttpClient;
use syncraft_core::{Core, CoreOptions, Result};

/// In-memory `SessionStore` that counts every durable operation.
struct RecordingStore {
    state: Mutex<Option<Sessions>>,
    loads: AtomicUsize,
    saves: AtomicUsize,
    clears: AtomicUsize,
}

impl RecordingStore {
    fn new(seed: Sessions) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(Some(seed)),
            loads: AtomicUsize::new(0),
            saves: AtomicUsize::new(0),
            clears: AtomicUsize::new(0),
        })
    }

    fn reset(&self) {
        self.loads.store(0, Ordering::SeqCst);
        self.saves.store(0, Ordering::SeqCst);
        self.clears.store(0, Ordering::SeqCst);
    }

    fn counts(&self) -> (usize, usize, usize) {
        (
            self.loads.load(Ordering::SeqCst),
            self.saves.load(Ordering::SeqCst),
            self.clears.load(Ordering::SeqCst),
        )
    }

    fn snapshot(&self) -> Option<Sessions> {
        self.state.lock().unwrap().clone()
    }
}

#[async_trait]
impl SessionStore for RecordingStore {
    async fn load(&self) -> Result<Option<Sessions>> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        Ok(self.state.lock().unwrap().clone())
    }

    async fn save(&self, sessions: &Sessions) -> Result<bool> {
        self.saves.fetch_add(1, Ordering::SeqCst);
        *self.state.lock().unwrap() = Some(sessions.clone());
        Ok(false)
    }

    async fn clear(&self) -> Result<()> {
        self.clears.fetch_add(1, Ordering::SeqCst);
        *self.state.lock().unwrap() = None;
        Ok(())
    }
}

fn login(user: &str) -> Value {
    json!({"login": user, "id": 1, "name": null, "avatar_url": null, "html_url": null})
}

fn session(access_token: &str, refresh_token: Option<&str>, expires_in_secs: Option<i64>) -> Value {
    let expires_at = expires_in_secs
        .map(|secs| (chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339());
    json!({
        "token": {
            "access_token": access_token,
            "refresh_token": refresh_token,
            "expires_at": expires_at,
            "token_type": "bearer",
        },
        "user": login("alice"),
    })
}

async fn wait_for_requests(server: &MockServer, expected: usize) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let count = server
                .received_requests()
                .await
                .map(|requests| requests.len())
                .unwrap_or(0);
            if count >= expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for background session validation");
}

async fn user_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "login": "alice", "id": 1, "name": null
        })))
        .mount(&server)
        .await;
    server
}

/// Both slots present: `Core::load` must read the envelope exactly once, never write, and expose
/// the cached users before any network call. Background validation must stay write-free.
async fn core_startup_is_single_read_and_zero_writes() -> Value {
    let server = user_server().await;
    let seed = Sessions {
        version: 2,
        app: Some(session("app-token", None, None)),
        invite: Some(session("invite-token", None, None)),
    };
    let store = RecordingStore::new(seed);
    let dir = tempfile::tempdir().unwrap();
    let core = Core::load(CoreOptions {
        data_dir: Some(dir.path().to_path_buf()),
        client_id: Some("test-client".into()),
        session_store: Some(store.clone()),
        api_base: Some(server.uri()),
        allow_browser_open: false,
        ..CoreOptions::default()
    })
    .await
    .unwrap();

    // The cached sessions are visible immediately: launch does not wait for GitHub.
    assert_eq!(core.user().await.map(|u| u.login), Some("alice".into()));
    assert_eq!(
        core.invite_user().await.map(|u| u.login),
        Some("alice".into())
    );

    // Startup validation runs in the background; wait for both /user calls to finish.
    wait_for_requests(&server, 2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let (loads, saves, clears) = store.counts();
    assert_eq!(loads, 1, "startup must read the session item exactly once");
    assert_eq!(saves, 0, "startup must not rewrite an unchanged session");
    assert_eq!(clears, 0, "startup must not clear a healthy session");
    assert!(store.snapshot().unwrap().app.is_some());
    assert!(store.snapshot().unwrap().invite.is_some());

    json!({
        "scenario": "core_startup_restores_both_slots",
        "loads": loads,
        "saves": saves,
        "clears": clears,
        "expected": {"loads": 1, "saves": 0, "clears": 0},
    })
}

/// Signing in writes the envelope once and leaves the invite slot untouched.
async fn login_writes_once_and_preserves_the_other_slot() -> Value {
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
            "access_token": "fresh-app-token",
            "token_type": "bearer"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"login": "alice", "id": 1})))
        .mount(&server)
        .await;

    let store = RecordingStore::new(Sessions {
        version: 2,
        app: None,
        invite: Some(session("invite-token", None, None)),
    });
    store.reset();
    let vault = SessionVault::new(
        store.clone(),
        Sessions {
            version: 2,
            app: None,
            invite: Some(session("invite-token", None, None)),
        },
    );
    let auth = AuthManager::new(
        HttpClient::new().unwrap(),
        Some("client-id".into()),
        vault.token_store(Slot::App),
    )
    .with_endpoints(
        &format!("{}/login/device/code", server.uri()),
        &format!("{}/login/oauth/access_token", server.uri()),
    )
    .with_api_base(&server.uri());

    let code = auth.start_device_flow().await.unwrap();
    let poll = auth.poll_once(&code).await.unwrap();
    assert!(matches!(poll, LoginPoll::Authorized { .. }));

    let (loads, saves, clears) = store.counts();
    assert_eq!(loads, 0, "login must not re-read the store");
    assert_eq!(saves, 1, "login must write the session exactly once");
    assert_eq!(clears, 0);
    let saved = store.snapshot().unwrap();
    assert!(saved.app.is_some(), "the new app session must be stored");
    assert!(saved.invite.is_some(), "the invite slot must survive");

    json!({
        "scenario": "login_writes_once",
        "loads": loads,
        "saves": saves,
        "clears": clears,
        "expected": {"loads": 0, "saves": 1, "clears": 0},
    })
}

/// An expiring token is refreshed once by background validation and persisted exactly once.
async fn validation_refreshes_and_writes_once() -> Value {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "refreshed-token",
            "refresh_token": "rotated-refresh",
            "expires_in": 3600,
            "token_type": "bearer"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"login": "alice", "id": 1})))
        .mount(&server)
        .await;

    let seed = Sessions {
        version: 2,
        app: Some(session("old-token", Some("old-refresh"), Some(30))),
        invite: None,
    };
    let store = RecordingStore::new(seed.clone());
    store.reset();
    let vault = SessionVault::new(store.clone(), seed);
    let auth = AuthManager::new(
        HttpClient::new().unwrap(),
        Some("client-id".into()),
        vault.token_store(Slot::App),
    )
    .with_endpoints(
        &format!("{}/login/device/code", server.uri()),
        &format!("{}/login/oauth/access_token", server.uri()),
    )
    .with_api_base(&server.uri());

    auth.restore().await.unwrap();
    assert_eq!(
        store.counts(),
        (0, 0, 0),
        "restore must stay offline and write-free"
    );

    auth.validate().await.unwrap();

    let (loads, saves, clears) = store.counts();
    assert_eq!(
        loads, 0,
        "validation reads the in-memory vault, not the session file"
    );
    assert_eq!(saves, 1, "a rotated refresh token must be persisted once");
    assert_eq!(clears, 0);
    let saved = store.snapshot().unwrap().app.unwrap();
    assert_eq!(saved["token"]["access_token"], "refreshed-token");

    json!({
        "scenario": "validation_refreshes_and_writes_once",
        "loads": loads,
        "saves": saves,
        "clears": clears,
        "expected": {"loads": 0, "saves": 1, "clears": 0},
        "restore_was_offline": true,
    })
}

/// Signing out clears both slots: one write while the other slot remains, then one delete.
async fn logout_clears_the_keychain_item() -> Value {
    let seed = Sessions {
        version: 2,
        app: Some(session("app-token", None, None)),
        invite: Some(session("invite-token", None, None)),
    };
    let store = RecordingStore::new(seed.clone());
    store.reset();
    let vault = SessionVault::new(store.clone(), seed);
    let app = AuthManager::new(
        HttpClient::new().unwrap(),
        Some("client-id".into()),
        vault.token_store(Slot::App),
    );
    let invite = AuthManager::new(
        HttpClient::new().unwrap(),
        Some("invite-client".into()),
        vault.token_store(Slot::Invite),
    );

    app.logout().await.unwrap();
    invite.logout().await.unwrap();

    let (loads, saves, clears) = store.counts();
    assert_eq!(loads, 0);
    assert_eq!(saves, 1, "removing one slot keeps the other in the item");
    assert_eq!(clears, 1, "removing the last slot deletes the item");
    assert!(store.snapshot().is_none());

    json!({
        "scenario": "logout_clears_the_item",
        "loads": loads,
        "saves": saves,
        "clears": clears,
        "expected": {"loads": 0, "saves": 1, "clears": 1},
    })
}

/// In-memory keychain backend for the migration and fallback scenarios.
struct FakeKeychain {
    items: Mutex<HashMap<String, String>>,
    available: AtomicBool,
}

impl FakeKeychain {
    fn with_items(items: &[(&str, String)]) -> Arc<Self> {
        Arc::new(Self {
            items: Mutex::new(
                items
                    .iter()
                    .map(|(account, payload)| (account.to_string(), payload.clone()))
                    .collect(),
            ),
            available: AtomicBool::new(true),
        })
    }

    fn unavailable() -> Arc<Self> {
        Arc::new(Self {
            items: Mutex::new(HashMap::new()),
            available: AtomicBool::new(false),
        })
    }

    fn contains(&self, account: &str) -> bool {
        self.items.lock().unwrap().contains_key(account)
    }
}

#[async_trait]
impl SessionKeychain for FakeKeychain {
    async fn get(&self, account: &str) -> Option<String> {
        self.items.lock().unwrap().get(account).cloned()
    }

    async fn set(&self, account: &str, payload: &str) -> bool {
        if !self.available.load(Ordering::SeqCst) {
            return false;
        }
        self.items
            .lock()
            .unwrap()
            .insert(account.to_string(), payload.to_string());
        true
    }

    async fn delete(&self, account: &str) -> std::result::Result<(), String> {
        if self.available.load(Ordering::SeqCst) {
            self.items.lock().unwrap().remove(account);
        }
        Ok(())
    }
}

/// The pre-v2 two-item layout merges into `syncraft/session` and removes the old copies, so an
/// upgrading install authorizes one item from then on.
async fn migrates_two_legacy_keychain_items() -> Value {
    let dir = tempfile::tempdir().unwrap();
    let app = session("legacy-app-token", None, None).to_string();
    let invite = session("legacy-invite-token", None, None).to_string();
    let keychain = FakeKeychain::with_items(&[("github", app), ("github-invites", invite)]);
    let store = KeyringSessionStore::with_keychain(
        dir.path().join("secrets.json"),
        dir.path().join("invite_secrets.json"),
        keychain.clone(),
    );

    let sessions = SessionStore::load(&store).await.unwrap().expect("merged");
    assert_eq!(
        sessions.app.unwrap()["token"]["access_token"],
        "legacy-app-token"
    );
    assert_eq!(
        sessions.invite.unwrap()["token"]["access_token"],
        "legacy-invite-token"
    );
    assert!(keychain.contains("session"), "the single item must exist");
    assert!(
        !keychain.contains("github"),
        "legacy app item must be removed"
    );
    assert!(
        !keychain.contains("github-invites"),
        "legacy invite item must be removed"
    );

    json!({
        "scenario": "migrate_two_legacy_keychain_items",
        "sessions": 2,
        "legacy_items_remaining": 0,
        "single_item_written": true,
    })
}

/// Without a keychain, the pre-envelope files merge into one owner-only envelope file.
async fn migrates_legacy_fallback_files() -> Value {
    let dir = tempfile::tempdir().unwrap();
    let fallback = dir.path().join("secrets.json");
    let legacy_invite = dir.path().join("invite_secrets.json");
    std::fs::write(
        &fallback,
        session("legacy-app-token", None, None).to_string(),
    )
    .unwrap();
    std::fs::write(
        &legacy_invite,
        session("legacy-invite-token", None, None).to_string(),
    )
    .unwrap();
    let store = KeyringSessionStore::with_keychain(
        fallback.clone(),
        legacy_invite.clone(),
        FakeKeychain::unavailable(),
    );

    let sessions = SessionStore::load(&store).await.unwrap().expect("merged");
    assert!(sessions.app.is_some());
    assert!(sessions.invite.is_some());
    assert!(
        !legacy_invite.exists(),
        "the legacy invite file must be removed"
    );
    let envelope: Value =
        serde_json::from_str(&tokio::fs::read_to_string(&fallback).await.unwrap()).unwrap();
    assert_eq!(envelope["version"], 2);
    assert_eq!(
        envelope["invite"]["token"]["access_token"],
        "legacy-invite-token"
    );

    json!({
        "scenario": "migrate_legacy_fallback_files",
        "sessions": 2,
        "legacy_file_removed": true,
        "fallback_envelope_version": 2,
    })
}

#[tokio::test]
async fn session_vault_e2e() {
    let mut scenarios = Vec::new();
    scenarios.push(core_startup_is_single_read_and_zero_writes().await);
    scenarios.push(login_writes_once_and_preserves_the_other_slot().await);
    scenarios.push(validation_refreshes_and_writes_once().await);
    scenarios.push(logout_clears_the_keychain_item().await);
    scenarios.push(migrates_two_legacy_keychain_items().await);
    scenarios.push(migrates_legacy_fallback_files().await);

    let generated_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let report = json!({
        "suite": "session_vault_e2e",
        "result": "pass",
        "generated_at_unix": generated_at,
        "crate_version": syncraft_core::version(),
        "scenarios": scenarios,
    });

    let artifact_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
    std::fs::create_dir_all(&artifact_dir).expect("create artifact directory");
    let artifact = artifact_dir.join("session-vault.json");
    std::fs::write(&artifact, serde_json::to_string_pretty(&report).unwrap())
        .expect("write session vault artifact");
    println!("session_vault_e2e passed; artifact: {}", artifact.display());
}
