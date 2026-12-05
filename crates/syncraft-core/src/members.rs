//! Remote membership changes. Membership lives in `syncraft.toml` and never requires a clone.

use async_trait::async_trait;

use crate::error::{Error, ErrorKind, Result};
use crate::github::api::GithubApi;
use crate::models::{Member, WorldConfig, validate_github, validate_minecraft};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSnapshot {
    pub bytes: Vec<u8>,
    pub sha: String,
}

#[async_trait]
pub trait RemoteWorld: Send + Sync {
    async fn read_file(&self, repo_full_name: &str, path: &str) -> Result<Option<FileSnapshot>>;
    async fn write_file(
        &self,
        repo_full_name: &str,
        path: &str,
        message: &str,
        bytes: &[u8],
        sha: Option<&str>,
    ) -> Result<()>;
}

#[derive(Clone)]
pub struct GithubRemoteWorld {
    api: GithubApi,
}

impl GithubRemoteWorld {
    pub fn new(api: GithubApi) -> Self {
        Self { api }
    }
}

#[async_trait]
impl RemoteWorld for GithubRemoteWorld {
    async fn read_file(&self, repo_full_name: &str, path: &str) -> Result<Option<FileSnapshot>> {
        let Some(file) = self.api.get_file(repo_full_name, path, None).await? else {
            return Ok(None);
        };
        Ok(Some(FileSnapshot {
            bytes: file.decode()?,
            sha: file.sha,
        }))
    }

    async fn write_file(
        &self,
        repo_full_name: &str,
        path: &str,
        message: &str,
        bytes: &[u8],
        sha: Option<&str>,
    ) -> Result<()> {
        self.api
            .put_file(repo_full_name, path, message, bytes, sha, None)
            .await
            .map(|_| ())
    }
}

pub async fn read_remote_config(
    store: &dyn RemoteWorld,
    repo_full_name: &str,
) -> Result<(WorldConfig, String)> {
    let file = store
        .read_file(repo_full_name, "syncraft.toml")
        .await?
        .ok_or_else(|| {
            Error::github(
                "This repository does not contain syncraft.toml, so Syncraft will not touch it.",
            )
            .with_action("Only join worlds created by Syncraft.")
        })?;
    let text = String::from_utf8(file.bytes)
        .map_err(|_| Error::github("syncraft.toml is not valid UTF-8."))?;
    Ok((WorldConfig::parse(&text)?, file.sha))
}

pub async fn add_member(
    store: &dyn RemoteWorld,
    repo_full_name: &str,
    github: &str,
    minecraft: &str,
    iroh_id: &str,
) -> Result<WorldConfig> {
    validate_github(github)?;
    if !minecraft.is_empty() {
        validate_minecraft(minecraft)?;
    }
    mutate_with_retry(store, repo_full_name, |config| {
        if config.is_member(github) {
            return Err(Error::conflict(format!(
                "{github} is already a member of this world."
            )));
        }
        config.members.push(Member {
            github: github.to_string(),
            minecraft: minecraft.to_string(),
            iroh_id: iroh_id.to_string(),
        });
        Ok(format!("syncraft: add {github} to members"))
    })
    .await
}

/// Update the signed-in member's Minecraft name and iroh id. Empty arguments are left unchanged.
pub async fn update_my_member(
    store: &dyn RemoteWorld,
    repo_full_name: &str,
    github: &str,
    minecraft: Option<&str>,
    iroh_id: Option<&str>,
) -> Result<WorldConfig> {
    if let Some(name) = minecraft
        && !name.is_empty()
    {
        validate_minecraft(name)?;
    }
    mutate_with_retry(store, repo_full_name, |config| {
        let member = config.member_mut(github).ok_or_else(|| {
            Error::conflict(format!(
                "{github} is not listed in this world's syncraft.toml. Ask the host to invite you."
            ))
        })?;
        if let Some(name) = minecraft {
            member.minecraft = name.to_string();
        }
        if let Some(id) = iroh_id {
            member.iroh_id = id.to_string();
        }
        Ok(format!("syncraft: update {github} member details"))
    })
    .await
}

pub async fn remove_member(
    store: &dyn RemoteWorld,
    repo_full_name: &str,
    github: &str,
) -> Result<WorldConfig> {
    mutate_with_retry(store, repo_full_name, |config| {
        if config.owner().github.eq_ignore_ascii_case(github) {
            return Err(Error::invalid(
                "The owner cannot be removed from their own world. Delete the GitHub repository instead.",
            ));
        }
        let before = config.members.len();
        config.members.retain(|m| !m.github.eq_ignore_ascii_case(github));
        if config.members.len() == before {
            return Err(Error::invalid(format!("{github} is not a member of this world.")));
        }
        Ok(format!("syncraft: remove {github} from members"))
    })
    .await
}

async fn mutate_with_retry<F>(
    store: &dyn RemoteWorld,
    repo_full_name: &str,
    mutate: F,
) -> Result<WorldConfig>
where
    F: Fn(&mut WorldConfig) -> Result<String>,
{
    let mut last_error = None;
    for attempt in 0..2 {
        let (mut config, sha) = read_remote_config(store, repo_full_name).await?;
        let message = mutate(&mut config)?;
        config.validate()?;
        let text = config.to_toml()?;
        match store
            .write_file(
                repo_full_name,
                "syncraft.toml",
                &message,
                text.as_bytes(),
                Some(&sha),
            )
            .await
        {
            Ok(()) => return Ok(config),
            Err(err) if err.kind == ErrorKind::Conflict && attempt == 0 => {
                last_error = Some(err);
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_error.unwrap_or_else(|| Error::conflict("Could not update syncraft.toml.")))
}

/// Read the small files join mode needs. This deliberately does not clone the world.
pub async fn read_join_state(
    store: &dyn RemoteWorld,
    repo_full_name: &str,
) -> crate::models::JoinState {
    let mut state = crate::models::JoinState {
        checked_at: Some(chrono::Utc::now()),
        ..Default::default()
    };
    match read_remote_config(store, repo_full_name).await {
        Ok((config, _)) => state.config = Some(config),
        Err(err) => {
            state.error = Some(err.to_string());
            return state;
        }
    }
    match store.read_file(repo_full_name, "host.lock.json").await {
        Ok(Some(file)) => match std::str::from_utf8(&file.bytes)
            .map_err(|_| Error::storage("host.lock.json is not UTF-8."))
            .and_then(crate::models::LockFile::parse)
        {
            Ok(lock) => state.lock = Some(lock),
            Err(err) => state.error = Some(err.to_string()),
        },
        Ok(None) => {}
        Err(err) => state.error = Some(err.to_string()),
    }
    state
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct FakeWorld {
        files: Mutex<BTreeMap<(String, String), FileSnapshot>>,
        writes: Mutex<Vec<String>>,
        conflict_once: Mutex<bool>,
    }

    #[async_trait]
    impl RemoteWorld for FakeWorld {
        async fn read_file(&self, repo: &str, path: &str) -> Result<Option<FileSnapshot>> {
            Ok(self
                .files
                .lock()
                .unwrap()
                .get(&(repo.into(), path.into()))
                .cloned())
        }

        async fn write_file(
            &self,
            repo: &str,
            path: &str,
            message: &str,
            bytes: &[u8],
            sha: Option<&str>,
        ) -> Result<()> {
            if *self.conflict_once.lock().unwrap() {
                *self.conflict_once.lock().unwrap() = false;
                return Err(Error::conflict("simulated race"));
            }
            self.writes.lock().unwrap().push(message.to_string());
            let new_sha = format!("sha-{}", bytes.len());
            let old = self
                .files
                .lock()
                .unwrap()
                .get(&(repo.into(), path.into()))
                .cloned();
            if let (Some(expected), Some(old)) = (sha, old)
                && expected != old.sha
            {
                return Err(Error::conflict("stale sha"));
            }
            self.files.lock().unwrap().insert(
                (repo.into(), path.into()),
                FileSnapshot {
                    bytes: bytes.to_vec(),
                    sha: new_sha,
                },
            );
            Ok(())
        }
    }

    fn seed(store: &FakeWorld) {
        let config = WorldConfig::new_owned("Friends", "1.21.4", "alice");
        store.files.lock().unwrap().insert(
            ("alice/syncraft-friends".into(), "syncraft.toml".into()),
            FileSnapshot {
                bytes: config.to_toml().unwrap().into_bytes(),
                sha: "seed".into(),
            },
        );
    }

    #[tokio::test]
    async fn adds_and_removes_member_remotely() {
        let store = FakeWorld::default();
        seed(&store);
        let config = add_member(&store, "alice/syncraft-friends", "bob", "BobMC", "id")
            .await
            .unwrap();
        assert!(config.is_member("bob"));
        assert_eq!(config.member("bob").unwrap().minecraft, "BobMC");
        let config = remove_member(&store, "alice/syncraft-friends", "bob")
            .await
            .unwrap();
        assert!(!config.is_member("bob"));
    }

    #[tokio::test]
    async fn owner_cannot_be_removed() {
        let store = FakeWorld::default();
        seed(&store);
        let err = remove_member(&store, "alice/syncraft-friends", "alice")
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
    }

    #[tokio::test]
    async fn update_fills_minecraft_name_and_iroh_id() {
        let store = FakeWorld::default();
        seed(&store);
        let config = update_my_member(
            &store,
            "alice/syncraft-friends",
            "alice",
            Some("AliceMC"),
            Some("endpoint"),
        )
        .await
        .unwrap();
        assert_eq!(config.owner().minecraft, "AliceMC");
        assert_eq!(config.owner().iroh_id, "endpoint");
    }

    #[tokio::test]
    async fn retries_once_on_conflict() {
        let store = FakeWorld::default();
        seed(&store);
        *store.conflict_once.lock().unwrap() = true;
        let config = add_member(&store, "alice/syncraft-friends", "bob", "", "")
            .await
            .unwrap();
        assert!(config.is_member("bob"));
        assert_eq!(store.writes.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn join_state_reads_without_a_clone() {
        let store = FakeWorld::default();
        seed(&store);
        let lock = crate::models::LockFile::new("alice", "PC", "id");
        store.files.lock().unwrap().insert(
            ("alice/syncraft-friends".into(), "host.lock.json".into()),
            FileSnapshot {
                bytes: serde_json::to_vec(&lock).unwrap(),
                sha: "lock".into(),
            },
        );
        let state = crate::members::read_join_state(&store, "alice/syncraft-friends").await;
        assert!(state.config.is_some());
        assert_eq!(state.lock.unwrap().holder, "alice");
    }
}
