//! End-to-end coverage for changing an existing world's Minecraft version from Settings.
//!
//! Git is real (a local bare repository stands in for GitHub) and join mode uses the Contents API
//! behind wiremock. Mojang's version manifest is served by wiremock through the
//! `mojang_manifest_url` seam, so no network is required.
//!
//! Failure modes this test exists to catch:
//! - The version changes only in the local index, leaving `syncraft.toml` (and every other device)
//!   on the old version.
//! - The change is accepted without checking that Minecraft has a vanilla server for that version.
//! - A typo in the version is stored and only fails when the next host starts a server.
//! - The change goes through while hosting, while another device holds the host lock, or on top of
//!   unpushed local work.
//! - An invited host (non-owner member) is refused, or an outsider is allowed.
//! - Join mode skips the Contents API and leaves GitHub on the old version.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use chrono::Utc;
use serde_json::json;
use syncraft_core::github::auth::{GithubUser, NoopTokenStore, TokenStore};
use syncraft_core::models::{INDEX_SCHEMA, LockFile, Member, WorldConfig, WorldIndex, WorldRecord};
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
        .expect("git should run for the version test");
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

async fn local_world(root: &Path, version: &str) -> (PathBuf, PathBuf) {
    local_world_with_members(root, version, &[]).await
}

async fn local_world_with_members(
    root: &Path,
    version: &str,
    members: &[&str],
) -> (PathBuf, PathBuf) {
    let mut config = WorldConfig::new_owned("Friends", version, "alice");
    for member in members {
        config.members.push(Member {
            github: (*member).to_string(),
            iroh_id: String::new(),
        });
    }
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
    let world = data.join("worlds").join(WORLD);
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

async fn mock_mojang(server: &MockServer, versions: &[(&str, u32)]) {
    let entries: Vec<serde_json::Value> = versions
        .iter()
        .map(|(id, _)| {
            json!({
                "id": id,
                "type": "release",
                "url": format!("{}/versions/{id}.json", server.uri()),
                "releaseTime": "2025-01-01T00:00:00+00:00"
            })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "latest": {"release": versions[0].0, "snapshot": versions[0].0},
            "versions": entries
        })))
        .mount(server)
        .await;
    for (id, java_major) in versions {
        Mock::given(method("GET"))
            .and(path(format!("/versions/{id}.json")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": id,
                "javaVersion": {"component": "java-runtime-delta", "majorVersion": java_major},
                "downloads": {
                    "server": {
                        "sha1": "0000000000000000000000000000000000000000",
                        "size": 1024,
                        "url": format!("{}/server-{id}.jar", server.uri())
                    }
                }
            })))
            .mount(server)
            .await;
    }
}

async fn core_for(data: &Path, server: &MockServer, login: &str) -> Core {
    let user = GithubUser {
        login: login.into(),
        id: 1,
        name: None,
        avatar_url: None,
        html_url: None,
    };
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"login": login, "id": 1}))
                .insert_header("content-type", "application/json"),
        )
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
        mojang_manifest_url: Some(format!("{}/manifest.json", server.uri())),
        allow_browser_open: false,
        skip_runtime_download: true,
        ..CoreOptions::default()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn changes_a_cloned_world_version_and_pushes_the_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (data, bare) = local_world(root, "1.21.4").await;
    let server = MockServer::start().await;
    mock_mojang(&server, &[("1.21.5", 21)]).await;
    let core = core_for(&data, &server, "alice").await;

    let outcome = core.change_world_version(WORLD, "1.21.5").await.unwrap();
    assert!(outcome.pushed);
    assert_eq!(outcome.record.minecraft_version, "1.21.5");
    assert_eq!(outcome.java_major, 21);
    assert!(outcome.detail.is_none());

    let local = WorldConfig::load(&data.join("worlds").join(WORLD).join("syncraft.toml")).unwrap();
    assert_eq!(local.minecraft_version, "1.21.5");
    let pushed = remote_file(root, &bare, "syncraft.toml");
    assert!(
        pushed.contains("minecraft_version = \"1.21.5\""),
        "{pushed}"
    );

    let card = &core.list_worlds().await[0];
    assert_eq!(card.record.minecraft_version, "1.21.5");

    let stored = WorldIndex::load(&data.join("worlds.json")).unwrap();
    assert_eq!(stored.worlds[0].minecraft_version, "1.21.5");

    // Checking the version must not download the server jar; the next host does that.
    let requests = server.received_requests().await.unwrap();
    assert!(
        !requests
            .iter()
            .any(|request| request.url.path().starts_with("/server-")),
        "changing the version should only read metadata"
    );

    let artifact_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
    std::fs::create_dir_all(&artifact_dir).unwrap();
    let artifact = artifact_dir.join("world-version.json");
    let report = json!({
        "scenario": "move an existing world from 1.21.4 to 1.21.5",
        "world": REPO,
        "from": "1.21.4",
        "to": outcome.record.minecraft_version.clone(),
        "java_major": outcome.java_major,
        "pushed": outcome.pushed,
        "local_syncraft_toml_version": local.minecraft_version,
        "remote_syncraft_toml_contains_new_version": pushed.contains("1.21.5"),
        "index_version": stored.worlds[0].minecraft_version,
        "server_jar_downloaded": false,
    });
    std::fs::write(&artifact, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!("world_version_e2e passed; artifact: {}", artifact.display());
}

#[tokio::test]
async fn an_unknown_version_is_refused_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (data, bare) = local_world(root, "1.21.4").await;
    let server = MockServer::start().await;
    mock_mojang(&server, &[("1.21.5", 21)]).await;
    let core = core_for(&data, &server, "alice").await;

    let err = core
        .change_world_version(WORLD, "1.99.9")
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert!(err.message.contains("1.99.9"), "{}", err.message);

    let local = WorldConfig::load(&data.join("worlds").join(WORLD).join("syncraft.toml")).unwrap();
    assert_eq!(local.minecraft_version, "1.21.4");
    assert!(remote_file(root, &bare, "syncraft.toml").contains("1.21.4"));
}

#[tokio::test]
async fn changing_the_version_requires_a_clean_local_copy_and_no_host_lock() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (data, _bare) = local_world(root, "1.21.4").await;
    let server = MockServer::start().await;
    mock_mojang(&server, &[("1.21.5", 21)]).await;
    let core = core_for(&data, &server, "alice").await;

    let lock = LockFile::new("alice", "Alice-PC", "iroh-alice");
    lock.save(&data.join("worlds").join(WORLD).join("host.lock.json"))
        .unwrap();
    let err = core
        .change_world_version(WORLD, "1.21.5")
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(
        err.message.to_ascii_lowercase().contains("host lock"),
        "{}",
        err.message
    );

    // A dirty clone is refused as well, even without a lock.
    std::fs::remove_file(data.join("worlds").join(WORLD).join("host.lock.json")).unwrap();
    write_file(&data.join("worlds").join(WORLD), "notes.txt", b"unsynced");
    let err = core
        .change_world_version(WORLD, "1.21.5")
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(err.message.contains("local changes"), "{}", err.message);
}

#[tokio::test]
async fn an_invited_host_can_change_the_version() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Bob is an invited member, not the owner, and the one hosting this world in practice.
    let (data, bare) = local_world_with_members(root, "1.21.4", &["bob"]).await;
    let server = MockServer::start().await;
    mock_mojang(&server, &[("1.21.5", 21)]).await;
    let core = core_for(&data, &server, "bob").await;

    let outcome = core.change_world_version(WORLD, "1.21.5").await.unwrap();
    assert!(outcome.pushed);
    assert_eq!(outcome.record.minecraft_version, "1.21.5");
    assert!(
        remote_file(root, &bare, "syncraft.toml").contains("minecraft_version = \"1.21.5\""),
        "a host's version change must still be pushed to GitHub"
    );
    let local = WorldConfig::load(&data.join("worlds").join(WORLD).join("syncraft.toml")).unwrap();
    assert_eq!(local.minecraft_version, "1.21.5");

    let artifact_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
    std::fs::create_dir_all(&artifact_dir).unwrap();
    let artifact = artifact_dir.join("world-version-host.json");
    let report = json!({
        "scenario": "an invited host, not the owner, changes the Minecraft version",
        "world": REPO,
        "owner": "alice",
        "changed_by": "bob",
        "actor_is_owner": false,
        "from": "1.21.4",
        "to": outcome.record.minecraft_version,
        "pushed": outcome.pushed,
        "local_syncraft_toml_version": local.minecraft_version,
        "remote_syncraft_toml_contains_new_version": remote_file(root, &bare, "syncraft.toml")
            .contains("1.21.5"),
    });
    std::fs::write(&artifact, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!(
        "world_version_host_e2e passed; artifact: {}",
        artifact.display()
    );
}

#[tokio::test]
async fn a_non_member_cannot_change_the_version() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (data, _bare) = local_world(root, "1.21.4").await;
    let server = MockServer::start().await;
    mock_mojang(&server, &[("1.21.5", 21)]).await;
    let core = core_for(&data, &server, "bob").await;

    let err = core
        .change_world_version(WORLD, "1.21.5")
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Auth);
    assert!(
        err.message.to_ascii_lowercase().contains("member"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn changes_a_join_mode_world_through_the_contents_api() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let data = root.join("data");
    std::fs::create_dir_all(data.join("worlds")).unwrap();
    let mut config = WorldConfig::new_owned("Friends", "1.21.4", "alice");
    config.members.push(Member {
        github: "bob".into(),
        iroh_id: String::new(),
    });
    let toml = config.to_toml().unwrap();
    let encoded = base64::engine::general_purpose::STANDARD.encode(toml.as_bytes());
    WorldIndex {
        schema: INDEX_SCHEMA,
        worlds: vec![WorldRecord {
            repo_name: WORLD.into(),
            repo_full_name: REPO.into(),
            owner: "alice".into(),
            name: "Friends".into(),
            minecraft_version: "1.21.4".into(),
            added_at: Utc::now(),
        }],
        removed: Vec::new(),
    }
    .save(&data.join("worlds.json"))
    .unwrap();

    let server = MockServer::start().await;
    mock_mojang(&server, &[("1.21.5", 21)]).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{REPO}/contents/host.lock.json")))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{REPO}/contents/syncraft.toml")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "syncraft.toml",
            "path": "syncraft.toml",
            "sha": "config-sha",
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

    let core = core_for(&data, &server, "bob").await;
    let outcome = core.change_world_version(WORLD, "1.21.5").await.unwrap();
    assert!(outcome.pushed);
    assert_eq!(outcome.record.minecraft_version, "1.21.5");

    let requests = server.received_requests().await.unwrap();
    let put = requests
        .iter()
        .find(|request| request.method == wiremock::http::Method::PUT)
        .expect("join mode must write syncraft.toml through the Contents API");
    let body: serde_json::Value = serde_json::from_slice(&put.body).unwrap();
    assert_eq!(body["sha"], "config-sha");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(body["content"].as_str().unwrap())
        .unwrap();
    let written = String::from_utf8(decoded).unwrap();
    assert!(
        written.contains("minecraft_version = \"1.21.5\""),
        "{written}"
    );
    assert_eq!(
        core.list_worlds().await[0].record.minecraft_version,
        "1.21.5"
    );
}
