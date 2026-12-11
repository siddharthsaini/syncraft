//! Per-device configuration and the optional GitHub App configuration file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil::atomic_write;
use crate::paths::DataPaths;

pub const CONFIG_SCHEMA: u32 = 2;
pub const DEFAULT_SERVER_PORT: u16 = 25565;
pub const DEFAULT_BRIDGE_PORT: u16 = 25565;
pub const DEFAULT_RAM_MB: u32 = 4096;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorldPrefs {
    #[serde(default = "default_ram")]
    pub ram_mb: u32,
    #[serde(default = "default_server_port")]
    pub server_port: u16,
    #[serde(default)]
    pub bridge_port: Option<u16>,
    #[serde(default)]
    pub motd: Option<String>,
}

fn default_ram() -> u32 {
    DEFAULT_RAM_MB
}
fn default_server_port() -> u16 {
    DEFAULT_SERVER_PORT
}

impl Default for WorldPrefs {
    fn default() -> Self {
        Self {
            ram_mb: DEFAULT_RAM_MB,
            server_port: DEFAULT_SERVER_PORT,
            bridge_port: None,
            motd: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    #[default]
    Purple,
    Blue,
    Teal,
    Orange,
    Rose,
}

impl Accent {
    pub fn label(self) -> &'static str {
        match self {
            Self::Purple => "Purple",
            Self::Blue => "Blue",
            Self::Teal => "Teal",
            Self::Orange => "Orange",
            Self::Rose => "Rose",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    Horizon,
    Sunrise,
    HyprNeon,
    DeepOcean,
}

impl ThemePreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Horizon => "Horizon",
            Self::Sunrise => "Sunrise",
            Self::HyprNeon => "Hypr Neon",
            Self::DeepOcean => "Deep Ocean",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Horizon => "The pixel sunset",
            Self::Sunrise => "A warm dawn",
            Self::HyprNeon => "Neon on pure black",
            Self::DeepOcean => "Light through deep",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FontChoice {
    #[default]
    System,
    Rounded,
    Mono,
    Serif,
}

impl FontChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Bricolage",
            Self::Rounded => "Display",
            Self::Mono => "Geist Mono",
            Self::Serif => "Serif",
        }
    }

    /// A cross-platform family with sensible fallbacks. `None` means the platform UI font.
    pub fn family(self) -> Option<&'static str> {
        match self {
            Self::System => Some("Bricolage Grotesque"),
            Self::Rounded => Some("Bricolage Grotesque Display"),
            Self::Mono => Some("Geist Mono"),
            Self::Serif => Some("Georgia"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeviceConfig {
    #[serde(default = "config_schema")]
    pub schema: u32,
    #[serde(default = "default_device_name")]
    pub device_name: String,
    #[serde(default = "default_ram")]
    pub default_ram_mb: u32,
    #[serde(default = "default_takeover_hours")]
    pub force_takeover_hours: u32,
    #[serde(default)]
    pub include_snapshots: bool,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default)]
    pub accent: Accent,
    #[serde(default)]
    pub theme_preset: ThemePreset,
    #[serde(default)]
    pub font: FontChoice,
    /// The frosted-glass presentation: a gradient backdrop under translucent panels. On by
    /// default; Settings can turn it off.
    #[serde(default = "default_frosted_glass")]
    pub frosted_glass: bool,
    /// How milky the frosted panels are, 0 to 100.
    #[serde(default = "default_frost")]
    pub frost: u8,
    /// How transparent the app window is: 0 keeps it opaque, 100 shows the apps behind it.
    #[serde(default = "default_transparency")]
    pub transparency: u8,
    /// How strongly the windows behind the transparent app are blurred, 0 (sharp) to 100.
    #[serde(default = "default_blur")]
    pub blur: u8,
    #[serde(default)]
    pub worlds: BTreeMap<String, WorldPrefs>,
    /// Check GitHub Releases ~10 s after launch and every 6 h. A defaulted field needs no schema
    /// bump; `DeviceConfig::load` accepts old files unchanged.
    #[serde(default = "default_true")]
    pub auto_update_check: bool,
}

fn config_schema() -> u32 {
    CONFIG_SCHEMA
}
fn default_takeover_hours() -> u32 {
    12
}
fn default_frost() -> u8 {
    30
}
fn default_transparency() -> u8 {
    50
}
fn default_blur() -> u8 {
    60
}
fn default_frosted_glass() -> bool {
    true
}
fn default_true() -> bool {
    true
}
fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(|v| v.trim().trim_end_matches(".local").to_string())
        .unwrap_or_else(|| "My device".to_string())
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            schema: CONFIG_SCHEMA,
            device_name: default_device_name(),
            default_ram_mb: DEFAULT_RAM_MB,
            force_takeover_hours: default_takeover_hours(),
            include_snapshots: false,
            theme: ThemeMode::System,
            accent: Accent::Purple,
            theme_preset: ThemePreset::Horizon,
            font: FontChoice::System,
            frosted_glass: default_frosted_glass(),
            frost: default_frost(),
            transparency: default_transparency(),
            blur: default_blur(),
            worlds: BTreeMap::new(),
            auto_update_check: true,
        }
    }
}

impl DeviceConfig {
    pub fn load(paths: &DataPaths) -> Result<Self> {
        let path = paths.config_file();
        if !path.exists() {
            let config = Self::default();
            config.save(paths)?;
            return Ok(config);
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| Error::config(format!("Could not read {}: {e}", path.display())))?;
        let mut config: Self = toml::from_str(&text)?;
        if config.schema > CONFIG_SCHEMA {
            return Err(Error::config(format!(
                "This config was written by a newer Syncraft (schema {}). Update Syncraft to open it.",
                config.schema
            )));
        }
        if config.schema < CONFIG_SCHEMA {
            // The frosted look became the default in schema 2. Older configs could not
            // have chosen it, so they pick it up once; turning it off afterwards sticks.
            config.frosted_glass = true;
            config.schema = CONFIG_SCHEMA;
        }
        config.frost = config.frost.min(100);
        config.transparency = config.transparency.min(100);
        config.blur = config.blur.min(100);
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self, paths: &DataPaths) -> Result<()> {
        self.validate()?;
        let text = toml::to_string_pretty(self)?;
        atomic_write(&paths.config_file(), text.as_bytes())
    }

    pub fn validate(&self) -> Result<()> {
        if self.device_name.trim().is_empty() {
            return Err(Error::config("Device name cannot be empty."));
        }
        if self.default_ram_mb < 512 {
            return Err(Error::config("RAM must be at least 512 MB."));
        }
        for (id, prefs) in &self.worlds {
            if prefs.ram_mb < 512 {
                return Err(Error::config(format!(
                    "World {id}: RAM must be at least 512 MB."
                )));
            }
        }
        Ok(())
    }

    pub fn prefs(&self, world: &str) -> WorldPrefs {
        self.worlds.get(world).cloned().unwrap_or(WorldPrefs {
            ram_mb: self.default_ram_mb,
            ..WorldPrefs::default()
        })
    }

    pub fn set_prefs(&mut self, world: &str, prefs: WorldPrefs) {
        self.worlds.insert(world.to_string(), prefs);
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
struct AppFile {
    github: Option<GithubFile>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct GithubFile {
    client_id: Option<String>,
    /// Client ID of the classic OAuth app used only for `repo:invite` (private invitations).
    invite_client_id: Option<String>,
}

/// Public Client ID of Syncraft's registered GitHub App. A Client ID is not a secret; it is the
/// public identifier that lets "Continue with GitHub" start the official device flow without any
/// end-user configuration.
pub const BUNDLED_GITHUB_CLIENT_ID: Option<&str> = Some("Iv23li5LAvR6NvPq92G3");

/// Public Client ID of the classic OAuth app used only for `repo:invite` (private invitation
/// listing). The release builder registers that app and sets this constant; it is not a secret.
/// `None` until then, in which case Syncraft falls back to the link/browser flow.
pub const BUNDLED_INVITE_CLIENT_ID: Option<&str> = Some("Ov23liagtuQNMzSObcqK");

/// Resolve the GitHub App Client ID.
///
/// Precedence: runtime env (development override) → bundled release ID → local app.toml.
/// End users of a correctly packaged Syncraft never touch this.
pub fn github_client_id(paths: &DataPaths) -> Option<String> {
    if let Ok(value) = std::env::var("SYNCRAFT_GITHUB_CLIENT_ID") {
        let trimmed = value.trim().to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    if let Some(id) = BUNDLED_GITHUB_CLIENT_ID
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        return Some(id.to_string());
    }
    for candidate in app_config_candidates(paths) {
        if let Some(id) = read_client_id(&candidate) {
            return Some(id);
        }
    }
    None
}

/// Resolve the classic OAuth app Client ID used only for repository invitations.
///
/// GitHub App user tokens cannot see private repository invitations before the invitee accepts
/// (the user has no access to the repo yet), so a `repo:invite` OAuth token is used for
/// `GET/PATCH/DELETE /user/repository_invitations*`. There is no bundled ID: register a small
/// classic OAuth app (Device Flow + `repo:invite`) and set `SYNCRAFT_INVITE_CLIENT_ID` or
/// `[github] invite_client_id` in `config/app.toml`.
pub fn github_invite_client_id(paths: &DataPaths) -> Option<String> {
    if let Ok(value) = std::env::var("SYNCRAFT_INVITE_CLIENT_ID") {
        let trimmed = value.trim().to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    if let Some(id) = BUNDLED_INVITE_CLIENT_ID
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        return Some(id.to_string());
    }
    for candidate in app_config_candidates(paths) {
        if let Some(id) = read_invite_client_id(&candidate) {
            return Some(id);
        }
    }
    None
}

fn app_config_candidates(paths: &DataPaths) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("SYNCRAFT_APP_CONFIG") {
        candidates.push(PathBuf::from(path));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("config").join("app.toml"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("config").join("app.toml"));
        candidates.push(dir.join("app.toml"));
    }
    candidates.push(paths.app_config_file());
    candidates
}

fn read_client_id(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let app: AppFile = toml::from_str(&text).ok()?;
    app.github
        .and_then(|g| g.client_id)
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

fn read_invite_client_id(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let app: AppFile = toml::from_str(&text).ok()?;
    app.github
        .and_then(|g| g.invite_client_id)
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}
