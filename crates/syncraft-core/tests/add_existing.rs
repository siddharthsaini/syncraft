//! End-to-end coverage for adding existing worlds from GitHub or a local folder.
//!
//! The Git side is real: local bare repositories stand in for GitHub, so the test exercises the
//! same clone, commit and push code the app runs. The GitHub REST API is a wiremock server.
//!
//! Failure modes this test exists to catch:
//! - Linking a repository without renaming it to `syncraft-*` or without making it private.
//! - Overwriting an existing `server.properties` with the new-world switches.
//! - Losing the existing `world/` data while adopting a repository.
//! - Copying a save folder into the wrong place, or copying generated files such as the server
//!   jar, `session.lock` and `usercache.json`.
//! - Importing the parent `saves` folder and silently mixing several worlds.
//! - Copying the original folder (it must stay untouched), or copying the data directory into
//!   itself.
//! - Renaming a repository that still has a host lock.
//! - Forgetting the RAM preference or the local index entry.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use serde_json::{Value, json};
use syncraft_core::github::auth::{GithubUser, NoopTokenStore, TokenStore};
use syncraft_core::models::{LockFile, NewWorldSettings, WorldConfig};
use syncraft_core::{Core, CoreOptions, ErrorKind, Result};
use wiremock::matchers::{body_partial_json, method, path};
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

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git should run for the add-existing test");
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

/// Create bare repositories and seed all of them with the exact same commit. Two repositories
/// sharing a commit stand in for a GitHub rename: the clone keeps its history and can push to the
/// renamed remote.
fn seed_remotes(root: &Path, remotes: &[&str], files: &[(&str, &[u8])]) -> Vec<PathBuf> {
    let mut bare_paths = Vec::new();
    for relative in remotes {
        let bare = root.join(relative);
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        git(
            root,
            &[
                "init",
                "--bare",
                "--initial-branch=main",
                bare.to_str().expect("bare path is UTF-8"),
            ],
        );
        bare_paths.push(bare);
    }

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
    for bare in &bare_paths {
        git(
            &work,
            &["push", &format!("file://{}", bare.display()), "main"],
        );
    }
    bare_paths
}

fn repo_json(name: &str, full_name: &str, private: bool) -> Value {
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

async fn core_for(root: &Path, server: &MockServer) -> Core {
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
    let store = Arc::new(SeededTokenStore { payload, user });
    Core::load(CoreOptions {
        data_dir: Some(root.join("data")),
        client_id: Some("test-client".into()),
        token_store: Some(store),
        invite_token_store: Some(Arc::new(NoopTokenStore)),
        api_base: Some(server.uri()),
        git_remote_base: Some(root.join("remotes").to_string_lossy().replace('\\', "/")),
        skip_runtime_download: true,
        allow_browser_open: false,
        ..CoreOptions::default()
    })
    .await
    .unwrap()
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

fn remote_files(root: &Path, remote: &Path) -> Vec<String> {
    git(
        root,
        &[
            "--git-dir",
            remote.to_str().expect("remote path is UTF-8"),
            "ls-tree",
            "-r",
            "--name-only",
            "main",
        ],
    )
    .lines()
    .map(str::to_string)
    .collect()
}

#[tokio::test]
async fn adopts_a_private_repo_you_own_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = WorldConfig::new_owned("Friends SMP", "1.21.4", "alice");
    let toml = config.to_toml().unwrap();
    let files: &[(&str, &[u8])] = &[
        ("syncraft.toml", toml.as_bytes()),
        ("world/level.dat", b"level"),
        ("server.properties", b"motd=Old\npvp=false\n"),
    ];
    let remotes = seed_remotes(
        root,
        &[
            "remotes/alice/syncraft-friends-smp.git",
            "remotes/alice/syncraft-weekend-realm.git",
        ],
        files,
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-friends-smp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-friends-smp",
            "alice/syncraft-friends-smp",
            true,
        )))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/alice/syncraft-friends-smp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-weekend-realm",
            "alice/syncraft-weekend-realm",
            true,
        )))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let record = core
        .add_world_from_github_repo(
            "Weekend Realm",
            "1.21.4",
            6144,
            NewWorldSettings::default(),
            "https://github.com/alice/syncraft-friends-smp",
        )
        .await
        .unwrap();

    assert_eq!(record.repo_name, "syncraft-weekend-realm");
    assert_eq!(record.repo_full_name, "alice/syncraft-weekend-realm");
    assert_eq!(record.name, "Weekend Realm");
    assert_eq!(record.minecraft_version, "1.21.4");
    assert_eq!(core.list_worlds().await.len(), 1);

    let local = root.join("data/worlds/syncraft-weekend-realm");
    assert!(local.join("world/level.dat").is_file());
    let saved = WorldConfig::load(&local.join("syncraft.toml")).unwrap();
    assert_eq!(saved.name, "Weekend Realm");
    assert_eq!(saved.minecraft_version, "1.21.4");
    assert!(saved.is_member("alice"));
    let properties = std::fs::read_to_string(local.join("server.properties")).unwrap();
    assert!(properties.contains("pvp=false"), "{properties}");
    assert!(properties.contains("motd=Old"), "{properties}");
    assert_eq!(
        std::fs::read_to_string(local.join(".gitattributes")).unwrap(),
        "* binary\n"
    );
    assert!(
        std::fs::read_to_string(local.join(".gitignore"))
            .unwrap()
            .contains("session.lock")
    );

    // The renamed remote carries the new world name and still has the original world data.
    let renamed_remote = &remotes[1];
    let remote_config = remote_file(root, renamed_remote, "syncraft.toml");
    assert!(remote_config.contains("name = \"Weekend Realm\""));
    assert!(remote_files(root, renamed_remote).contains(&"world/level.dat".to_string()));

    let requests = server.received_requests().await.unwrap();
    let patch = requests
        .iter()
        .find(|request| request.method == wiremock::http::Method::PATCH)
        .expect("the adopted repository must be renamed");
    let body: Value = serde_json::from_slice(&patch.body).unwrap();
    assert_eq!(body["name"], "syncraft-weekend-realm");
    assert_eq!(body["private"], true);
    assert!(
        requests
            .iter()
            .all(|request| request.url.path() != "/user/repos"),
        "a private repo owned by the user is adopted, not copied into another repo"
    );

    let prefs = core.config().await.prefs("syncraft-weekend-realm");
    assert_eq!(prefs.ram_mb, 6144);
}

#[tokio::test]
async fn adopts_an_owned_public_repo_and_makes_it_private() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = WorldConfig::new_owned("Friends SMP", "1.21.4", "alice");
    let toml = config.to_toml().unwrap();
    let files: &[(&str, &[u8])] = &[
        ("syncraft.toml", toml.as_bytes()),
        ("world/level.dat", b"level"),
        ("server.properties", b"motd=Old\npvp=false\n"),
    ];
    let remotes = seed_remotes(
        root,
        &[
            "remotes/alice/syncraft-friends-smp.git",
            "remotes/alice/syncraft-weekend-realm.git",
        ],
        files,
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-friends-smp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-friends-smp",
            "alice/syncraft-friends-smp",
            false,
        )))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/alice/syncraft-friends-smp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-weekend-realm",
            "alice/syncraft-weekend-realm",
            true,
        )))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let record = core
        .add_world_from_github_repo(
            "Weekend Realm",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            "https://github.com/alice/syncraft-friends-smp",
        )
        .await
        .unwrap();
    assert_eq!(record.repo_name, "syncraft-weekend-realm");
    assert_eq!(record.repo_full_name, "alice/syncraft-weekend-realm");

    let requests = server.received_requests().await.unwrap();
    let patch = requests
        .iter()
        .find(|request| request.method == wiremock::http::Method::PATCH)
        .expect("an owned public repo must be renamed and made private");
    let body: Value = serde_json::from_slice(&patch.body).unwrap();
    assert_eq!(body["name"], "syncraft-weekend-realm");
    assert_eq!(body["private"], true);
    assert!(
        requests
            .iter()
            .all(|request| request.url.path() != "/user/repos"),
        "an owned repo is adopted, not copied"
    );
    assert!(remote_files(root, &remotes[1]).contains(&"world/level.dat".to_string()));
}

#[tokio::test]
async fn makes_an_owned_public_repo_private_without_renaming() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = WorldConfig::new_owned("Friends SMP", "1.21.4", "alice");
    let toml = config.to_toml().unwrap();
    let encoded = base64::engine::general_purpose::STANDARD.encode(toml.as_bytes());
    seed_remotes(
        root,
        &["remotes/alice/syncraft-friends-smp.git"],
        &[
            ("syncraft.toml", toml.as_bytes()),
            ("world/level.dat", b"level"),
        ],
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-friends-smp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-friends-smp",
            "alice/syncraft-friends-smp",
            false,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/alice/syncraft-friends-smp/contents/syncraft.toml",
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
        .and(path("/repos/alice/syncraft-friends-smp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-friends-smp",
            "alice/syncraft-friends-smp",
            true,
        )))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let record = core
        .add_world_from_github_repo(
            "",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            "https://github.com/alice/syncraft-friends-smp",
        )
        .await
        .unwrap();
    assert_eq!(record.repo_name, "syncraft-friends-smp");
    assert_eq!(record.name, "Friends SMP");

    let requests = server.received_requests().await.unwrap();
    let patch = requests
        .iter()
        .find(|request| request.method == wiremock::http::Method::PATCH)
        .expect("the owned public repo must be made private");
    let body: Value = serde_json::from_slice(&patch.body).unwrap();
    assert_eq!(body["name"], "syncraft-friends-smp");
    assert_eq!(body["private"], true);
    assert!(
        requests
            .iter()
            .all(|request| request.url.path() != "/user/repos"),
        "an owned repo is adopted, not copied"
    );
}

#[tokio::test]
async fn copies_a_public_repo_into_a_new_private_world() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source_files: &[(&str, &[u8])] = &[
        ("world/level.dat", b"public-level"),
        ("world/region/r.0.0.mca", b"region"),
        ("world/session.lock", b"lock"),
        ("server.properties", b"motd=Original\npvp=false\n"),
        ("ops.json", b"[]"),
        ("banned-players.json", b"[]"),
        ("server.jar", b"generated"),
        ("ngrok", b"tunnel-binary"),
        ("start.bat", b"java -jar server.jar"),
        ("hs_err_pid42.log", b"crash"),
        ("logs/latest.log", b"log"),
    ];
    let source = seed_remotes(root, &["remotes/sidxharth/mcserver.git"], source_files)
        .pop()
        .unwrap();
    let target = seed_remotes(
        root,
        &["remotes/alice/syncraft-sid-s-server.git"],
        &[("README.md", b"# syncraft\n")],
    )
    .pop()
    .unwrap();

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/sidxharth/mcserver"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7,
            "name": "mcserver",
            "full_name": "sidxharth/mcserver",
            "private": false,
            "owner": {"login": "sidxharth"},
            "default_branch": "main"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/user/repos"))
        .and(body_partial_json(json!({
            "name": "syncraft-sid-s-server",
            "private": true
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(repo_json(
            "syncraft-sid-s-server",
            "alice/syncraft-sid-s-server",
            true,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-sid-s-server"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-sid-s-server",
            "alice/syncraft-sid-s-server",
            true,
        )))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let record = core
        .add_world_from_github_repo(
            "Sid's Server",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            "https://github.com/sidxharth/mcserver",
        )
        .await
        .unwrap();

    assert_eq!(record.repo_name, "syncraft-sid-s-server");
    assert_eq!(record.repo_full_name, "alice/syncraft-sid-s-server");
    assert_eq!(record.name, "Sid's Server");
    assert_eq!(record.minecraft_version, "1.21.4");

    // The public source is untouched and never renamed.
    assert_eq!(
        remote_file(root, &source, "server.properties"),
        "motd=Original\npvp=false"
    );
    let source_files_now = remote_files(root, &source);
    assert!(source_files_now.contains(&"ngrok".to_string()));
    assert!(source_files_now.contains(&"server.jar".to_string()));
    assert!(!source_files_now.contains(&"syncraft.toml".to_string()));

    // The new private repo has the world data and settings, but not runtime/launcher baggage.
    let pushed = remote_files(root, &target);
    for expected in [
        "world/level.dat",
        "world/region/r.0.0.mca",
        "server.properties",
        "ops.json",
        "banned-players.json",
        "syncraft.toml",
        ".gitattributes",
        ".gitignore",
    ] {
        assert!(
            pushed.contains(&expected.to_string()),
            "missing {expected}: {pushed:?}"
        );
    }
    for skipped in [
        "world/session.lock",
        "server.jar",
        "ngrok",
        "start.bat",
        "hs_err_pid42.log",
        "logs/latest.log",
    ] {
        assert!(
            !pushed.contains(&skipped.to_string()),
            "copied {skipped}: {pushed:?}"
        );
    }
    assert_eq!(
        remote_file(root, &target, "world/level.dat"),
        "public-level"
    );
    assert_eq!(
        remote_file(root, &target, "server.properties"),
        "motd=Original\npvp=false"
    );

    let local = root.join("data/worlds/syncraft-sid-s-server");
    let saved = WorldConfig::load(&local.join("syncraft.toml")).unwrap();
    assert_eq!(saved.name, "Sid's Server");
    assert_eq!(saved.minecraft_version, "1.21.4");
    assert_eq!(saved.owner().github, "alice");

    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|request| request.method != wiremock::http::Method::PATCH),
        "a public source must never be renamed"
    );
}

#[tokio::test]
async fn linking_without_a_new_name_keeps_the_world_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = WorldConfig::new_owned("Friends SMP", "1.21.4", "alice");
    let toml = config.to_toml().unwrap();
    let encoded = base64::engine::general_purpose::STANDARD.encode(toml.as_bytes());
    let remotes = seed_remotes(
        root,
        &["remotes/alice/syncraft-friends-smp.git"],
        &[
            ("syncraft.toml", toml.as_bytes()),
            ("world/level.dat", b"level"),
        ],
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-friends-smp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-friends-smp",
            "alice/syncraft-friends-smp",
            true,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/alice/syncraft-friends-smp/contents/syncraft.toml",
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

    let core = core_for(root, &server).await;
    let record = core
        .add_world_from_github_repo(
            "",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            "alice/syncraft-friends-smp",
        )
        .await
        .unwrap();
    assert_eq!(record.name, "Friends SMP");
    assert_eq!(record.repo_name, "syncraft-friends-smp");
    let saved =
        WorldConfig::load(&root.join("data/worlds/syncraft-friends-smp/syncraft.toml")).unwrap();
    assert_eq!(saved.name, "Friends SMP");

    // The repository was already private and correctly named, so nothing is patched.
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|request| request.method != wiremock::http::Method::PATCH),
        "an already-private, correctly named repo must not be renamed"
    );
    assert_eq!(
        remote_file(root, &remotes[0], "syncraft.toml")
            .lines()
            .find(|line| line.starts_with("name"))
            .unwrap(),
        r#"name = "Friends SMP""#
    );
}

#[tokio::test]
async fn importing_a_folder_with_a_world_file_keeps_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("source/server-folder");
    let config = WorldConfig::new_owned("Friends SMP", "1.21.4", "bob");
    write_file(
        &source,
        "syncraft.toml",
        config.to_toml().unwrap().as_bytes(),
    );
    write_file(&source, "world/level.dat", b"level-data");
    write_file(&source, "server.properties", b"motd=Old\npvp=false\n");

    seed_remotes(
        root,
        &["remotes/alice/syncraft-friends-smp.git"],
        &[("README.md", b"# syncraft\n")],
    );

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/user/repos"))
        .and(body_partial_json(json!({
            "name": "syncraft-friends-smp",
            "private": true
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(repo_json(
            "syncraft-friends-smp",
            "alice/syncraft-friends-smp",
            true,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-friends-smp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-friends-smp",
            "alice/syncraft-friends-smp",
            true,
        )))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let record = core
        .add_world_from_directory("", "1.21.4", 4096, NewWorldSettings::default(), &source)
        .await
        .unwrap();
    assert_eq!(record.name, "Friends SMP");
    let saved =
        WorldConfig::load(&root.join("data/worlds/syncraft-friends-smp/syncraft.toml")).unwrap();
    assert_eq!(saved.name, "Friends SMP");
    assert_eq!(saved.owner().github, "alice");
    assert!(saved.is_member("bob"));
    let properties =
        std::fs::read_to_string(root.join("data/worlds/syncraft-friends-smp/server.properties"))
            .unwrap();
    assert!(properties.contains("motd=Old"), "{properties}");
    assert!(properties.contains("pvp=false"), "{properties}");
}

#[tokio::test]
async fn imports_a_local_world_save() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("source/Weekend Save");
    std::fs::create_dir_all(source.join("region")).unwrap();
    write_file(&source, "level.dat", b"level-data");
    write_file(&source, "region/r.0.0.mca", b"region-data");
    write_file(&source, "session.lock", b"lock");
    write_file(&source, "usercache.json", b"[]");
    write_file(&source, "server.jar", b"generated");
    write_file(&source, ".git/HEAD", b"ref: refs/heads/main\n");

    let remotes = seed_remotes(
        root,
        &["remotes/alice/syncraft-weekend-save.git"],
        &[("README.md", b"# syncraft\n")],
    );

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/user/repos"))
        .and(body_partial_json(json!({
            "name": "syncraft-weekend-save",
            "private": true
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(repo_json(
            "syncraft-weekend-save",
            "alice/syncraft-weekend-save",
            true,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-weekend-save"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-weekend-save",
            "alice/syncraft-weekend-save",
            true,
        )))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let settings = NewWorldSettings {
        hardcore: false,
        online_mode: false,
        pvp: true,
        allow_flight: false,
        seed: String::new(),
    };
    let record = core
        .add_world_from_directory("Weekend Save", "1.21.4", 4096, settings, &source)
        .await
        .unwrap();

    assert_eq!(record.repo_name, "syncraft-weekend-save");
    assert_eq!(record.name, "Weekend Save");
    assert_eq!(core.list_worlds().await.len(), 1);

    let local = root.join("data/worlds/syncraft-weekend-save");
    assert!(local.join("world/level.dat").is_file());
    assert!(local.join("world/region/r.0.0.mca").is_file());
    assert!(!local.join("world/session.lock").exists());
    assert!(!local.join("world/usercache.json").exists());
    assert!(!local.join("world/server.jar").exists());
    assert!(!local.join("world/.git").exists());

    // The original folder is untouched.
    assert!(source.join("session.lock").is_file());
    assert!(source.join("server.jar").is_file());

    let saved = WorldConfig::load(&local.join("syncraft.toml")).unwrap();
    assert_eq!(saved.name, "Weekend Save");
    assert_eq!(saved.minecraft_version, "1.21.4");
    assert!(saved.is_member("alice"));
    let properties = std::fs::read_to_string(local.join("server.properties")).unwrap();
    assert!(properties.contains("online-mode=false"), "{properties}");
    assert!(properties.contains("hardcore=false"), "{properties}");
    assert!(properties.contains("pvp=true"), "{properties}");

    let remote = &remotes[0];
    assert_eq!(remote_file(root, remote, "world/level.dat"), "level-data");
    let pushed = remote_files(root, remote);
    assert!(pushed.contains(&"world/region/r.0.0.mca".to_string()));
    assert!(pushed.contains(&"syncraft.toml".to_string()));
    assert!(!pushed.contains(&"world/session.lock".to_string()));
    assert!(!pushed.contains(&"world/server.jar".to_string()));

    let prefs = core.config().await.prefs("syncraft-weekend-save");
    assert_eq!(prefs.ram_mb, 4096);
}

#[tokio::test]
async fn imports_the_only_world_in_a_saves_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let saves = root.join("source/saves");
    write_file(&saves, "My World/level.dat", b"only-world");

    let remotes = seed_remotes(
        root,
        &["remotes/alice/syncraft-my-world.git"],
        &[("README.md", b"# syncraft\n")],
    );

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/user/repos"))
        .and(body_partial_json(json!({
            "name": "syncraft-my-world",
            "private": true
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(repo_json(
            "syncraft-my-world",
            "alice/syncraft-my-world",
            true,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-my-world"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-my-world",
            "alice/syncraft-my-world",
            true,
        )))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let record = core
        .add_world_from_directory("", "1.21.4", 4096, NewWorldSettings::default(), &saves)
        .await
        .unwrap();
    assert_eq!(record.repo_name, "syncraft-my-world");
    assert_eq!(record.name, "My World");
    assert!(
        root.join("data/worlds/syncraft-my-world/world/level.dat")
            .is_file()
    );
    assert_eq!(
        remote_file(root, &remotes[0], "world/level.dat"),
        "only-world"
    );
}

#[tokio::test]
async fn refuses_a_folder_with_a_file_github_would_reject() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("source/Huge World");
    write_file(&source, "level.dat", b"level");
    let huge = source.join("region/huge.mca");
    std::fs::create_dir_all(huge.parent().unwrap()).unwrap();
    let file = std::fs::File::create(&huge).unwrap();
    file.set_len(100 * 1024 * 1024 + 1).unwrap();

    let server = MockServer::start().await;
    let core = core_for(root, &server).await;
    let err = core
        .add_world_from_directory(
            "Huge World",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            &source,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(err.message.contains("100 MB"), "{}", err.message);
    assert!(core.list_worlds().await.is_empty());
    assert!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .all(|request| request.url.path() != "/user/repos"),
        "nothing should be created for a folder GitHub cannot accept"
    );
}

#[tokio::test]
async fn copies_a_public_syncraft_world_and_keeps_its_name_and_version() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = WorldConfig::new_owned("Public Realm", "1.20.6", "bob");
    let toml = config.to_toml().unwrap();
    let source = seed_remotes(
        root,
        &["remotes/bob/syncraft-public-realm.git"],
        &[
            ("syncraft.toml", toml.as_bytes()),
            ("world/level.dat", b"public-config-level"),
            ("server.properties", b"motd=Public\n"),
        ],
    )
    .pop()
    .unwrap();
    let target = seed_remotes(
        root,
        &["remotes/alice/syncraft-public-realm.git"],
        &[("README.md", b"# syncraft\n")],
    )
    .pop()
    .unwrap();

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/bob/syncraft-public-realm"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 9,
            "name": "syncraft-public-realm",
            "full_name": "bob/syncraft-public-realm",
            "private": false,
            "owner": {"login": "bob"},
            "default_branch": "main"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/user/repos"))
        .respond_with(ResponseTemplate::new(201).set_body_json(repo_json(
            "syncraft-public-realm",
            "alice/syncraft-public-realm",
            true,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-public-realm"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-public-realm",
            "alice/syncraft-public-realm",
            true,
        )))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let record = core
        .add_world_from_github_repo(
            "",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            "https://github.com/bob/syncraft-public-realm",
        )
        .await
        .unwrap();

    assert_eq!(record.name, "Public Realm");
    assert_eq!(record.minecraft_version, "1.20.6");
    assert_eq!(record.owner, "alice");

    let saved =
        WorldConfig::load(&root.join("data/worlds/syncraft-public-realm/syncraft.toml")).unwrap();
    assert_eq!(saved.name, "Public Realm");
    assert_eq!(saved.minecraft_version, "1.20.6");
    assert_eq!(saved.owner().github, "alice");
    assert!(
        !saved.is_member("bob"),
        "the copy starts with the new owner only"
    );

    // The source keeps its own config; the copy's metadata is re-created for the new owner.
    assert_eq!(remote_file(root, &source, "syncraft.toml"), toml.trim());
    let copied_config = remote_file(root, &target, "syncraft.toml");
    assert!(copied_config.contains("name = \"Public Realm\""));
    assert!(!copied_config.contains("bob"));
}

#[tokio::test]
async fn refuses_a_saves_directory_with_several_worlds() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("saves");
    write_file(&source, "World One/level.dat", b"one");
    write_file(&source, "World Two/level.dat", b"two");

    let server = MockServer::start().await;
    let core = core_for(root, &server).await;
    let err = core
        .add_world_from_directory(
            "Saves",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            &source,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert!(err.message.contains("more than one"), "{}", err.message);
    assert!(core.list_worlds().await.is_empty());
}

#[tokio::test]
async fn refuses_a_folder_inside_the_data_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let server = MockServer::start().await;
    let core = core_for(root, &server).await;
    let source = root.join("data/import-me");
    write_file(&source, "level.dat", b"level");

    let err = core
        .add_world_from_directory(
            "Import Me",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            &source,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert!(
        err.message.contains("outside Syncraft's data directory"),
        "{}",
        err.message
    );
    assert!(core.list_worlds().await.is_empty());
}

#[tokio::test]
async fn refuses_to_rename_a_locked_repository() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = WorldConfig::new_owned("Friends SMP", "1.21.4", "alice");
    let toml = config.to_toml().unwrap();
    let lock = serde_json::to_vec(&LockFile::new("bob", "Bob-PC", "iroh-bob")).unwrap();
    seed_remotes(
        root,
        &["remotes/alice/syncraft-friends-smp.git"],
        &[
            ("syncraft.toml", toml.as_bytes()),
            ("world/level.dat", b"level"),
            ("host.lock.json", &lock),
        ],
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/alice/syncraft-friends-smp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(repo_json(
            "syncraft-friends-smp",
            "alice/syncraft-friends-smp",
            true,
        )))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let err = core
        .add_world_from_github_repo(
            "Weekend Realm",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            "https://github.com/alice/syncraft-friends-smp",
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(err.message.contains("hosting"), "{}", err.message);
    assert!(!root.join("data/worlds/syncraft-weekend-realm").exists());
    assert!(core.list_worlds().await.is_empty());
    assert!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .all(|request| request.method != wiremock::http::Method::PATCH),
        "a locked repository must not be renamed"
    );
}

#[tokio::test]
async fn refuses_a_private_repo_owned_by_someone_else() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/bob/syncraft-bobs-world"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 8,
            "name": "syncraft-bobs-world",
            "full_name": "bob/syncraft-bobs-world",
            "private": true,
            "owner": {"login": "bob"},
            "default_branch": "main",
            "permissions": {"admin": false, "push": false, "pull": false}
        })))
        .mount(&server)
        .await;

    let core = core_for(root, &server).await;
    let err = core
        .add_world_from_github_repo(
            "Bob's World",
            "1.21.4",
            4096,
            NewWorldSettings::default(),
            "https://github.com/bob/syncraft-bobs-world",
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Auth);
    assert!(err.message.contains("owned by bob"), "{}", err.message);
    assert!(core.list_worlds().await.is_empty());
    assert!(!root.join("data/worlds/syncraft-bobs-world").exists());
}
