//! End-to-end coverage for remote membership edits.
//!
//! Uses the real `syncraft.toml` Contents-API flow behind a wiremock GitHub and a real local clone.
//!
//! Failure modes this test exists to catch:
//! - A removed member surviving in the UI because the local clone's stale `syncraft.toml` wins.
//! - The join cache keeping the old members after a successful removal.
//! - The Contents-API commit still listing the removed member.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use serde_json::json;
use syncraft_core::github::auth::{GithubUser, NoopTokenStore, TokenStore};
use syncraft_core::models::{Member, WorldConfig};
use syncraft_core::sync::git::{SystemGit, WorldGit};
use syncraft_core::{Core, CoreOptions, Result};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const WORLD: &str = "syncraft-friends";
const REPO: &str = "alice/syncraft-friends";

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

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git should run for the member test");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}:\n{}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

struct Fixture {
    world: PathBuf,
    core: Core,
    server: MockServer,
    _dir: tempfile::TempDir,
}

async fn fixture(remote_config: &WorldConfig) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let remote = root.join("remote.git");
    git(
        root,
        &[
            "init",
            "--bare",
            "--initial-branch=main",
            remote.to_str().expect("remote path is UTF-8"),
        ],
    );

    let seed = root.join("seed");
    git(
        root,
        &[
            "init",
            "--initial-branch=main",
            seed.to_str().expect("seed path is UTF-8"),
        ],
    );
    git(&seed, &["config", "user.name", "Test"]);
    git(&seed, &["config", "user.email", "test@example.com"]);
    std::fs::write(seed.join("syncraft.toml"), remote_config.to_toml().unwrap()).unwrap();
    git(&seed, &["add", "-A"]);
    git(&seed, &["commit", "-m", "seed"]);
    git(
        &seed,
        &[
            "remote",
            "add",
            "origin",
            remote.to_str().expect("remote path is UTF-8"),
        ],
    );
    git(&seed, &["push", "-u", "origin", "main"]);

    let data = root.join("data");
    let world = data.join("worlds").join(WORLD);
    WorldGit::clone(
        Arc::new(SystemGit),
        remote.to_str().expect("remote path is UTF-8"),
        &world,
        None,
    )
    .await
    .unwrap();

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "login": "alice", "id": 1
        })))
        .mount(&server)
        .await;
    let encoded = base64::engine::general_purpose::STANDARD
        .encode(remote_config.to_toml().unwrap().as_bytes());
    Mock::given(method("GET"))
        .and(path(format!("/repos/{REPO}/contents/syncraft.toml")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "syncraft.toml",
            "path": "syncraft.toml",
            "sha": "old-sha",
            "size": remote_config.to_toml().unwrap().len(),
            "content": encoded,
            "encoding": "base64"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(format!("/repos/{REPO}/contents/syncraft.toml")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": {"sha": "new-sha"},
            "commit": {"sha": "commit-sha"}
        })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("/repos/{REPO}/collaborators/bob")))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let user = GithubUser {
        login: "alice".into(),
        id: 1,
        name: None,
        avatar_url: None,
        html_url: None,
    };
    let payload = json!({
        "token": {
            "access_token": "test-token",
            "refresh_token": null,
            "expires_at": null,
            "token_type": "bearer"
        },
        "user": user
    })
    .to_string();
    let core = Core::load(CoreOptions {
        data_dir: Some(data),
        client_id: Some("test-client".into()),
        token_store: Some(Arc::new(SeededTokenStore { payload, user })),
        invite_token_store: Some(Arc::new(NoopTokenStore)),
        api_base: Some(server.uri()),
        allow_browser_open: false,
        ..CoreOptions::default()
    })
    .await
    .unwrap();

    Fixture {
        world,
        core,
        server,
        _dir: dir,
    }
}

#[tokio::test]
async fn removing_a_member_updates_remote_state_without_waiting_for_the_clone_to_fetch() {
    let mut config = WorldConfig::new_owned("Friends", "1.21.4", "alice");
    config.members.push(Member {
        github: "bob".into(),
        iroh_id: "bob-device".into(),
    });
    let fixture = fixture(&config).await;

    assert!(
        std::fs::read_to_string(fixture.world.join("syncraft.toml"))
            .unwrap()
            .contains("bob"),
        "the clone starts with bob in its local syncraft.toml"
    );

    fixture.core.remove_member(WORLD, "bob").await.unwrap();

    let state = fixture.core.world_state(WORLD).await.unwrap();
    assert!(
        state.config.member("bob").is_none(),
        "the open world must use the remote syncraft.toml, not the stale clone"
    );

    let cards = fixture.core.list_worlds().await;
    let card_config = cards[0]
        .config
        .as_ref()
        .expect("the world card should keep its config");
    assert!(
        card_config.member("bob").is_none(),
        "the cached remote config must feed world cards immediately"
    );

    let requests = fixture.server.received_requests().await.unwrap();
    let put = requests
        .iter()
        .find(|request| request.method.as_str() == "PUT")
        .expect("removal should commit syncraft.toml");
    let body: serde_json::Value = serde_json::from_slice(&put.body).unwrap();
    let content = body["content"].as_str().expect("content is base64");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(content.split_whitespace().collect::<String>())
        .unwrap();
    let committed = String::from_utf8(decoded).unwrap();
    assert!(
        !committed.contains("bob"),
        "the remote commit must no longer list the removed member:\n{committed}"
    );
}
