//! End-to-end coverage for the world Settings server.properties editor.
//!
//! Failure modes this test exists to catch:
//! - Saving the whole loaded map (as the UI does) fails on an existing property Syncraft does not
//!   edit, such as `accepts-transfers`.
//! - Saving a supported property drops unrelated properties or comments.
//! - The file is only partially updated when the map contains unknown keys.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use syncraft_core::github::auth::{GithubUser, NoopTokenStore, TokenStore};
use syncraft_core::models::WorldConfig;
use syncraft_core::sync::git::{SystemGit, WorldGit};
use syncraft_core::{Core, CoreOptions, Result};

const WORLD: &str = "syncraft-friends";

struct EmptyTokenStore;

#[async_trait]
impl TokenStore for EmptyTokenStore {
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

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git should run for the server-properties test");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}:\n{}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[tokio::test]
async fn saving_supported_properties_keeps_unrelated_existing_keys() {
    let dir = tempfile::tempdir().unwrap();
    let world = dir.path().join("worlds").join(WORLD);
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(
        world.join("syncraft.toml"),
        WorldConfig::new_owned("Friends", "1.21.4", "alice")
            .to_toml()
            .unwrap(),
    )
    .unwrap();
    std::fs::write(
        world.join("server.properties"),
        "# keep this comment\nmotd=Old\naccepts-transfers=true\ngamemode=survival\n",
    )
    .unwrap();

    let core = Core::load(CoreOptions {
        data_dir: Some(dir.path().to_path_buf()),
        token_store: Some(Arc::new(EmptyTokenStore)),
        invite_token_store: Some(Arc::new(NoopTokenStore)),
        allow_browser_open: false,
        ..CoreOptions::default()
    })
    .await
    .unwrap();

    let mut values = core.server_properties(WORLD).await.unwrap();
    assert_eq!(
        values.get("accepts-transfers").map(String::as_str),
        Some("true"),
        "the editor loads every server.properties key"
    );
    values.insert("gamemode".into(), "creative".into());
    let saved = core.set_server_properties(WORLD, values).await.unwrap();
    assert!(saved.changed);
    assert!(!saved.pushed, "a world without a clone cannot push");

    let text = std::fs::read_to_string(world.join("server.properties")).unwrap();
    assert!(text.contains("# keep this comment"));
    assert!(text.contains("motd=Old"));
    assert!(text.contains("accepts-transfers=true"));
    assert!(text.contains("gamemode=creative"));
}

#[tokio::test]
async fn saving_supported_properties_commits_and_pushes_to_github() {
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
    std::fs::write(
        seed.join("server.properties"),
        "motd=Old\naccepts-transfers=true\ngamemode=survival\n",
    )
    .unwrap();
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

    let core = Core::load(CoreOptions {
        data_dir: Some(data),
        token_store: Some(Arc::new(EmptyTokenStore)),
        invite_token_store: Some(Arc::new(NoopTokenStore)),
        allow_browser_open: false,
        ..CoreOptions::default()
    })
    .await
    .unwrap();

    let mut values = core.server_properties(WORLD).await.unwrap();
    values.insert("gamemode".into(), "creative".into());
    let saved = core.set_server_properties(WORLD, values).await.unwrap();
    assert!(saved.changed);
    assert!(
        saved.pushed,
        "a cloned world should push the property change"
    );

    let pushed = git(
        root,
        &[
            "--git-dir",
            remote.to_str().expect("remote path is UTF-8"),
            "show",
            "main:server.properties",
        ],
    );
    assert!(pushed.contains("gamemode=creative"), "{pushed}");
    assert!(pushed.contains("accepts-transfers=true"), "{pushed}");
}
