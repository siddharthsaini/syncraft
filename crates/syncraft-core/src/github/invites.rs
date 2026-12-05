//! Invitation acceptance with an explicit browser fallback.

use crate::error::Result;
use crate::github::api::GithubApi;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcceptOutcome {
    AcceptedByApi,
    /// GitHub would not let the app token accept it; the browser was opened instead.
    NeedsBrowser {
        url: String,
    },
}

/// Accept an invitation. GitHub's documented behavior for app user tokens and repository
/// invitations is ambiguous, so a failure to accept through the API is surfaced as a browser
/// fallback instead of being hidden.
pub async fn accept_invitation(
    api: &GithubApi,
    invitation_id: u64,
    owner: &str,
    repo: &str,
    allow_browser_open: bool,
) -> Result<AcceptOutcome> {
    match api.accept_invitation(invitation_id).await {
        Ok(()) => Ok(AcceptOutcome::AcceptedByApi),
        Err(err) if matches!(err.status, Some(401 | 403 | 404)) => {
            let url = invitations_url(owner, repo);
            if allow_browser_open {
                let _ = open::that(&url);
            }
            Ok(AcceptOutcome::NeedsBrowser { url })
        }
        Err(err) => Err(err),
    }
}

pub fn invitations_url(owner: &str, repo: &str) -> String {
    format!("https://github.com/{owner}/{repo}/invitations")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_url_points_at_the_repo_invitations_page() {
        assert_eq!(
            invitations_url("alice", "syncraft-friends"),
            "https://github.com/alice/syncraft-friends/invitations"
        );
    }
}
