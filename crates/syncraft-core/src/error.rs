//! User-facing error type. Every variant carries a message that can be shown directly.

use std::fmt;

/// Broad category, used by the UI to decide which recovery action to offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Config,
    Auth,
    Network,
    Github,
    Git,
    Server,
    Storage,
    InvalidInput,
    Conflict,
    NotReady,
}

/// An actionable error. `message` is safe to display and never contains a token.
#[derive(Debug, Clone)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    pub action: Option<String>,
    /// HTTP status when the error came from a server, for callers that handle 404/409 specially.
    pub status: Option<u16>,
}

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            action: None,
            status: None,
        }
    }

    pub fn with_action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidInput, message)
    }

    pub fn config(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Config, message)
    }

    pub fn auth(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Auth, message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Network, message)
    }

    pub fn github(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Github, message)
    }

    pub fn git(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Git, message)
    }

    pub fn server(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Server, message)
    }

    pub fn storage(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Storage, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Conflict, message)
    }

    pub fn not_ready(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotReady, message)
    }

    pub fn github_not_configured() -> Self {
        Self::config(
            "GitHub sign-in is unavailable because this build has no public GitHub App ID.",
        )
        .with_action(
            "Use an official Syncraft release, or ask the person who built this app to package it with its public GitHub App Client ID.",
        )
    }

    pub fn not_signed_in() -> Self {
        Self::auth("You are not signed in to GitHub.")
            .with_action("Sign in with GitHub and try again.")
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Self::storage(format!("File operation failed: {value}"))
    }
}

impl From<serde_json::Error> for Error {
    fn from(value: serde_json::Error) -> Self {
        Self::storage(format!("Could not read or write JSON: {value}"))
    }
}

impl From<toml::de::Error> for Error {
    fn from(value: toml::de::Error) -> Self {
        Self::config(format!("Could not read configuration: {value}"))
    }
}

impl From<toml::ser::Error> for Error {
    fn from(value: toml::ser::Error) -> Self {
        Self::config(format!("Could not write configuration: {value}"))
    }
}

impl From<reqwest::Error> for Error {
    fn from(value: reqwest::Error) -> Self {
        let message = if value.is_timeout() {
            "The network request timed out.".to_string()
        } else if value.is_connect() {
            "Could not connect to the server. Check your internet connection.".to_string()
        } else {
            format!("Network request failed: {value}")
        };
        Self::network(message)
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(value: zip::result::ZipError) -> Self {
        Self::storage(format!("Could not unpack the download: {value}"))
    }
}

pub type Result<T> = std::result::Result<T, Error>;
