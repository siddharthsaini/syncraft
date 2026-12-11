//! UI-free core logic for Syncraft.
#![forbid(unsafe_code)]

pub mod config;
pub mod error;
pub mod events;
pub mod facade;
pub mod fsutil;
pub mod github;
pub mod http;
pub mod jre;
pub mod members;
pub mod models;
pub mod mojang;
pub mod net;
pub mod paths;
pub mod secret;
pub mod server;
pub mod sync;
pub mod update;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub use error::{Error, ErrorKind, Result};
pub use events::{CoreEvent, ProgressView, WorldCard};
pub use facade::{
    AcceptInviteResult, Core, CoreHealth, CoreOptions, InstalledJre, RenameResult,
    RuntimeArtifacts, SUPPORTED_SERVER_PROPERTIES, ServerPropertiesSaved, VersionChangeResult,
};
pub use models::{
    IncomingInvite, InviteResult, JoinState, LockFile, Member, NewWorldSettings, PendingInvite,
    PerformanceSnapshot, ServerPhase, ServerStatus, SyncStatus, VersionEntry, WorldConfig,
    WorldRecord, WorldState,
};
pub use update::{InstallKind, InstallTarget, RelaunchPlan, Relauncher, UpdateState, UpdateView};
