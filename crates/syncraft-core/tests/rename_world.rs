//! End-to-end coverage for renaming a server from its Settings tab.
//!
//! The Git side is real (a local bare repository stands in for GitHub) and join mode uses the
//! Contents API behind wiremock.
//!
//! Failure modes this test exists to catch:
//! - Changing only the local index or only `syncraft.toml`, leaving the two out of step.
//! - Renaming the display name without renaming the GitHub repository (or vice versa).
//! - Forgetting to move the local folder, the preferences key, or the index entry.
//! - Renaming while hosting, with a host lock, or with unsynced local work.
//! - Join-mode renaming skipping the Contents API and leaving GitHub with the old name.
//! - Another device's stale index hiding a newer name from `syncraft.toml`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use chrono::Utc;
use serde_json::json;
use syncraft_core::github::auth::{GithubUser, NoopTokenStore, TokenStore};
use syncraft_core::models::{LockFile, WorldConfig, WorldIndex, WorldRecord};
use syncraft_core::sync::git::{SystemGit, WorldGit};
use syncraft_core::{Core, CoreOptions, ErrorKind, Result};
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
        .expect("git should run for the rename test");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}:\n{}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn write_file(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

fn repo_json(name: &str, full_name: &str, private: bool) -> serde_json::Value {
    json!({
        "id": 42,
        "name": name,
        "full_name": full_name,
        "private": private,
        "owner": {"login": "alice"},
        "default_branch": "main",
        "permissions": {"admin": true, "push": true, "pull": true}
    })
}

fn seed_remote_at(root: &Path, relative: &str, files: &[(&str, &[u8])]) -> PathBuf {
    let bare = root.join(relative);
    if let Some(parent) = bare.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    git(
        root,
        &[
            "init",
            "--bare",
            "--initial-branch=main",
            bare.to_str().expect("bare path is UTF-8"),
        ],
    );
    let work = root.join(format!("seed-work-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "--initial-branch=main"]);
    git(&work, &["config", "user.name", "Syncraft Test"]);
    git(&work, &["config", "user.email", "syncraft@example.com"]);
    for (relative, bytes) in files {
        write_file(&work, relative, bytes);
    }
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-m", "seed"]);
    git(
        &work,
        &["push", bare.to_str().expect("bare path is UTF-8"), "main"],
    );
    bare
}

fn remote_file(root: &Path, remote: &Path, relative: &str) -> String {
    git(
        root,
        &[
            "--git-dir",
            remote.to_str().expect("remote path is UTF-8"),
            "show",
            &format!("main:{relative}"),
        ],
    )
}

async fn local_world(root: &Path, repo_name: &str, config_name: &str) -> (PathBuf, PathBuf) {
    let config = WorldConfig::new_owned(config_name, "1.21.4", "alice");
    let toml = config.to_toml().unwrap();
    let bare = seed_remote_at(
        root,
        "remote.git",
        &[
            ("syncraft.toml", toml.as_bytes()),
            ("world/level.dat", b"level"),
        ],
    );
    let data = root.join("data");
    let world = data.join("worlds").join(repo_name);
    std::fs::create_dir_all(world.parent().unwrap()).unwrap();
    WorldGit::clone(
        Arc::new(SystemGit),
        bare.to_str().expect("bare path is UTF-8"),
        &world,
        None,
    )
    .await
    .unwrap();
    (data, bare)
}

async fn core_for(data: &Path, server: &MockServer) -> Core {
    core_for_with_base(data, server, None).await
}

async fn core_for_with_base(
    data: &Path,
    server: &MockServer,
    git_remote_base: Option<&Path>,
) -> Core {
    let user = GithubUser {
        login: "alice".into(),
        id: 1,
        name: Some("Alice".into()),
        avatar_url: None,
        html_url: None,
    };
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "login": "alice", "id": 1
        })))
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
        git_remote_base: git_remote_base.map(|base| base.to_string_lossy().replace('\\', "/")),
        allow_browser_open: false,
        ..CoreOptions::default()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn renames_a_cloned_world_and_pushes_the_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // The new display name produces the same repository slug, so this test covers the display
    // name and the pushed syncraft.toml without a repository rename.
    let (data, bare) = local_world(root, "syncraft-new-name", "Old Name").await;
    let server = MockServer::start().await;
    let core = core_for(&data, &server).await;

    let outcome = core
        .rename_world("syncraft-new-name", "New Name")
        .await
        .unwrap();
    assert!(outcome.pushed);
    assert_eq!(outcome.record.name, "New Name");
    assert_eq!(
        outcome.record.repo_name, "syncraft-new-name",
        "the repository keeps its name when the slug is unchanged"
    );

    let local = WorldConfig::load(
        &data
            .join("worlds")
            .join("syncraft-new-name")
            .join("syncraft.toml"),
    )
    .unwrap();
    assert_eq!(local.name, "New Name");
    let pushed = remote_file(root, &bare, "syncraft.toml");
    assert!(pushed.contains("name = \"New Name\""), "{pushed}");

    let cards = core.list_worlds().await;
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].record.name, "New Name");
    assert_eq!(cards[0].record.repo_name, "syncraft-new-name");
}

#[tokio::test]
async fn renames_a_cloned_world_repository_and_migrates_local_state() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = WorldConfig::new_owned("Old Name", "1.21.4", "alice");
    let toml = config.to_toml().unwrap();
    let old_remote = seed_remote_at(
        root,
        "remotes/alice/syncraft-old-name.git",
        &[
            ("syncraft.toml", toml.as_bytes()),
            ("world/level.dat", b"level"),
        ],
    );
    let new_remote = root.join("remotes/alice/syncraft-new-name.git");
    git(
        root,
        &[
            "clone",
            "--bare",
            old_remote.to_str().expect("old remote path is UTF-8"),
            new_remote.to_str().expect("new remote path is UTF-8"),
        ],
    );
    let data = root.join("data");
    let old_dir = data.join("worlds").join("syncraft-old-name");
    std::fs::create_dir_all(old_dir.parent().unwrap()).unwrap();
    WorldGit::clone(
        Arc::new(SystemGit),
        old_remote.to_str().expect("old remote path is UTF-8"),
        &old_dir,
        None,
    )
    .await
    .unwrap();

    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/alice/syncraft-old-name"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-new-name",
            "alice/syncraft-new-name",
            true,
        )))
        .mount(&server)
        .await;
    let core = core_for_with_base(&data, &server, Some(&root.join("remotes"))).await;
    let mut prefs = core.config().await.prefs("syncraft-old-name");
    prefs.ram_mb = 6144;
    core.set_prefs("syncraft-old-name", prefs).await.unwrap();

    let outcome = core
        .rename_world("syncraft-old-name", "New Name")
        .await
        .unwrap();
    assert!(outcome.pushed);
    assert_eq!(outcome.record.repo_name, "syncraft-new-name");
    assert_eq!(outcome.record.repo_full_name, "alice/syncraft-new-name");
    assert_eq!(outcome.record.name, "New Name");

    let new_dir = data.join("worlds").join("syncraft-new-name");
    assert!(!old_dir.exists());
    assert!(new_dir.join("world/level.dat").is_file());
    let saved = WorldConfig::load(&new_dir.join("syncraft.toml")).unwrap();
    assert_eq!(saved.name, "New Name");
    assert!(remote_file(root, &new_remote, "syncraft.toml").contains("name = \"New Name\""));
    assert!(remote_file(root, &old_remote, "syncraft.toml").contains("name = \"Old Name\""));

    let moved = core.config().await.prefs("syncraft-new-name");
    assert_eq!(moved.ram_mb, 6144);
    assert_eq!(
        core.config().await.prefs("syncraft-old-name").ram_mb,
        syncraft_core::config::DEFAULT_RAM_MB,
        "the old preference key must not survive"
    );
    let cards = core.list_worlds().await;
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].record.repo_name, "syncraft-new-name");
    assert_eq!(cards[0].record.name, "New Name");

    let requests = server.received_requests().await.unwrap();
    let patch = requests
        .iter()
        .find(|request| request.method == wiremock::http::Method::PATCH)
        .expect("the GitHub repository must be renamed");
    let body: serde_json::Value = serde_json::from_slice(&patch.body).unwrap();
    assert_eq!(body["name"], "syncraft-new-name");
    assert_eq!(body["private"], true);
}

#[tokio::test]
async fn rename_refuses_a_dirty_local_copy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (data, bare) = local_world(root, WORLD, "Old Name").await;
    write_file(&data.join("worlds").join(WORLD), "notes.txt", b"unsynced");
    let server = MockServer::start().await;
    let core = core_for(&data, &server).await;

    let err = core.rename_world(WORLD, "New Name").await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(err.message.contains("local changes"), "{}", err.message);
    assert!(remote_file(root, &bare, "syncraft.toml").contains("name = \"Old Name\""));
}

#[tokio::test]
async fn rename_refuses_while_a_host_lock_exists() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (data, _bare) = local_world(root, WORLD, "Old Name").await;
    let lock = LockFile::new("alice", "Alice-PC", "iroh-alice");
    lock.save(&data.join("worlds").join(WORLD).join("host.lock.json"))
        .unwrap();
    let server = MockServer::start().await;
    let core = core_for(&data, &server).await;

    let err = core.rename_world(WORLD, "New Name").await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(
        err.message.to_ascii_lowercase().contains("host lock"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn renames_a_join_mode_world_and_its_github_repository() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let data = root.join("data");
    std::fs::create_dir_all(data.join("worlds")).unwrap();
    let config = WorldConfig::new_owned("Old Name", "1.21.4", "alice");
    let toml = config.to_toml().unwrap();
    let encoded = base64::engine::general_purpose::STANDARD.encode(toml.as_bytes());
    WorldIndex {
        schema: syncraft_core::models::INDEX_SCHEMA,
        worlds: vec![WorldRecord {
            repo_name: "syncraft-old-name".into(),
            repo_full_name: "alice/syncraft-old-name".into(),
            owner: "alice".into(),
            name: "Old Name".into(),
            minecraft_version: "1.21.4".into(),
            added_at: Utc::now(),
        }],
        removed: Vec::new(),
    }
    .save(&data.join("worlds.json"))
    .unwrap();

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/alice/syncraft-old-name/contents/host.lock.json",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/alice/syncraft-old-name/contents/syncraft.toml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "syncraft.toml",
            "path": "syncraft.toml",
            "sha": "config-sha",
            "content": encoded,
            "encoding": "base64"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/alice/syncraft-old-name"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-new-name",
            "alice/syncraft-new-name",
            true,
        )))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/repos/alice/syncraft-new-name/contents/syncraft.toml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": {"sha": "new-sha"},
            "commit": {"sha": "commit-sha"}
        })))
        .mount(&server)
        .await;

    let core = core_for(&data, &server).await;
    let outcome = core
        .rename_world("syncraft-old-name", "New Name")
        .await
        .unwrap();
    assert!(outcome.pushed);
    assert_eq!(outcome.record.repo_name, "syncraft-new-name");
    assert_eq!(outcome.record.repo_full_name, "alice/syncraft-new-name");
    assert_eq!(outcome.record.name, "New Name");

    let requests = server.received_requests().await.unwrap();
    let patch = requests
        .iter()
        .find(|request| request.method == wiremock::http::Method::PATCH)
        .expect("join mode must rename the GitHub repository");
    let body: serde_json::Value = serde_json::from_slice(&patch.body).unwrap();
    assert_eq!(body["name"], "syncraft-new-name");
    let put = requests
        .iter()
        .find(|request| request.method == wiremock::http::Method::PUT)
        .expect("join mode must write syncraft.toml through the Contents API");
    assert_eq!(
        put.url.path(),
        "/repos/alice/syncraft-new-name/contents/syncraft.toml"
    );
    let body: serde_json::Value = serde_json::from_slice(&put.body).unwrap();
    assert_eq!(body["sha"], "config-sha");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(body["content"].as_str().unwrap())
        .unwrap();
    assert!(
        String::from_utf8(decoded)
            .unwrap()
            .contains("name = \"New Name\"")
    );
    assert_eq!(
        core.list_worlds().await[0].record.repo_name,
        "syncraft-new-name"
    );
}

#[tokio::test]
async fn a_stale_index_does_not_hide_a_renamed_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (data, _bare) = local_world(root, WORLD, "New Name").await;
    WorldIndex {
        schema: syncraft_core::models::INDEX_SCHEMA,
        worlds: vec![WorldRecord {
            repo_name: WORLD.into(),
            repo_full_name: REPO.into(),
            owner: "alice".into(),
            name: "Old Name".into(),
            minecraft_version: "1.21.4".into(),
            added_at: Utc::now(),
        }],
        removed: Vec::new(),
    }
    .save(&data.join("worlds.json"))
    .unwrap();
    let server = MockServer::start().await;
    let core = core_for(&data, &server).await;

    let cards = core.list_worlds().await;
    assert_eq!(cards[0].record.name, "New Name");
    let state = core.world_state(WORLD).await.unwrap();
    assert_eq!(state.config.name, "New Name");
    assert_eq!(state.record.name, "New Name");
}
