//! End-to-end coverage for the seed field on the New World form.
//!
//! The GitHub side is real HTTP (wiremock), the runtime download is skipped through the
//! `skip_runtime_download` seam, and the assertion reads the `server.properties` body Syncraft
//! actually commits.
//!
//! Failure modes this test exists to catch:
//! - The seed is collected in the form but never reaches `server.properties`.
//! - The seed is written twice, or in a place other than `level-seed`.
//! - A seed with `=`, a newline, or a control character corrupts `server.properties`.
//! - A rejected seed still creates the repository.

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use serde_json::json;
use syncraft_core::github::auth::{GithubUser, NoopTokenStore, TokenStore};
use syncraft_core::models::NewWorldSettings;
use syncraft_core::{Core, CoreOptions, ErrorKind, Result};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct SeededTokenStore {
    payload: String,
    user: GithubUser,
}

#[async_trait]
impl TokenStore for SeededTokenStore {
    async fn load(&self) -> Result<Option<(String, GithubUser)>> {
        Ok(Some((self.payload.clone(), self.user.clone())))
    }

    async fn save(&self, _payload: &str) -> Result<bool> {
        Ok(false)
    }

    async fn clear(&self) -> Result<()> {
        Ok(())
    }
}

fn repo_json(name: &str, full_name: &str) -> serde_json::Value {
    json!({
        "id": 43,
        "name": name,
        "full_name": full_name,
        "private": true,
        "owner": {"login": "alice"},
        "default_branch": "main",
        "permissions": {"admin": true, "push": true, "pull": true}
    })
}

async fn core_for(data: &std::path::Path, server: &MockServer) -> Core {
    let user = GithubUser {
        login: "alice".into(),
        id: 1,
        name: Some("Alice".into()),
        avatar_url: None,
        html_url: None,
    };
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"login": "alice", "id": 1})))
        .mount(server)
        .await;
    let payload = json!({
        "token": {
            "access_token": "test-token",
            "refresh_token": null,
            "expires_at": null,
            "token_type": "bearer"
        },
        "user": user.clone()
    })
    .to_string();
    Core::load(CoreOptions {
        data_dir: Some(data.to_path_buf()),
        client_id: Some("test-client".into()),
        token_store: Some(Arc::new(SeededTokenStore { payload, user })),
        invite_token_store: Some(Arc::new(NoopTokenStore)),
        api_base: Some(server.uri()),
        allow_browser_open: false,
        skip_runtime_download: true,
        ..CoreOptions::default()
    })
    .await
    .unwrap()
}

async fn mock_github(server: &MockServer) {
    let repo = repo_json("syncraft-seeded-realm", "alice/syncraft-seeded-realm");
    Mock::given(method("POST"))
        .and(path("/user/repos"))
        .respond_with(ResponseTemplate::new(201).set_body_json(repo.clone()))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-seeded-realm"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo))
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path_regex(
            r"^/repos/alice/syncraft-seeded-realm/contents/.*",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": {"sha": "abc"}, "commit": {"sha": "def"}
        })))
        .mount(server)
        .await;
}

fn committed_text(requests: &[wiremock::Request], file: &str) -> String {
    let request = requests
        .iter()
        .find(|request| request.url.path().ends_with(&format!("/contents/{file}")))
        .unwrap_or_else(|| panic!("{file} should be committed when the world is created"));
    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    let encoded = body["content"].as_str().unwrap();
    String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn creates_a_world_with_the_chosen_seed() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    mock_github(&server).await;
    let core = core_for(dir.path(), &server).await;

    let settings = NewWorldSettings {
        hardcore: false,
        online_mode: true,
        pvp: true,
        allow_flight: false,
        seed: "Glowstone 42".into(),
    };
    let record = core
        .create_world_with_settings("Seeded Realm", "1.21.4", 4096, settings)
        .await
        .unwrap();
    assert_eq!(record.repo_name, "syncraft-seeded-realm");

    let requests = server.received_requests().await.unwrap();
    let properties = committed_text(&requests, "server.properties");
    assert!(
        properties.contains("level-seed=Glowstone 42"),
        "the seed must be committed in server.properties:\n{properties}"
    );
    assert!(
        properties
            .lines()
            .filter(|line| line.starts_with("level-seed="))
            .count()
            == 1,
        "the seed must appear exactly once:\n{properties}"
    );
    // The committed file is also what a clone would read back.
    let toml = committed_text(&requests, "syncraft.toml");
    assert!(toml.contains("minecraft_version = \"1.21.4\""), "{toml}");

    let artifact_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
    std::fs::create_dir_all(&artifact_dir).unwrap();
    let artifact = artifact_dir.join("new-world-seed.json");
    let report = json!({
        "scenario": "create a world from scratch with a seed",
        "world": record.repo_full_name,
        "seed": "Glowstone 42",
        "level_seed_lines": properties
            .lines()
            .filter(|line| line.starts_with("level-seed="))
            .collect::<Vec<_>>(),
        "syncraft_toml_version": toml
            .lines()
            .find(|line| line.starts_with("minecraft_version"))
            .unwrap_or_default(),
    });
    std::fs::write(&artifact, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!(
        "new_world_seed_e2e passed; artifact: {}",
        artifact.display()
    );
}

#[tokio::test]
async fn rejects_a_seed_that_would_break_server_properties() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    mock_github(&server).await;
    let core = core_for(dir.path(), &server).await;
    let before = server.received_requests().await.unwrap().len();

    for seed in ["bad=value", "line\nbreak", "bell\u{7}"] {
        let settings = NewWorldSettings {
            seed: seed.into(),
            ..NewWorldSettings::default()
        };
        let err = core
            .create_world_with_settings("Seeded Realm", "1.21.4", 4096, settings)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{seed:?}");
        assert!(err.message.contains("seed"), "{}", err.message);
    }
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests.len(),
        before,
        "an invalid seed must be refused before any GitHub request"
    );
    assert!(core.list_worlds().await.is_empty());
}
