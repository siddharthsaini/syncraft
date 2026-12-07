//! The host lock protocol. Push success is lock acquisition; there is no heartbeat in v1.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::fsutil::human_size;
use crate::models::LockFile;
use crate::sync::git::WorldGit;
use crate::sync::gitignore::LOCK_FILE;

pub const WARN_FILE_BYTES: u64 = 50_000_000;
pub const BLOCK_FILE_BYTES: u64 = 100_000_000;

#[derive(Debug, Clone)]
pub struct AcquiredLock {
    pub lock: LockFile,
    pub previous_head: String,
    pub forced: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ReleaseOutcome {
    pub commit: Option<String>,
    pub warnings: Vec<String>,
    pub pushed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LargeFileCheck {
    pub warnings: Vec<PathBuf>,
    pub blocked: Vec<PathBuf>,
}

pub async fn acquire(
    repo: &WorldGit,
    lock: LockFile,
    force: bool,
    stale_after_hours: u32,
    accept_eula: bool,
) -> Result<AcquiredLock> {
    if !repo.is_repo().await {
        return Err(Error::not_ready("The world has not been cloned yet."));
    }
    if !repo.is_clean().await? {
        let dirty = repo.dirty_files().await.unwrap_or_default();
        let preview = dirty.into_iter().take(5).collect::<Vec<_>>().join(", ");
        return Err(Error::conflict(
            "Your local world has changes that have not been pushed. Syncraft will not hide them by taking the host lock.",
        )
        .with_action(format!(
            "Commit or discard the local changes, then retry. Changed: {}",
            if preview.is_empty() { "unknown files".into() } else { preview }
        )));
    }
    repo.fetch().await?;
    repo.fast_forward().await.map_err(|err| {
        err.with_action(
            "Your local world and GitHub have diverged. Back up the local copy, then delete and re-clone it.",
        )
    })?;

    let existing_lock = match repo.read_lock().await {
        Ok(lock) => lock,
        Err(err) if force => {
            tracing::warn!(
                "ignoring malformed remote host.lock.json because force takeover was requested"
            );
            let _ = err;
            None
        }
        Err(err) => {
            return Err(err.with_action(
                "Force take over to replace a malformed host lock, or repair host.lock.json on GitHub.",
            ));
        }
    };
    if let Some(existing) = existing_lock {
        let stale = existing.is_stale(stale_after_hours);
        if !stale || !force {
            let age = human_age(&existing);
            let message = if stale {
                format!(
                    "{} has held the host lock for {age}, which is past the {} hour stale threshold.",
                    existing.holder, stale_after_hours
                )
            } else {
                format!(
                    "{} is hosting this world right now (lock age {age}). Join them instead.",
                    existing.holder
                )
            };
            let action = if stale {
                "If you are sure they are offline, use Force take over. Their unpushed progress may be lost."
            } else {
                "Join the running server instead of starting a second host."
            };
            return Err(Error::conflict(message).with_action(action));
        }
    }

    if accept_eula {
        if !crate::server::eula::is_accepted(repo.root()) {
            crate::server::eula::accept(repo.root())?;
        }
        // `eula.txt` is in the generated .gitignore, but the acceptance belongs to the world:
        // force-add it so the lock commit publishes it to every device.
        repo.add_force(crate::server::eula::EULA_FILE_NAME).await?;
    }

    let previous_head = repo.head().await?;
    repo.write_lock(&lock).await?;
    repo.add(LOCK_FILE).await?;
    let message = format!(
        "syncraft: acquire host lock for {} ({})",
        lock.holder, lock.session
    );
    repo.commit(&message).await?;
    match repo.push().await {
        Ok(()) => Ok(AcquiredLock {
            lock,
            previous_head,
            forced: force,
        }),
        Err(push_error) => {
            // We did not acquire the lock. Return the local clone to exactly the state it had
            // before we tried, so the user can retry without a stray commit.
            let _ = repo.reset_hard(&previous_head).await;
            let _ = repo.fetch().await;
            let remote_lock = repo.read_lock().await.ok().flatten();
            let detail = remote_lock
                .as_ref()
                .map(|other| format!("{} won the race and now holds the host lock.", other.holder))
                .unwrap_or_else(|| "Another host pushed first.".to_string());
            Err(Error::conflict(format!(
                "Could not take the host lock. {detail} Your local world was not changed."
            ))
            .with_action("Join the new host, or wait until they stop hosting and try again.")
            .with_status(push_error.status.unwrap_or(409)))
        }
    }
}

pub async fn release(repo: &WorldGit, session: &str) -> Result<ReleaseOutcome> {
    let check = scan_large_files(repo.root())?;
    if !check.blocked.is_empty() {
        let names = check
            .blocked
            .iter()
            .take(3)
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(Error::conflict(format!(
            "The world contains a file larger than GitHub's 100 MB limit: {names}. Syncraft did not commit or push."
        ))
        .with_action(
            "Delete or move the large files out of the world folder, then stop hosting again.",
        ));
    }
    let mut warnings: Vec<String> = check
        .warnings
        .iter()
        .map(|p| {
            let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            format!(
                "{} is {} (GitHub warns above 50 MB).",
                p.strip_prefix(repo.root()).unwrap_or(p).display(),
                human_size(size)
            )
        })
        .collect();

    repo.remove_lock().await?;
    repo.add_all().await?;
    let mut commit = None;
    if repo.has_staged_changes().await? {
        let message = format!("syncraft: save world and release host lock ({session})");
        commit = Some(repo.commit(&message).await?);
    }
    if commit.is_none()
        && let Ok((0, _)) = repo.ahead_behind().await
    {
        return Ok(ReleaseOutcome {
            commit: None,
            warnings,
            pushed: false,
        });
    }
    match repo.push().await {
        Ok(()) => Ok(ReleaseOutcome {
            commit,
            warnings,
            pushed: true,
        }),
        Err(err) => {
            warnings.push(
                "Your world is committed locally but was not pushed. Nothing was lost; retry stop hosting when GitHub is reachable."
                    .to_string(),
            );
            Err(Error::new(err.kind, err.message)
                .with_action(
                    "Keep Syncraft open and retry Stop hosting. Syncraft will never force-push.",
                )
                .with_status(err.status.unwrap_or(409)))
        }
    }
}

/// Retry a previously committed stop when the push failed. Used when the server is already
/// stopped and the lock was already removed locally.
pub async fn push_pending(repo: &WorldGit) -> Result<()> {
    repo.push().await
}

pub fn scan_large_files(root: &Path) -> Result<LargeFileCheck> {
    let mut check = LargeFileCheck::default();
    for entry in walkdir::WalkDir::new(root).follow_links(false) {
        let entry = entry.map_err(|e| Error::storage(format!("Could not scan the world: {e}")))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
        if should_skip_world_path(relative) {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if size > BLOCK_FILE_BYTES {
            check.blocked.push(entry.path().to_path_buf());
        } else if size > WARN_FILE_BYTES {
            check.warnings.push(entry.path().to_path_buf());
        }
    }
    Ok(check)
}

/// Generated server files that must never be committed or copied into a world repository.
pub(crate) fn should_skip_world_path(relative: &Path) -> bool {
    let mut components = relative.components();
    let first = components
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("");
    if matches!(
        first,
        ".git" | "logs" | "crash-reports" | "cache" | "libraries" | "versions"
    ) {
        return true;
    }
    let name = relative.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".jar") || name == "session.lock" || name == "usercache.json"
}

pub fn human_age(lock: &LockFile) -> String {
    let seconds = lock.age().num_seconds().max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60)
    } else {
        format!("{}d {}h", seconds / 86_400, (seconds % 86_400) / 3600)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use chrono::Utc;

    use super::*;
    use crate::models::{GITATTRIBUTES, GITIGNORE, WorldConfig};
    use crate::server::eula;
    use crate::sync::git::SystemGit;

    async fn git(dir: &Path, args: &[&str]) -> String {
        let git = SystemGit;
        use crate::sync::git::GitBackend;
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = git.run(dir, &args, &[]).await.unwrap();
        assert!(
            out.success,
            "git {args:?} failed: {}\n{}",
            out.stdout, out.stderr
        );
        out.stdout
    }

    async fn seed_remote(dir: &Path) -> (String, WorldGit) {
        let remote = dir.join("remote.git");
        std::fs::create_dir_all(&remote).unwrap();
        git(&remote, &["init", "--bare", "-b", "main"]).await;
        let seed = dir.join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "-b", "main"]).await;
        git(&seed, &["config", "user.name", "Seed"]).await;
        git(&seed, &["config", "user.email", "seed@example.com"]).await;
        std::fs::write(seed.join(".gitattributes"), GITATTRIBUTES).unwrap();
        std::fs::write(seed.join(".gitignore"), GITIGNORE).unwrap();
        std::fs::write(
            seed.join("syncraft.toml"),
            WorldConfig::new_owned("Test World", "1.21.4", "alice")
                .to_toml()
                .unwrap(),
        )
        .unwrap();
        git(&seed, &["add", "-A"]).await;
        git(&seed, &["commit", "-m", "seed"]).await;
        let remote_url = file_url(&remote);
        git(&seed, &["remote", "add", "origin", &remote_url]).await;
        git(&seed, &["push", "-u", "origin", "main"]).await;
        let clone_dir = dir.join("clone");
        let repo = WorldGit::clone(Arc::new(SystemGit), &remote_url, &clone_dir, None)
            .await
            .unwrap();
        (remote_url, repo)
    }

    fn file_url(path: &Path) -> String {
        let mut text = path.to_string_lossy().replace('\\', "/");
        if !text.starts_with('/') {
            text.insert(0, '/');
        }
        format!("file://{text}")
    }

    fn lock(holder: &str) -> LockFile {
        LockFile::new(holder, "Test-PC", "iroh-id")
    }

    #[tokio::test]
    async fn acquire_and_release_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let (_url, repo) = seed_remote(dir.path()).await;
        let acquired = acquire(&repo, lock("alice"), false, 12, false)
            .await
            .unwrap();
        assert_eq!(repo.read_lock().await.unwrap().unwrap().holder, "alice");
        std::fs::write(repo.root().join("world-data.txt"), b"hello").unwrap();
        let released = release(&repo, &acquired.lock.session).await.unwrap();
        assert!(released.pushed);
        assert!(repo.read_lock().await.unwrap().is_none());
        let (ahead, behind) = repo.ahead_behind().await.unwrap();
        assert_eq!((ahead, behind), (0, 0));
    }

    #[tokio::test]
    async fn acquiring_the_lock_publishes_the_accepted_eula() {
        let dir = tempfile::tempdir().unwrap();
        let (url, repo) = seed_remote(dir.path()).await;
        assert!(!eula::is_accepted(repo.root()));

        acquire(&repo, lock("alice"), false, 12, true)
            .await
            .unwrap();

        assert!(eula::is_accepted(repo.root()));
        assert!(repo.is_clean().await.unwrap());
        let second = WorldGit::clone(Arc::new(SystemGit), &url, &dir.path().join("second"), None)
            .await
            .unwrap();
        assert!(
            eula::is_accepted(second.root()),
            "another device must receive the accepted eula from GitHub"
        );
    }

    #[tokio::test]
    async fn second_host_loses_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let (url, first) = seed_remote(dir.path()).await;
        acquire(&first, lock("alice"), false, 12, false)
            .await
            .unwrap();
        let second_dir = dir.path().join("second");
        let second = WorldGit::clone(Arc::new(SystemGit), &url, &second_dir, None)
            .await
            .unwrap();
        let err = acquire(&second, lock("bob"), false, 12, false)
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::Conflict);
        assert!(err.message.contains("alice"));
        assert!(second.is_clean().await.unwrap());
    }

    #[tokio::test]
    async fn force_cannot_steal_a_fresh_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (url, first) = seed_remote(dir.path()).await;
        acquire(&first, lock("alice"), false, 12, false)
            .await
            .unwrap();
        let second = WorldGit::clone(Arc::new(SystemGit), &url, &dir.path().join("second"), None)
            .await
            .unwrap();
        let err = acquire(&second, lock("bob"), true, 12, false)
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::Conflict);
        assert!(err.message.contains("alice"));
    }

    #[tokio::test]
    async fn stale_lock_requires_force() {
        let dir = tempfile::tempdir().unwrap();
        let (_url, repo) = seed_remote(dir.path()).await;
        let stale = LockFile {
            started_at: Utc::now() - chrono::Duration::hours(13),
            ..lock("alice")
        };
        repo.write_lock(&stale).await.unwrap();
        repo.add(LOCK_FILE).await.unwrap();
        repo.commit("stale lock").await.unwrap();
        repo.push().await.unwrap();
        let err = acquire(&repo, lock("bob"), false, 12, false)
            .await
            .unwrap_err();
        assert!(err.message.contains("stale threshold"));
        let acquired = acquire(&repo, lock("bob"), true, 12, false).await.unwrap();
        assert!(acquired.forced);
        assert_eq!(repo.read_lock().await.unwrap().unwrap().holder, "bob");
    }

    #[tokio::test]
    async fn rejected_push_keeps_local_world_intact() {
        let dir = tempfile::tempdir().unwrap();
        let (url, repo) = seed_remote(dir.path()).await;
        let acquired = acquire(&repo, lock("alice"), false, 12, false)
            .await
            .unwrap();
        let other_dir = dir.path().join("other");
        let other = WorldGit::clone(Arc::new(SystemGit), &url, &other_dir, None)
            .await
            .unwrap();
        std::fs::write(other.root().join("other.txt"), b"remote change").unwrap();
        other.add_all().await.unwrap();
        other.commit("remote change").await.unwrap();
        other.push().await.unwrap();

        std::fs::write(repo.root().join("precious-world.dat"), b"do not lose me").unwrap();
        let err = release(&repo, &acquired.lock.session).await.unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::Conflict);
        assert!(repo.root().join("precious-world.dat").exists());
        let (ahead, _) = repo.ahead_behind().await.unwrap();
        assert!(ahead >= 1, "local commit must remain for retry");
        assert!(repo.is_clean().await.unwrap());
    }

    #[tokio::test]
    async fn crlf_bytes_survive_a_clone() {
        let dir = tempfile::tempdir().unwrap();
        let (url, _repo) = seed_remote(dir.path()).await;
        let seed = dir.path().join("seed");
        std::fs::write(seed.join("crlf.txt"), b"one\r\ntwo\r\n").unwrap();
        git(&seed, &["add", "crlf.txt"]).await;
        git(&seed, &["commit", "-m", "crlf"]).await;
        git(&seed, &["push"]).await;
        let clone_dir = dir.path().join("crlf-clone");
        WorldGit::clone(Arc::new(SystemGit), &url, &clone_dir, None)
            .await
            .unwrap();
        let bytes = std::fs::read(clone_dir.join("crlf.txt")).unwrap();
        assert_eq!(bytes, b"one\r\ntwo\r\n");
    }

    #[test]
    fn large_file_guard_blocks_github_limit() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big.dat");
        let file = std::fs::File::create(&big).unwrap();
        file.set_len(BLOCK_FILE_BYTES + 1).unwrap();
        let check = scan_large_files(dir.path()).unwrap();
        assert_eq!(check.blocked.len(), 1);
        assert!(check.warnings.is_empty());
    }

    #[test]
    fn large_file_guard_warns_at_fifty_megabytes() {
        let dir = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(dir.path().join("warn.dat")).unwrap();
        file.set_len(WARN_FILE_BYTES + 1).unwrap();
        let check = scan_large_files(dir.path()).unwrap();
        assert_eq!(check.warnings.len(), 1);
        assert!(check.blocked.is_empty());
    }

    #[test]
    fn age_is_human_readable() {
        let lock = LockFile {
            started_at: Utc::now() - chrono::Duration::minutes(65),
            ..lock("alice")
        };
        assert_eq!(human_age(&lock), "1h 5m");
    }
}
