//! End-to-end coverage for resolving a dirty local world before deleting the local copy.
//!
//! Uses a real bare GitHub stand-in and the real system `git`, so the behaviour under test is the
//! same one the app runs.
//!
//! Failure modes this test exists to catch:
//! - Sync refusing a dirty copy instead of committing and pushing it.
//! - Sync force-pushing over a newer GitHub copy.
//! - Discard resetting to a stale local `HEAD` instead of the latest fetched `origin`.
//! - Discard removing ignored generated files, or leaving untracked files behind.
//! - Deleting the local copy succeeding while work is still unpushed.
//! - Deleting the local copy still failing after sync or discard made it clean.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use syncraft_core::github::auth::{GithubUser, NoopTokenStore, TokenStore};
use syncraft_core::models::{LockFile, WorldConfig};
use syncraft_core::sync::git::{SystemGit, WorldGit};
use syncraft_core::{Core, CoreOptions, ErrorKind, Result};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const WORLD: &str = "syncraft-friends";

/// A token store seeded with one signed-in GitHub account, so core methods that need a token run
/// without touching the OS keychain or the device flow.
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

struct Fixture {
    data: PathBuf,
    remote: PathBuf,
    world: PathBuf,
    core: Core,
    _dir: tempfile::TempDir,
}

/// Run `git` in `cwd` and return trimmed stdout, panicking with stderr on failure.
fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git should run for the local-changes test");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}:\n{}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn show(remote: &Path, path: &str) -> String {
    git(
        remote.parent().expect("remote has a parent"),
        &[
            "--git-dir",
            remote.to_str().expect("remote path is UTF-8"),
            "show",
            &format!("main:{path}"),
        ],
    )
}

fn remote_head(remote: &Path) -> String {
    git(
        remote.parent().expect("remote has a parent"),
        &[
            "--git-dir",
            remote.to_str().expect("remote path is UTF-8"),
            "rev-parse",
            "main",
        ],
    )
}

fn remote_tags(remote: &Path) -> Vec<String> {
    let tags = git(
        remote.parent().expect("remote has a parent"),
        &[
            "--git-dir",
            remote.to_str().expect("remote path is UTF-8"),
            "tag",
            "--list",
            "syncraft-rescue-*",
        ],
    );
    tags.lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

fn revision_of(remote: &Path, rev: &str) -> String {
    git(
        remote.parent().expect("remote has a parent"),
        &[
            "--git-dir",
            remote.to_str().expect("remote path is UTF-8"),
            "rev-parse",
            rev,
        ],
    )
}

async fn fixture() -> Fixture {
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
    std::fs::write(
        seed.join("syncraft.toml"),
        WorldConfig::new_owned("Friends", "1.21.4", "alice")
            .to_toml()
            .unwrap(),
    )
    .unwrap();
    std::fs::write(seed.join("server.properties"), "motd=stable\n").unwrap();
    std::fs::write(seed.join(".gitignore"), "logs/\n*.jar\n").unwrap();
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

    let user = GithubUser {
        login: "alice".into(),
        id: 1,
        name: None,
        avatar_url: None,
        html_url: None,
    };
    let payload = serde_json::json!({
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
        data,
        remote,
        world,
        core,
        _dir: dir,
    }
}

fn clone_second(fixture: &Fixture) -> PathBuf {
    let second = fixture.data.join("second");
    git(
        fixture.data.as_path(),
        &[
            "clone",
            fixture.remote.to_str().expect("remote path is UTF-8"),
            second.to_str().expect("second path is UTF-8"),
        ],
    );
    git(&second, &["config", "user.name", "Other"]);
    git(&second, &["config", "user.email", "other@example.com"]);
    second
}

#[tokio::test]
async fn sync_pushes_local_work_then_delete_local_copy_succeeds() {
    let fixture = fixture().await;
    std::fs::write(fixture.world.join("server.properties"), "motd=changed\n").unwrap();
    std::fs::write(fixture.world.join("notes.txt"), "keep me\n").unwrap();

    let blocked = fixture.core.delete_local_copy(WORLD).await.unwrap_err();
    assert_eq!(blocked.kind, ErrorKind::Conflict);
    assert!(
        blocked.message.contains("uncommitted changes"),
        "unexpected error: {}",
        blocked.message
    );

    let state = fixture.core.sync_local_changes(WORLD).await.unwrap();
    assert!(state.sync.clean, "sync should leave the working tree clean");
    assert_eq!(state.sync.ahead, 0, "sync should leave no unpushed commits");
    assert_eq!(show(&fixture.remote, "server.properties"), "motd=changed");
    assert_eq!(show(&fixture.remote, "notes.txt"), "keep me");

    fixture.core.delete_local_copy(WORLD).await.unwrap();
    assert!(!fixture.world.exists());
    assert_eq!(fixture.core.list_worlds().await.len(), 1);
    assert!(!fixture.core.list_worlds().await[0].local_copy);
}

#[tokio::test]
async fn sync_rebases_local_work_onto_newer_github_commits() {
    let fixture = fixture().await;
    let second = clone_second(&fixture);
    std::fs::write(second.join("motd.txt"), "from github\n").unwrap();
    git(&second, &["add", "-A"]);
    git(&second, &["commit", "-m", "update from another device"]);
    git(&second, &["push"]);

    std::fs::write(fixture.world.join("notes.txt"), "local work\n").unwrap();
    let state = fixture.core.sync_local_changes(WORLD).await.unwrap();

    assert!(state.sync.clean, "sync should leave the working tree clean");
    assert_eq!(state.sync.ahead, 0);
    assert_eq!(state.sync.behind, 0);
    assert_eq!(show(&fixture.remote, "motd.txt"), "from github");
    assert_eq!(show(&fixture.remote, "notes.txt"), "local work");
}

#[tokio::test]
async fn sync_status_counts_unpushed_and_newer_commits_after_a_refresh() {
    let fixture = fixture().await;
    std::fs::write(fixture.world.join("notes.txt"), "local\n").unwrap();
    git(&fixture.world, &["add", "-A"]);
    git(&fixture.world, &["commit", "-m", "first local change"]);
    std::fs::write(fixture.world.join("notes2.txt"), "local again\n").unwrap();
    git(&fixture.world, &["add", "-A"]);
    git(&fixture.world, &["commit", "-m", "second local change"]);

    let second = clone_second(&fixture);
    std::fs::write(second.join("motd.txt"), "remote\n").unwrap();
    git(&second, &["add", "-A"]);
    git(&second, &["commit", "-m", "remote change"]);
    git(&second, &["push"]);

    let state = fixture.core.refresh_world_state(WORLD).await.unwrap();
    assert_eq!(state.sync.ahead, 2, "two local commits are not on GitHub");
    assert_eq!(state.sync.behind, 1, "one GitHub commit is not local");
    assert!(state.sync.clean);

    let state = fixture.core.world_state(WORLD).await.unwrap();
    assert_eq!(
        (state.sync.ahead, state.sync.behind),
        (2, 1),
        "the refreshed remote-tracking ref should keep the counts correct"
    );
}

#[tokio::test]
async fn sync_stops_on_a_rebase_conflict_without_pushing_or_losing_work() {
    let fixture = fixture().await;
    let second = clone_second(&fixture);
    std::fs::write(second.join("server.properties"), "motd=from-github\n").unwrap();
    git(&second, &["add", "-A"]);
    git(&second, &["commit", "-m", "update from another device"]);
    git(&second, &["push"]);

    std::fs::write(fixture.world.join("server.properties"), "motd=local-edit\n").unwrap();
    let error = fixture.core.sync_local_changes(WORLD).await.unwrap_err();

    assert_eq!(error.kind, ErrorKind::Conflict);
    assert!(
        error.message.contains("server.properties"),
        "the conflict should name the file: {}",
        error.message
    );
    assert_eq!(
        show(&fixture.remote, "server.properties"),
        "motd=from-github",
        "a conflicted sync must not push"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.world.join("server.properties")).unwrap(),
        "motd=local-edit\n",
        "a conflicted sync must leave the local work intact"
    );
    assert!(!fixture.world.join(".git/rebase-merge").exists());
    assert!(!fixture.world.join(".git/rebase-apply").exists());
    assert_eq!(
        git(
            &fixture.world,
            &["rev-list", "--count", "origin/main..HEAD"]
        ),
        "1",
        "the local work should still be committed and ready to force push"
    );
}

#[tokio::test]
async fn sync_refuses_while_github_has_a_host_lock() {
    let fixture = fixture().await;
    let second = clone_second(&fixture);
    LockFile::new("bob", "Bob-PC", "abc")
        .save(&second.join("host.lock.json"))
        .unwrap();
    git(&second, &["add", "-A"]);
    git(&second, &["commit", "-m", "acquire host lock"]);
    git(&second, &["push"]);
    let previous_github_head = remote_head(&fixture.remote);

    std::fs::write(fixture.world.join("server.properties"), "motd=local-edit\n").unwrap();
    let error = fixture.core.sync_local_changes(WORLD).await.unwrap_err();

    assert_eq!(error.kind, ErrorKind::Conflict);
    assert!(
        error.message.contains("hosting this world"),
        "unexpected error: {}",
        error.message
    );
    assert_eq!(remote_head(&fixture.remote), previous_github_head);
    assert_eq!(
        std::fs::read_to_string(fixture.world.join("server.properties")).unwrap(),
        "motd=local-edit\n",
        "a refused sync must not commit local work"
    );
}

#[tokio::test]
async fn force_push_overwrites_github_and_saves_a_rescue_tag() {
    let fixture = fixture().await;
    let second = clone_second(&fixture);
    std::fs::write(second.join("server.properties"), "motd=from-github\n").unwrap();
    git(&second, &["add", "-A"]);
    git(&second, &["commit", "-m", "update from another device"]);
    git(&second, &["push"]);
    let previous_github_head = remote_head(&fixture.remote);

    std::fs::write(fixture.world.join("server.properties"), "motd=local-edit\n").unwrap();
    std::fs::write(fixture.world.join("notes.txt"), "force me\n").unwrap();
    let state = fixture.core.force_push_local_changes(WORLD).await.unwrap();

    assert!(state.sync.clean);
    assert_eq!(state.sync.ahead, 0);
    assert_eq!(state.sync.behind, 0);
    assert_eq!(
        show(&fixture.remote, "server.properties"),
        "motd=local-edit"
    );
    assert_eq!(show(&fixture.remote, "notes.txt"), "force me");

    let tags = remote_tags(&fixture.remote);
    assert_eq!(tags.len(), 1, "force push should save one rescue tag");
    assert_eq!(revision_of(&fixture.remote, &tags[0]), previous_github_head);
}

#[tokio::test]
async fn force_push_refuses_while_this_device_still_has_a_host_lock() {
    let fixture = fixture().await;
    let previous_github_head = remote_head(&fixture.remote);
    LockFile::new("alice", "Alice-PC", "abc")
        .save(&fixture.world.join("host.lock.json"))
        .unwrap();
    std::fs::write(fixture.world.join("server.properties"), "motd=local-edit\n").unwrap();

    let error = fixture
        .core
        .force_push_local_changes(WORLD)
        .await
        .unwrap_err();

    assert_eq!(error.kind, ErrorKind::Conflict);
    assert!(
        error.message.contains("host lock"),
        "unexpected error: {}",
        error.message
    );
    assert_eq!(remote_head(&fixture.remote), previous_github_head);
    assert_eq!(
        std::fs::read_to_string(fixture.world.join("server.properties")).unwrap(),
        "motd=local-edit\n",
        "a refused force push must not touch local work"
    );
    assert!(remote_tags(&fixture.remote).is_empty());
}

#[tokio::test]
async fn force_push_refuses_while_github_has_a_host_lock() {
    let fixture = fixture().await;
    let second = clone_second(&fixture);
    let lock = LockFile::new("bob", "Bob-PC", "abc");
    lock.save(&second.join("host.lock.json")).unwrap();
    git(&second, &["add", "-A"]);
    git(&second, &["commit", "-m", "acquire host lock"]);
    git(&second, &["push"]);
    let previous_github_head = remote_head(&fixture.remote);

    std::fs::write(fixture.world.join("server.properties"), "motd=local-edit\n").unwrap();
    let error = fixture
        .core
        .force_push_local_changes(WORLD)
        .await
        .unwrap_err();

    assert_eq!(error.kind, ErrorKind::Conflict);
    assert!(
        error.message.contains("hosting this world"),
        "unexpected error: {}",
        error.message
    );
    assert_eq!(remote_head(&fixture.remote), previous_github_head);
    assert_eq!(
        std::fs::read_to_string(fixture.world.join("server.properties")).unwrap(),
        "motd=local-edit\n",
        "a refused force push must not touch local work"
    );
    assert!(remote_tags(&fixture.remote).is_empty());
}

#[tokio::test]
async fn discard_resets_to_the_latest_github_copy_and_removes_untracked_work() {
    let fixture = fixture().await;
    let second = clone_second(&fixture);
    std::fs::write(second.join("server.properties"), "motd=from-github\n").unwrap();
    git(&second, &["add", "-A"]);
    git(&second, &["commit", "-m", "update from another device"]);
    git(&second, &["push"]);

    std::fs::write(fixture.world.join("server.properties"), "motd=local-edit\n").unwrap();
    std::fs::write(fixture.world.join("notes.txt"), "discard me\n").unwrap();
    std::fs::create_dir_all(fixture.world.join("logs")).unwrap();
    std::fs::write(fixture.world.join("logs/session.log"), "generated\n").unwrap();

    let state = fixture.core.discard_local_changes(WORLD).await.unwrap();
    assert!(
        state.sync.clean,
        "discard should leave the working tree clean"
    );
    assert_eq!(state.sync.ahead, 0);
    assert_eq!(
        std::fs::read_to_string(fixture.world.join("server.properties")).unwrap(),
        "motd=from-github\n",
        "discard must reset to the latest fetched origin, not the stale local HEAD"
    );
    assert!(
        !fixture.world.join("notes.txt").exists(),
        "discard must remove untracked files"
    );
    assert!(
        fixture.world.join("logs/session.log").exists(),
        "discard must keep ignored generated files"
    );

    fixture.core.delete_local_copy(WORLD).await.unwrap();
    assert!(!fixture.world.exists());
}
