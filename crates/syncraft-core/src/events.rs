//! Events emitted by the core. The UI is a projection of these plus requested snapshots.

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::models::{LockFile, PendingInvite, ServerStatus, WorldConfig, WorldRecord};
use crate::update::UpdateView;

#[derive(Debug, Clone)]
pub enum CoreEvent {
    Progress {
        world: Option<String>,
        task: String,
        pct: Option<f32>,
        detail: Option<String>,
    },
    ConsoleLine {
        world: String,
        line: String,
    },
    ServerState {
        world: String,
        status: ServerStatus,
    },
    LockChanged {
        world: String,
        lock: Option<LockFile>,
    },
    WorldsChanged,
    InvitationsChanged {
        invitations: Vec<PendingInvite>,
    },
    LoggedIn {
        login: crate::github::auth::GithubUser,
    },
    LoggedOut,
    BridgeState {
        world: String,
        address: Option<String>,
        detail: Option<String>,
    },
    Error {
        world: Option<String>,
        error: Error,
    },
    Warning {
        world: Option<String>,
        message: String,
    },
    /// The updater's snapshot changed (check finished, download progressed/staged, applied, or
    /// failed). The tray and every open window read it without polling the network.
    UpdateChanged {
        view: UpdateView,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressView {
    pub task: String,
    pub pct: Option<f32>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldCard {
    pub record: WorldRecord,
    pub config: Option<WorldConfig>,
    pub lock: Option<LockFile>,
    pub local_copy: bool,
    pub server: ServerStatus,
}
