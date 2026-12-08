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
use wiremock::matchers::{header, method, path};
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
    data: PathBuf,
    remote: PathBuf,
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
        data_dir: Some(data.clone()),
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
        data,
        remote,
        core,
        server,
        _dir: dir,
    }
}

async fn core_for(data: &Path, server: &MockServer, token: &str, user: GithubUser) -> Core {
    let payload = json!({
        "token": {
            "access_token": token,
            "refresh_token": null,
            "expires_at": null,
            "token_type": "bearer"
        },
        "user": user
    })
    .to_string();
    Core::load(CoreOptions {
        data_dir: Some(data.to_path_buf()),
        client_id: Some("test-client".into()),
        token_store: Some(Arc::new(SeededTokenStore { payload, user })),
        invite_token_store: Some(Arc::new(NoopTokenStore)),
        api_base: Some(server.uri()),
        allow_browser_open: false,
        ..CoreOptions::default()
    })
    .await
    .unwrap()
}

async fn member_device(
    fixture: &Fixture,
    extra_worlds: &[serde_json::Value],
) -> (PathBuf, PathBuf) {
    let member_data = fixture.data.with_file_name("member-data");
    std::fs::create_dir_all(member_data.join("worlds")).unwrap();
    let member_world = member_data.join("worlds").join(WORLD);
    WorldGit::clone(
        Arc::new(SystemGit),
        fixture.remote.to_str().expect("remote path is UTF-8"),
        &member_world,
        None,
    )
    .await
    .unwrap();
    let mut worlds = vec![json!({
        "repo_name": WORLD,
        "repo_full_name": REPO,
        "owner": "alice",
        "name": "Friends",
        "minecraft_version": "1.21.4",
        "added_at": "2026-01-01T00:00:00Z"
    })];
    worlds.extend_from_slice(extra_worlds);
    let index = json!({ "schema": 1, "worlds": worlds });
    std::fs::write(
        member_data.join("worlds.json"),
        serde_json::to_vec_pretty(&index).unwrap(),
    )
    .unwrap();
    (member_data, member_world)
}

fn bob() -> GithubUser {
    GithubUser {
        login: "bob".into(),
        id: 2,
        name: None,
        avatar_url: None,
        html_url: None,
    }
}

async fn mount_bob_user(server: &MockServer, token: &str) -> String {
    let header_value = format!("Bearer {token}");
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", header_value.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "login": "bob", "id": 2
        })))
        .with_priority(1)
        .mount(server)
        .await;
    header_value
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

/// The member's device, not the owner's. After the owner removes bob, bob's app must reconcile
/// its local world list with GitHub and drop the orphaned entry without destroying local data.
///
/// Failure modes this test exists to catch:
/// - The listing surviving because `/user/repos` only ever adds worlds, never removes them.
/// - A 404 from `GET /repos/{owner}/{repo}` and `syncraft.toml` leaving the stale card in place.
/// - The startup index rebuild resurrecting the world from the local clone after a restart.
/// - A transient 500 being mistaken for lost access and deleting a world that is still valid.
/// - Silently deleting the removed member's local copy.
#[tokio::test]
async fn a_removed_members_app_drops_the_orphaned_listing_and_keeps_the_local_copy() {
    let mut config = WorldConfig::new_owned("Friends", "1.21.4", "alice");
    config.members.push(Member {
        github: "bob".into(),
        iroh_id: "bob-device".into(),
    });
    let fixture = fixture(&config).await;

    // Bob's device: a real clone of the shared world plus a second listing whose access check
    // will fail transiently during reconciliation.
    let (member_data, member_world) = member_device(
        &fixture,
        &[json!({
            "repo_name": "syncraft-other",
            "repo_full_name": "alice/syncraft-other",
            "owner": "alice",
            "name": "Other",
            "minecraft_version": "1.21.4",
            "added_at": "2026-01-01T00:00:00Z"
        })],
    )
    .await;

    let bob_token = "bob-token";
    let bob = bob();
    let bob_header = mount_bob_user(&fixture.server, bob_token).await;
    // GitHub after the removal: bob's repository list no longer includes the world and the
    // repository itself is invisible. The second world's check fails with a 500 instead.
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .and(header("authorization", bob_header.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{REPO}")))
        .and(header("authorization", bob_header.clone()))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{REPO}/contents/syncraft.toml")))
        .and(header("authorization", bob_header.clone()))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-other"))
        .and(header("authorization", bob_header))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({
            "message": "Server error"
        })))
        .with_priority(1)
        .mount(&fixture.server)
        .await;

    let member = core_for(&member_data, &fixture.server, bob_token, bob.clone()).await;
    let before = member.list_worlds().await;
    assert_eq!(before.len(), 2, "bob starts with both worlds");

    fixture.core.remove_member(WORLD, "bob").await.unwrap();

    let after = member.refresh_all_remote_states().await;
    assert_eq!(
        after.len(),
        1,
        "the orphaned world disappears from bob's list"
    );
    assert_eq!(after[0].record.repo_name, "syncraft-other");
    assert!(
        member_world.join(".git").exists(),
        "the removed member's local copy must not be deleted silently"
    );

    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(member_data.join("worlds.json")).unwrap()).unwrap();
    let rows = persisted["worlds"].as_array().unwrap();
    assert!(rows.iter().all(|row| row["repo_name"] != WORLD));
    let removed = persisted["removed"]
        .as_array()
        .expect("the removed marker is persisted");
    assert!(removed.iter().any(|row| row == WORLD));

    drop(member);
    let restarted = core_for(&member_data, &fixture.server, bob_token, bob).await;
    let after_restart = restarted.list_worlds().await;
    assert_eq!(
        after_restart.len(),
        1,
        "a restart must not resurrect the orphaned world from its local clone"
    );
    assert_eq!(after_restart[0].record.repo_name, "syncraft-other");

    let artifact_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
    std::fs::create_dir_all(&artifact_dir).unwrap();
    let artifact = artifact_dir.join("member-removal.json");
    let report = json!({
        "scenario": "the owner removes bob; bob's app reconciles with GitHub",
        "removed_world": REPO,
        "member_listing_before": before.len(),
        "member_listing_after": after.len(),
        "local_copy_kept": member_world.join(".git").exists(),
        "removed_marker_persisted": persisted["removed"].clone(),
        "member_listing_after_restart": after_restart.len(),
        "transient_access_check_failure_kept": "syncraft-other",
    });
    std::fs::write(&artifact, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!(
        "member_removal_e2e passed; artifact: {}",
        artifact.display()
    );
}

/// Membership, not repository access, decides whether a world belongs in an account's list: after
/// the owner removes the `syncraft.toml` entry, the member's app must drop the listing even when
/// GitHub still lets the member read the repository. A world the account owns is never dropped
/// because an incomplete GitHub App installation hid it from `/user/repos`.
#[tokio::test]
async fn a_member_removed_from_syncraft_toml_is_dropped_even_with_repository_access() {
    let mut config = WorldConfig::new_owned("Friends", "1.21.4", "alice");
    config.members.push(Member {
        github: "bob".into(),
        iroh_id: "bob-device".into(),
    });
    let fixture = fixture(&config).await;

    let (member_data, member_world) = member_device(
        &fixture,
        &[json!({
            "repo_name": "syncraft-bobs-own",
            "repo_full_name": "bob/syncraft-bobs-own",
            "owner": "bob",
            "name": "Bob's Own",
            "minecraft_version": "1.21.4",
            "added_at": "2026-01-01T00:00:00Z"
        })],
    )
    .await;

    let bob_token = "bob-token";
    let bob_user = bob();
    let bob_header = mount_bob_user(&fixture.server, bob_token).await;

    // GitHub after the removal: the collaborator deletion lagged, so bob can still read the
    // repository, but `syncraft.toml` no longer lists him. His own world is missing from
    // `/user/repos` because the app installation is incomplete.
    let alice_only = WorldConfig::new_owned("Friends", "1.21.4", "alice");
    let alice_only_b64 =
        base64::engine::general_purpose::STANDARD.encode(alice_only.to_toml().unwrap().as_bytes());
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .and(header("authorization", bob_header.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": 1,
            "name": WORLD,
            "full_name": REPO,
            "private": true,
            "owner": {"login": "alice"},
            "default_branch": "main"
        }])))
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{REPO}")))
        .and(header("authorization", bob_header.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1,
            "name": WORLD,
            "full_name": REPO,
            "private": true,
            "owner": {"login": "alice"},
            "default_branch": "main"
        })))
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{REPO}/contents/syncraft.toml")))
        .and(header("authorization", bob_header.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "syncraft.toml",
            "path": "syncraft.toml",
            "sha": "alice-only-sha",
            "content": alice_only_b64,
            "encoding": "base64"
        })))
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/bob/syncraft-bobs-own"))
        .and(header("authorization", bob_header))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
        .with_priority(1)
        .mount(&fixture.server)
        .await;

    let member = core_for(&member_data, &fixture.server, bob_token, bob_user.clone()).await;
    assert_eq!(member.list_worlds().await.len(), 2);

    fixture.core.remove_member(WORLD, "bob").await.unwrap();

    let after = member.refresh_all_remote_states().await;
    assert_eq!(after.len(), 1, "only bob's own world survives");
    assert_eq!(after[0].record.repo_name, "syncraft-bobs-own");
    assert!(member_world.join(".git").exists());

    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(member_data.join("worlds.json")).unwrap()).unwrap();
    assert!(
        persisted["removed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row == WORLD)
    );

    drop(member);
    let restarted = core_for(&member_data, &fixture.server, bob_token, bob_user).await;
    let after_restart = restarted.list_worlds().await;
    assert_eq!(after_restart.len(), 1);
    assert_eq!(after_restart[0].record.repo_name, "syncraft-bobs-own");

    let artifact_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
    std::fs::create_dir_all(&artifact_dir).unwrap();
    let artifact = artifact_dir.join("member-removal-membership.json");
    let report = json!({
        "scenario": "the owner removes bob from syncraft.toml; bob can still read the repository",
        "removed_world": REPO,
        "member_listing_after": after.len(),
        "local_copy_kept": member_world.join(".git").exists(),
        "removed_marker_persisted": persisted["removed"].clone(),
        "owner_world_kept_when_installation_listing_is_incomplete": "syncraft-bobs-own",
        "member_listing_after_restart": after_restart.len(),
    });
    std::fs::write(&artifact, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!(
        "member_removal_membership_e2e passed; artifact: {}",
        artifact.display()
    );
}
