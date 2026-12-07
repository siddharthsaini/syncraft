//! Minimal GitHub REST client covering exactly the operations Syncraft needs.

use base64::Engine;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::{Error, ErrorKind, Result};
use crate::http::HttpClient;
use crate::models::PendingInvite;
use crate::secret::SecretString;

pub const DEFAULT_API: &str = "https://api.github.com";
const ACCEPT: &str = "application/vnd.github+json";

#[derive(Clone)]
pub struct GithubApi {
    http: HttpClient,
    token: SecretString,
    base: String,
}

impl std::fmt::Debug for GithubApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubApi")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct RepoInfo {
    pub id: u64,
    pub name: String,
    pub full_name: String,
    #[serde(default)]
    pub private: bool,
    pub owner: RepoOwner,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub permissions: Option<RepoPermissions>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
pub struct RepoPermissions {
    #[serde(default)]
    pub admin: bool,
    #[serde(default)]
    pub push: bool,
    #[serde(default)]
    pub pull: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct RepoOwner {
    pub login: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Collaborator {
    pub login: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RemoteFile {
    pub name: String,
    pub path: String,
    pub sha: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub encoding: Option<String>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
}

impl RemoteFile {
    pub fn decode(&self) -> Result<Vec<u8>> {
        let Some(content) = &self.content else {
            return Err(Error::github(format!(
                "GitHub did not include the contents of {} (the file may be too large).",
                self.path
            )));
        };
        if self.encoding.as_deref() == Some("base64") {
            let cleaned: String = content.chars().filter(|c| !c.is_whitespace()).collect();
            base64::engine::general_purpose::STANDARD
                .decode(cleaned)
                .map_err(|e| Error::github(format!("GitHub returned invalid file data: {e}")))
        } else {
            Ok(content.as_bytes().to_vec())
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WriteFileResponse {
    pub content: Option<FileRef>,
    pub commit: Option<CommitRef>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FileRef {
    pub sha: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommitRef {
    pub sha: String,
}

#[derive(Debug, Clone, Deserialize)]
struct InvitationRaw {
    id: u64,
    repository: InvitationRepo,
    #[serde(default)]
    inviter: Option<RepoOwner>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct InvitationRepo {
    full_name: String,
    owner: RepoOwner,
}

#[derive(Debug, Clone, Deserialize)]
struct Installation {
    id: u64,
}

impl GithubApi {
    pub fn new(http: HttpClient, token: SecretString) -> Self {
        Self {
            http,
            token,
            base: DEFAULT_API.to_string(),
        }
    }

    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    fn token(&self) -> &str {
        self.token.expose()
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base.trim_end_matches('/'), path)
    }

    pub async fn current_user(&self) -> Result<crate::github::auth::GithubUser> {
        self.http
            .request_json(Method::GET, &self.url("/user"), self.token(), None, ACCEPT)
            .await
    }

    pub async fn create_repo(&self, name: &str, description: &str) -> Result<RepoInfo> {
        if !name.starts_with("syncraft-") {
            return Err(Error::invalid(
                "Refusing to create a repository that Syncraft does not own.",
            ));
        }
        let body = json!({
            "name": name,
            "description": description,
            "private": true,
            "auto_init": true,
            "has_issues": false,
            "has_projects": false,
            "has_wiki": false,
        });
        self.http
            .request_json(Method::POST, &self.url("/user/repos"), self.token(), Some(&body), ACCEPT)
            .await
            .map_err(|mut err| {
                if err.status == Some(422) {
                    err = Error::conflict(format!(
                        "A repository named {name} already exists on your account. Choose a different world name."
                    ));
                }
                err
            })
    }

    pub async fn repo(&self, full_name: &str) -> Result<RepoInfo> {
        self.http
            .request_json(
                Method::GET,
                &self.url(&format!("/repos/{full_name}")),
                self.token(),
                None,
                ACCEPT,
            )
            .await
    }

    /// Rename a repository and set its visibility. Syncraft uses this when it adopts an existing
    /// repository as a world: Syncraft worlds are private and named `syncraft-<slug>`.
    pub async fn update_repo(
        &self,
        full_name: &str,
        name: &str,
        private: bool,
    ) -> Result<RepoInfo> {
        let body = json!({ "name": name, "private": private });
        self.http
            .request_json(
                Method::PATCH,
                &self.url(&format!("/repos/{full_name}")),
                self.token(),
                Some(&body),
                ACCEPT,
            )
            .await
            .map_err(|err| {
                if err.status == Some(422) {
                    Error::conflict(format!(
                        "GitHub could not rename the repository to {name}. A repository with that name may already exist."
                    ))
                } else if matches!(err.status, Some(403 | 404)) {
                    Error::auth(format!(
                        "Syncraft needs admin access to rename {full_name} and make it private."
                    ))
                    .with_action(
                        "Link a repository you own, or ask its owner for admin access and include it in the Syncraft GitHub App installation.",
                    )
                } else {
                    err
                }
            })
    }

    /// List `syncraft-*` repositories the signed-in user owns or collaborates on.
    pub async fn list_syncraft_repos(&self) -> Result<Vec<RepoInfo>> {
        let mut out = Vec::new();
        for page in 1..=10u32 {
            let repos: Vec<RepoInfo> = self
                .http
                .request_json(
                    Method::GET,
                    &self.url(&format!(
                        "/user/repos?affiliation=owner,collaborator&sort=updated&per_page=100&page={page}"
                    )),
                    self.token(),
                    None,
                    ACCEPT,
                )
                .await?;
            let count = repos.len();
            out.extend(
                repos
                    .into_iter()
                    .filter(|r| crate::models::repo_name_is_syncraft(&r.name)),
            );
            if count < 100 {
                break;
            }
        }
        Ok(out)
    }

    pub async fn add_collaborator(
        &self,
        owner: &str,
        repo: &str,
        username: &str,
    ) -> Result<Option<String>> {
        let body = json!({ "permission": "push" });
        let (status, bytes) = self
            .http
            .request_status(
                Method::PUT,
                &self.url(&format!("/repos/{owner}/{repo}/collaborators/{username}")),
                self.token(),
                Some(&body),
                ACCEPT,
            )
            .await?;
        if status.as_u16() == 204 {
            return Ok(None);
        }
        let invitation: Option<InvitationRaw> = serde_json::from_slice(&bytes).ok();
        Ok(invitation.map(|i| i.id.to_string()))
    }

    pub async fn list_collaborators(&self, owner: &str, repo: &str) -> Result<Vec<Collaborator>> {
        self.http
            .request_json(
                Method::GET,
                &self.url(&format!(
                    "/repos/{owner}/{repo}/collaborators?affiliation=direct&per_page=100"
                )),
                self.token(),
                None,
                ACCEPT,
            )
            .await
    }

    pub async fn delete_repo(&self, owner: &str, repo: &str) -> Result<()> {
        self.http
            .request_status(
                Method::DELETE,
                &self.url(&format!("/repos/{owner}/{repo}")),
                self.token(),
                None,
                ACCEPT,
            )
            .await?;
        Ok(())
    }

    pub async fn remove_collaborator(&self, owner: &str, repo: &str, username: &str) -> Result<()> {
        let (_, _) = self
            .http
            .request_status(
                Method::DELETE,
                &self.url(&format!("/repos/{owner}/{repo}/collaborators/{username}")),
                self.token(),
                None,
                ACCEPT,
            )
            .await?;
        Ok(())
    }

    pub async fn pending_invitations(&self) -> Result<Vec<PendingInvite>> {
        let raw: Vec<InvitationRaw> = self
            .http
            .request_json(
                Method::GET,
                &self.url("/user/repository_invitations?per_page=100"),
                self.token(),
                None,
                ACCEPT,
            )
            .await?;
        Ok(raw
            .into_iter()
            .map(|i| PendingInvite {
                id: i.id,
                repo_full_name: i.repository.full_name,
                owner: i.repository.owner.login,
                inviter: i.inviter.map(|u| u.login).unwrap_or_default(),
                html_url: i.html_url.unwrap_or_default(),
                created_at: i.created_at,
            })
            .collect())
    }

    pub async fn accept_invitation(&self, id: u64) -> Result<()> {
        self.http
            .request_status(
                Method::PATCH,
                &self.url(&format!("/user/repository_invitations/{id}")),
                self.token(),
                None,
                ACCEPT,
            )
            .await
            .map(|_| ())
            .map_err(|err| {
                if matches!(err.status, Some(401 | 403 | 404)) {
                    err.with_action(
                        "If GitHub does not let the app accept it, open the invitation in your browser and click Accept.",
                    )
                } else {
                    err
                }
            })
    }

    pub async fn decline_invitation(&self, id: u64) -> Result<()> {
        self.http
            .request_status(
                Method::DELETE,
                &self.url(&format!("/user/repository_invitations/{id}")),
                self.token(),
                None,
                ACCEPT,
            )
            .await
            .map(|_| ())
    }

    /// Read a file through the Contents API. `None` means the file does not exist.
    pub async fn get_file(
        &self,
        full_name: &str,
        path: &str,
        git_ref: Option<&str>,
    ) -> Result<Option<RemoteFile>> {
        let mut url = self.url(&format!(
            "/repos/{full_name}/contents/{}",
            encode_path(path)
        ));
        if let Some(git_ref) = git_ref {
            url.push_str("?ref=");
            url.push_str(&encode(git_ref));
        }
        match self
            .http
            .request_bytes(
                Method::GET,
                &url,
                self.token(),
                None,
                "application/vnd.github.object+json",
            )
            .await
        {
            Ok(bytes) => {
                let file: RemoteFile = serde_json::from_slice(&bytes)?;
                if file.content.is_none()
                    && let Some(download) = file.download_url.clone()
                {
                    let raw = self
                        .http
                        .request_bytes(
                            Method::GET,
                            &download,
                            self.token(),
                            None,
                            "application/vnd.github.raw",
                        )
                        .await?;
                    return Ok(Some(RemoteFile {
                        content: Some(base64::engine::general_purpose::STANDARD.encode(raw)),
                        encoding: Some("base64".into()),
                        ..file
                    }));
                }
                Ok(Some(file))
            }
            Err(err) if err.status == Some(404) => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub async fn put_file(
        &self,
        full_name: &str,
        path: &str,
        message: &str,
        content: &[u8],
        sha: Option<&str>,
        branch: Option<&str>,
    ) -> Result<WriteFileResponse> {
        let mut body = json!({
            "message": message,
            "content": base64::engine::general_purpose::STANDARD.encode(content),
        });
        if let Some(sha) = sha {
            body["sha"] = json!(sha);
        }
        if let Some(branch) = branch {
            body["branch"] = json!(branch);
        }
        self.http
            .request_json(
                Method::PUT,
                &self.url(&format!("/repos/{full_name}/contents/{}", encode_path(path))),
                self.token(),
                Some(&body),
                ACCEPT,
            )
            .await
            .map_err(|mut err| {
                if err.status == Some(422) {
                    err = Error::conflict("The file changed remotely while Syncraft was updating it. Refresh and try again.");
                }
                err
            })
    }

    /// Verify the app can see a repository, and try to add it to the installation when GitHub
    /// did not automatically grant access after creation.
    pub async fn ensure_repo_access(&self, repo: &RepoInfo) -> Result<()> {
        if self.repo(&repo.full_name).await.is_ok() {
            return Ok(());
        }
        let installations: Vec<Installation> = self
            .http
            .request_json(
                Method::GET,
                &self.url("/user/installations?per_page=100"),
                self.token(),
                None,
                ACCEPT,
            )
            .await?;
        for installation in installations {
            let result = self
                .http
                .request_status(
                    Method::PUT,
                    &self.url(&format!(
                        "/user/installations/{}/repositories/{}",
                        installation.id, repo.id
                    )),
                    self.token(),
                    None,
                    ACCEPT,
                )
                .await;
            if result.is_ok() {
                if self.repo(&repo.full_name).await.is_ok() {
                    return Ok(());
                }
                break;
            }
        }
        Err(Error::github(
            "The GitHub App cannot access the repository it just created.",
        )
        .with_action(
            "Open the Syncraft GitHub App installation, choose All repositories (or add this repository), then retry.",
        ))
    }

    /// Check that a repository is safe for Syncraft to act on: correct prefix and marker file.
    pub async fn verify_syncraft_repo(
        &self,
        full_name: &str,
    ) -> Result<Option<crate::models::WorldConfig>> {
        let repo = self.repo(full_name).await?;
        if !repo.name.starts_with("syncraft-") {
            return Ok(None);
        }
        let Some(file) = self.get_file(full_name, "syncraft.toml", None).await? else {
            return Ok(None);
        };
        let text = String::from_utf8(file.decode()?)
            .map_err(|_| Error::github("syncraft.toml is not valid UTF-8."))?;
        Ok(Some(crate::models::WorldConfig::parse(&text)?))
    }
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b'/' => out.push_str("%2F"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn encode_path(path: &str) -> String {
    path.split('/').map(encode).collect::<Vec<_>>().join("/")
}

#[allow(dead_code)]
fn _kind_is_github(kind: ErrorKind) -> bool {
    kind == ErrorKind::Github
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_encoding_is_minimal_and_safe() {
        assert_eq!(encode_path("syncraft.toml"), "syncraft.toml");
        assert_eq!(encode_path("a b/c.txt"), "a%20b/c.txt");
        assert_eq!(encode("refs/heads/main"), "refs%2Fheads%2Fmain");
    }

    #[test]
    fn decodes_base64_with_newlines() {
        let file = RemoteFile {
            name: "a".into(),
            path: "a".into(),
            sha: "x".into(),
            size: 3,
            content: Some("aGVs\nbG8=".into()),
            encoding: Some("base64".into()),
            download_url: None,
            html_url: None,
        };
        assert_eq!(file.decode().unwrap(), b"hello");
    }
}

#[cfg(test)]
mod http_tests {
    use base64::Engine;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn api(server: &MockServer) -> GithubApi {
        GithubApi::new(HttpClient::new().unwrap(), SecretString::new("test-token"))
            .with_base(server.uri())
    }

    fn repo_json() -> serde_json::Value {
        json!({
            "id": 42,
            "name": "syncraft-friends",
            "full_name": "alice/syncraft-friends",
            "private": true,
            "owner": {"login": "alice"},
            "default_branch": "main"
        })
    }

    #[tokio::test]
    async fn creates_a_private_repo_with_the_prefix() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/user/repos"))
            .and(header("authorization", "Bearer test-token"))
            .respond_with(ResponseTemplate::new(201).set_body_json(repo_json()))
            .mount(&server)
            .await;
        let repo = api(&server)
            .create_repo("syncraft-friends", "test")
            .await
            .unwrap();
        assert_eq!(repo.full_name, "alice/syncraft-friends");
        assert!(repo.private);
        let err = api(&server)
            .create_repo("not-syncraft", "test")
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
    }

    #[tokio::test]
    async fn adds_lists_and_removes_collaborators() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/repos/alice/syncraft-friends/collaborators/bob"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 7,
                "repository": {"full_name":"alice/syncraft-friends","owner":{"login":"alice"}},
                "inviter": {"login":"alice"}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/alice/syncraft-friends/collaborators"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"login":"alice"},{"login":"bob"}
            ])))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/repos/alice/syncraft-friends/collaborators/bob"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let api = api(&server);
        let invitation = api
            .add_collaborator("alice", "syncraft-friends", "bob")
            .await
            .unwrap();
        assert_eq!(invitation.as_deref(), Some("7"));
        let people = api
            .list_collaborators("alice", "syncraft-friends")
            .await
            .unwrap();
        assert_eq!(people.len(), 2);
        api.remove_collaborator("alice", "syncraft-friends", "bob")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn lists_and_accepts_invitations() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/user/repository_invitations"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": 99,
                "repository": {"full_name":"alice/syncraft-friends","owner":{"login":"alice"}},
                "inviter": {"login":"alice"},
                "html_url": "https://github.com/alice/syncraft-friends/invitations",
                "created_at": "2026-01-01T00:00:00Z"
            }])))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/user/repository_invitations/99"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        let invites = api(&server).pending_invitations().await.unwrap();
        assert_eq!(invites[0].repo_full_name, "alice/syncraft-friends");
        api(&server).accept_invitation(99).await.unwrap();
    }

    #[tokio::test]
    async fn reads_and_writes_files_with_sha() {
        let server = MockServer::start().await;
        let contents = base64::engine::general_purpose::STANDARD.encode(b"schema = 1\n");
        Mock::given(method("GET"))
            .and(path("/repos/alice/syncraft-friends/contents/syncraft.toml"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "name":"syncraft.toml","path":"syncraft.toml","sha":"abc",
                "size":10,"content":contents,"encoding":"base64"
            })))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/repos/alice/syncraft-friends/contents/syncraft.toml"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "content":{"sha":"def"},"commit":{"sha":"123"}
            })))
            .mount(&server)
            .await;
        let api = api(&server);
        let file = api
            .get_file("alice/syncraft-friends", "syncraft.toml", None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(file.sha, "abc");
        assert!(file.decode().unwrap().starts_with(b"schema"));
        api.put_file(
            "alice/syncraft-friends",
            "syncraft.toml",
            "update",
            b"schema = 1\n",
            Some("abc"),
            None,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn identifies_only_syncraft_repositories() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/alice/syncraft-friends"))
            .respond_with(ResponseTemplate::new(200).set_body_json(repo_json()))
            .mount(&server)
            .await;
        let config = crate::models::WorldConfig::new_owned("Friends", "1.21.4", "alice")
            .to_toml()
            .unwrap();
        Mock::given(method("GET"))
            .and(path("/repos/alice/syncraft-friends/contents/syncraft.toml"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "name":"syncraft.toml","path":"syncraft.toml","sha":"abc","size":config.len(),
                "content": base64::engine::general_purpose::STANDARD.encode(config.as_bytes()),
                "encoding":"base64"
            })))
            .mount(&server)
            .await;
        let config = api(&server)
            .verify_syncraft_repo("alice/syncraft-friends")
            .await
            .unwrap();
        assert!(config.is_some());
    }

    #[tokio::test]
    async fn maps_missing_files_to_none() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(
                "/repos/alice/syncraft-friends/contents/host.lock.json",
            ))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message":"Not Found"})))
            .mount(&server)
            .await;
        let file = api(&server)
            .get_file("alice/syncraft-friends", "host.lock.json", None)
            .await
            .unwrap();
        assert!(file.is_none());
    }
}

#[cfg(test)]
mod access_tests {
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn attempts_to_attach_a_repo_to_the_installation() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/alice/syncraft-friends"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message":"Not Found"})))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/user/installations"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"id": 77}])))
            .mount(&server)
            .await;
        let put = Mock::given(method("PUT"))
            .and(path("/user/installations/77/repositories/42"))
            .respond_with(ResponseTemplate::new(204));
        put.mount(&server).await;
        let api = GithubApi::new(HttpClient::new().unwrap(), SecretString::new("test-token"))
            .with_base(server.uri());
        let repo = RepoInfo {
            id: 42,
            name: "syncraft-friends".into(),
            full_name: "alice/syncraft-friends".into(),
            private: true,
            owner: RepoOwner {
                login: "alice".into(),
            },
            default_branch: Some("main".into()),
            html_url: None,
            permissions: None,
        };
        let err = api.ensure_repo_access(&repo).await.unwrap_err();
        assert!(err.action.unwrap_or_default().contains("installation"));
    }
}
