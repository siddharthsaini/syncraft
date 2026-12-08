//! Shelling out to the system `git` behind a small trait.
//!
//! Tokens never appear in a command line or in `.git/config`: authentication is passed as an
//! ephemeral `http.extraheader` environment entry for the duration of one command.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;

use crate::error::{Error, ErrorKind, Result};
use crate::secret::SecretString;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

#[async_trait]
pub trait GitBackend: Send + Sync {
    async fn run(&self, cwd: &Path, args: &[String], env: &[(String, String)])
    -> Result<GitOutput>;
    async fn version(&self) -> Result<String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemGit;

#[async_trait]
impl GitBackend for SystemGit {
    async fn run(
        &self,
        cwd: &Path,
        args: &[String],
        env: &[(String, String)],
    ) -> Result<GitOutput> {
        let mut command = tokio::process::Command::new("git");
        command
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("GCM_INTERACTIVE", "Never");
        for (key, value) in env {
            command.env(key, value);
        }
        let child = command.spawn().map_err(|e| {
            Error::git(format!("Could not run git: {e}"))
                .with_action("Install Git from https://git-scm.com/downloads and restart Syncraft.")
        })?;
        let output = tokio::time::timeout(Duration::from_secs(600), child.wait_with_output())
            .await
            .map_err(|_| Error::git("Git took too long and was stopped."))?
            .map_err(|e| Error::git(format!("Git failed: {e}")))?;
        Ok(GitOutput {
            success: output.status.success(),
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        })
    }

    async fn version(&self) -> Result<String> {
        let output = self.run(Path::new("."), &["--version".into()], &[]).await?;
        if !output.success {
            return Err(
                Error::git(format!("Git is not working: {}", output.stderr.trim())).with_action(
                    "Install Git from https://git-scm.com/downloads and restart Syncraft.",
                ),
            );
        }
        Ok(output.stdout.trim().to_string())
    }
}

/// Authentication for one GitHub repo. `Debug` never prints the token.
#[derive(Clone)]
pub struct GitAuth {
    username: String,
    token: SecretString,
}

impl std::fmt::Debug for GitAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitAuth").finish_non_exhaustive()
    }
}

impl GitAuth {
    /// Git over HTTPS uses the user's GitHub login as the basic-auth username and the GitHub App
    /// user token as the password. `x-access-token` is for installation tokens and some GitHub
    /// versions reject it for `ghu_` user tokens.
    pub fn new(username: impl Into<String>, token: SecretString) -> Self {
        Self {
            username: username.into(),
            token,
        }
    }

    fn env(&self) -> Vec<(String, String)> {
        let basic = base64::engine::general_purpose::STANDARD.encode(format!(
            "{}:{}",
            self.username,
            self.token.expose()
        ));
        vec![
            ("GIT_CONFIG_COUNT".into(), "1".into()),
            (
                "GIT_CONFIG_KEY_0".into(),
                "http.https://github.com/.extraheader".into(),
            ),
            (
                "GIT_CONFIG_VALUE_0".into(),
                format!("AUTHORIZATION: basic {basic}"),
            ),
        ]
    }
}

/// A cloned world repository.
pub struct WorldGit {
    root: PathBuf,
    remote: String,
    git: std::sync::Arc<dyn GitBackend>,
    auth: Option<GitAuth>,
}

impl std::fmt::Debug for WorldGit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldGit")
            .field("root", &self.root)
            .field("remote", &self.remote)
            .finish_non_exhaustive()
    }
}

impl WorldGit {
    pub async fn clone(
        git: std::sync::Arc<dyn GitBackend>,
        remote: &str,
        dest: &Path,
        auth: Option<GitAuth>,
    ) -> Result<Self> {
        if dest.exists() {
            let mut entries = std::fs::read_dir(dest)?;
            if entries.next().is_some() {
                return Err(Error::conflict(format!(
                    "{} already exists and is not empty. Delete the local copy first.",
                    dest.display()
                )));
            }
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let env = auth.as_ref().map(GitAuth::env).unwrap_or_default();
        // The checkout happens during `clone`, before `configure` can persist these settings.
        // Without them a Windows machine with the default `core.autocrlf=true` checks out CRLF and
        // an imported save would silently commit different bytes from the source repository.
        let args: Vec<String> = vec![
            "-c".into(),
            "core.autocrlf=false".into(),
            "-c".into(),
            "core.eol=lf".into(),
            "clone".into(),
            "--depth".into(),
            "1".into(),
            "--no-tags".into(),
            "--".into(),
            remote.to_string(),
            dest.to_string_lossy().to_string(),
        ];
        let output = git.run(Path::new("."), &args, &env).await?;
        if !output.success {
            return Err(git_failure("clone the world", &output));
        }
        let repo = Self {
            root: dest.to_path_buf(),
            remote: remote.to_string(),
            git,
            auth,
        };
        repo.configure().await?;
        Ok(repo)
    }

    pub fn open(
        git: std::sync::Arc<dyn GitBackend>,
        root: &Path,
        remote: &str,
        auth: Option<GitAuth>,
    ) -> Self {
        Self {
            root: root.to_path_buf(),
            remote: remote.to_string(),
            git,
            auth,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn remote(&self) -> &str {
        &self.remote
    }

    /// Point `origin` at a different URL (used after GitHub renames an adopted repository).
    pub async fn set_remote(&mut self, remote: &str) -> Result<()> {
        self.run_checked(&[
            "remote".into(),
            "set-url".into(),
            "origin".into(),
            remote.into(),
        ])
        .await?;
        self.remote = remote.to_string();
        Ok(())
    }

    pub async fn is_repo(&self) -> bool {
        self.root.join(".git").exists()
    }

    async fn configure(&self) -> Result<()> {
        for (key, value) in [
            ("core.autocrlf", "false"),
            ("core.safecrlf", "false"),
            ("core.eol", "lf"),
            ("user.name", "Syncraft"),
            ("user.email", "syncraft@users.noreply.github.com"),
        ] {
            self.run_checked(&["config".into(), key.into(), value.into()])
                .await?;
        }
        Ok(())
    }

    fn env(&self) -> Vec<(String, String)> {
        self.auth.as_ref().map(GitAuth::env).unwrap_or_default()
    }

    pub async fn run(&self, args: &[String]) -> Result<GitOutput> {
        self.git.run(&self.root, args, &self.env()).await
    }

    pub async fn run_checked(&self, args: &[String]) -> Result<String> {
        let output = self.run(args).await?;
        if !output.success {
            return Err(git_failure(
                &format!("git {}", args.first().map(String::as_str).unwrap_or("")),
                &output,
            ));
        }
        Ok(output.stdout)
    }

    pub async fn current_branch(&self) -> Result<String> {
        let branch = self
            .run_checked(&["rev-parse".into(), "--abbrev-ref".into(), "HEAD".into()])
            .await?;
        Ok(branch.trim().to_string())
    }

    pub async fn head(&self) -> Result<String> {
        let head = self
            .run_checked(&["rev-parse".into(), "HEAD".into()])
            .await?;
        Ok(head.trim().to_string())
    }

    pub async fn is_clean(&self) -> Result<bool> {
        let status = self
            .run_checked(&[
                "status".into(),
                "--porcelain=v1".into(),
                "--untracked-files=all".into(),
            ])
            .await?;
        Ok(status.trim().is_empty())
    }

    pub async fn dirty_files(&self) -> Result<Vec<String>> {
        let status = self
            .run_checked(&[
                "status".into(),
                "--porcelain=v1".into(),
                "--untracked-files=all".into(),
            ])
            .await?;
        Ok(status
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line[3.min(line.len())..].trim().to_string())
            .collect())
    }

    pub async fn fetch(&self) -> Result<()> {
        self.run_checked(&["fetch".into(), "--prune".into(), "origin".into()])
            .await?;
        Ok(())
    }

    pub async fn fast_forward(&self) -> Result<()> {
        let branch = self.current_branch().await?;
        let remote_ref = format!("origin/{branch}");
        let output = self
            .run(&["merge".into(), "--ff-only".into(), remote_ref])
            .await?;
        if !output.success {
            return Err(Error::conflict(
                "Your local copy and the GitHub copy have diverged; Syncraft will not merge or overwrite your world.",
            )
            .with_action(
                "Open the world folder and reconcile the Git history manually, or delete the local copy and clone it again (this discards local changes).",
            ));
        }
        Ok(())
    }

    /// Replay this branch's local commits on top of `upstream`. The caller must abort on failure so
    /// a conflicted, half-rebased working tree never survives the operation.
    pub async fn rebase(&self, upstream: &str) -> Result<()> {
        let output = self.run(&["rebase".into(), upstream.to_string()]).await?;
        if !output.success {
            return Err(git_failure("rebase the world", &output));
        }
        Ok(())
    }

    pub async fn rebase_abort(&self) -> Result<()> {
        self.run_checked(&["rebase".into(), "--abort".into()])
            .await?;
        Ok(())
    }

    pub async fn conflicted_files(&self) -> Result<Vec<String>> {
        let output = self
            .run(&[
                "diff".into(),
                "--name-only".into(),
                "--diff-filter=U".into(),
            ])
            .await?;
        if !output.success {
            return Ok(Vec::new());
        }
        Ok(output
            .stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect())
    }

    pub async fn ahead_behind(&self) -> Result<(u32, u32)> {
        let branch = self.current_branch().await?;
        let spec = format!("origin/{branch}...HEAD");
        let output = self
            .run(&[
                "rev-list".into(),
                "--left-right".into(),
                "--count".into(),
                spec,
            ])
            .await?;
        if !output.success {
            return Ok((0, 0));
        }
        let mut parts = output.stdout.split_whitespace();
        let behind = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let ahead = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        Ok((ahead, behind))
    }

    pub async fn last_commit(&self) -> Option<String> {
        self.run(&["log".into(), "-1".into(), "--format=%h %s".into()])
            .await
            .ok()
            .filter(|o| o.success)
            .map(|o| o.stdout.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub async fn add_all(&self) -> Result<()> {
        self.run_checked(&["add".into(), "-A".into()]).await?;
        Ok(())
    }

    pub async fn add(&self, path: &str) -> Result<()> {
        self.run_checked(&["add".into(), "--".into(), path.into()])
            .await?;
        Ok(())
    }

    /// Stage a path even when `.gitignore` matches it. Used for files Syncraft deliberately
    /// promotes into the repository, such as the accepted `eula.txt`.
    pub async fn add_force(&self, path: &str) -> Result<()> {
        self.run_checked(&["add".into(), "-f".into(), "--".into(), path.into()])
            .await?;
        Ok(())
    }

    pub async fn has_staged_changes(&self) -> Result<bool> {
        let output = self
            .run(&["diff".into(), "--cached".into(), "--quiet".into()])
            .await?;
        Ok(!output.success)
    }

    pub async fn commit(&self, message: &str) -> Result<String> {
        self.run_checked(&["commit".into(), "-m".into(), message.into()])
            .await?;
        self.head().await
    }

    pub async fn push(&self) -> Result<()> {
        let branch = self.current_branch().await?;
        let output = self
            .run(&["push".into(), "origin".into(), format!("HEAD:{branch}")])
            .await?;
        if !output.success {
            let err = git_failure("push the world", &output);
            let err = if err.kind == ErrorKind::Conflict {
                err.with_status(409)
            } else {
                err
            };
            return Err(err);
        }
        Ok(())
    }

    /// Push this branch over GitHub, but only if GitHub still points at `expected_remote`.
    pub async fn force_push(&self, expected_remote: &str) -> Result<()> {
        let branch = self.current_branch().await?;
        let lease = format!("--force-with-lease={branch}:{expected_remote}");
        let output = self
            .run(&[
                "push".into(),
                lease,
                "origin".into(),
                format!("HEAD:{branch}"),
            ])
            .await?;
        if !output.success {
            let stderr = output.stderr.to_ascii_lowercase();
            if stderr.contains("stale info") || stderr.contains("failed to update ref") {
                return Err(Error::conflict(
                    "GitHub changed after Syncraft checked it, so nothing was overwritten.",
                )
                .with_action("Review the latest GitHub copy and try again."));
            }
            return Err(git_failure("force push the world", &output));
        }
        Ok(())
    }

    pub async fn tag(&self, name: &str, rev: &str) -> Result<()> {
        self.run_checked(&["tag".into(), name.into(), rev.into()])
            .await?;
        Ok(())
    }

    pub async fn push_tag(&self, name: &str) -> Result<()> {
        self.run_checked(&["push".into(), "origin".into(), format!("refs/tags/{name}")])
            .await?;
        Ok(())
    }

    pub async fn reset_hard(&self, rev: &str) -> Result<()> {
        self.run_checked(&["reset".into(), "--hard".into(), rev.into()])
            .await?;
        Ok(())
    }

    /// Remove untracked files and folders. Files matched by `.gitignore` are intentionally kept:
    /// they are generated server files, not world changes the user made.
    pub async fn clean_untracked(&self) -> Result<()> {
        self.run_checked(&["clean".into(), "-fd".into()]).await?;
        Ok(())
    }

    pub async fn remote_head(&self) -> Result<String> {
        let branch = self.current_branch().await?;
        let output = self
            .run_checked(&["rev-parse".into(), format!("origin/{branch}")])
            .await?;
        Ok(output.trim().to_string())
    }

    /// Writes `host.lock.json` to the working tree (without committing).
    pub async fn write_lock(&self, lock: &crate::models::LockFile) -> Result<()> {
        lock.save(&self.root.join(crate::sync::gitignore::LOCK_FILE))
    }

    pub async fn remove_lock(&self) -> Result<()> {
        match tokio::fs::remove_file(self.root.join(crate::sync::gitignore::LOCK_FILE)).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn read_lock(&self) -> Result<Option<crate::models::LockFile>> {
        crate::models::LockFile::load(&self.root.join(crate::sync::gitignore::LOCK_FILE))
    }

    /// Read a file from a commit or remote-tracking ref without touching the working tree.
    pub async fn file_at(&self, rev: &str, path: &str) -> Result<Option<String>> {
        let spec = format!("{rev}:{path}");
        let exists = self
            .run(&["cat-file".into(), "-e".into(), spec.clone()])
            .await?;
        if !exists.success {
            return Ok(None);
        }
        let output = self.run(&["show".into(), spec]).await?;
        if !output.success {
            return Ok(None);
        }
        Ok(Some(output.stdout))
    }
}

fn git_failure(action: &str, output: &GitOutput) -> Error {
    let stderr = output.stderr.trim();
    let summary = if stderr.is_empty() {
        output.stdout.trim()
    } else {
        stderr
    };
    let summary = sanitize_git_message(summary);
    let mut err = Error::git(format!("Could not {action}: {summary}"));
    if summary.contains("Authentication failed") || summary.contains("could not read Username") {
        err = Error::auth(format!(
            "GitHub rejected Git authentication: {summary}"
        ))
        .with_action(
            "Check that the Syncraft GitHub App is installed on the repository's account with Contents: read and write. If it is, sign out and back in so Syncraft gets a fresh token.",
        );
    } else if summary.contains("not a git repository") {
        err = Error::git("This folder is not a Git repository.")
            .with_action("Delete the local copy and retry.");
    } else if summary.contains("non-fast-forward") || summary.contains("fetch first") {
        err = Error::conflict("GitHub has newer changes. Syncraft will not force-push.")
            .with_action("Fetch and try again.");
    }
    err
}

fn sanitize_git_message(message: &str) -> String {
    let mut text = message.lines().take(6).collect::<Vec<_>>().join("\n");
    for marker in ["ghu_", "ghs_", "ghp_", "github_pat_"] {
        while let Some(pos) = text.find(marker) {
            let end = text[pos..]
                .find(|c: char| c.is_whitespace() || c == '\'' || c == '"')
                .map(|i| pos + i)
                .unwrap_or(text.len());
            text.replace_range(pos..end, "[redacted]");
        }
    }
    text
}

pub fn system_git_available() -> Result<String> {
    let output = std::process::Command::new("git")
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .map_err(|_| {
            Error::git("Git was not found on this computer.").with_action(
                "Install Git from https://git-scm.com/downloads, then restart Syncraft.",
            )
        })?;
    if !output.status.success() {
        return Err(Error::git("Git is installed but not working.")
            .with_action("Reinstall Git from https://git-scm.com/downloads."));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[allow(dead_code)]
fn _is_git_error(kind: ErrorKind) -> bool {
    kind == ErrorKind::Git
}

#[cfg(test)]
mod auth_tests {
    use base64::Engine;

    use super::*;

    #[test]
    fn basic_auth_uses_the_github_login_not_x_access_token() {
        let auth = GitAuth::new("alice", SecretString::new("ghu_example"));
        let env = auth.env();
        let value = env
            .iter()
            .find(|(key, _)| key == "GIT_CONFIG_VALUE_0")
            .map(|(_, value)| value)
            .unwrap();
        let encoded = value.strip_prefix("AUTHORIZATION: basic ").unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        assert_eq!(decoded, b"alice:ghu_example");
        assert!(!format!("{auth:?}").contains("ghu_"));
    }
}
