//! Generate `whitelist.json` from the world's Syncraft members.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil::atomic_write;
use crate::http::HttpClient;
use crate::models::WorldConfig;

const MOJANG_PROFILE: &str = "https://api.mojang.com/users/profiles/minecraft";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerIdentity {
    pub name: String,
    pub uuid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhitelistEntry {
    pub uuid: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WhitelistReport {
    pub entries: Vec<WhitelistEntry>,
    pub skipped: Vec<String>,
}

#[async_trait]
pub trait NameResolver: Send + Sync {
    async fn resolve(&self, name: &str) -> Result<Option<PlayerIdentity>>;
}

#[derive(Clone)]
pub struct MojangNameResolver {
    http: HttpClient,
    cache_path: PathBuf,
}

impl MojangNameResolver {
    pub fn new(http: HttpClient, cache_path: PathBuf) -> Self {
        Self { http, cache_path }
    }

    fn load_cache(&self) -> BTreeMap<String, String> {
        std::fs::read_to_string(&self.cache_path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save_cache(&self, cache: &BTreeMap<String, String>) -> Result<()> {
        if let Some(parent) = self.cache_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        atomic_write(
            &self.cache_path,
            serde_json::to_vec_pretty(cache)?.as_slice(),
        )
    }
}

#[async_trait]
impl NameResolver for MojangNameResolver {
    async fn resolve(&self, name: &str) -> Result<Option<PlayerIdentity>> {
        let url = format!("{MOJANG_PROFILE}/{}", encode(name));
        match self.http.get_json::<MojangProfile>(&url).await {
            Ok(profile) => {
                let uuid = dash_uuid(&profile.id);
                let mut cache = self.load_cache();
                cache.insert(name.to_ascii_lowercase(), uuid.clone());
                self.save_cache(&cache)?;
                Ok(Some(PlayerIdentity {
                    name: profile.name,
                    uuid,
                }))
            }
            Err(err) if err.status == Some(404) || err.status == Some(204) => Ok(None),
            Err(err) if err.kind == crate::error::ErrorKind::Network => {
                // Offline fallback only: a cached UUID may be stale if the name changed hands.
                let cache = self.load_cache();
                if let Some(uuid) = cache.get(&name.to_ascii_lowercase()) {
                    tracing::warn!("Mojang unavailable; using cached UUID for {name}");
                    Ok(Some(PlayerIdentity {
                        name: name.to_string(),
                        uuid: uuid.clone(),
                    }))
                } else {
                    Err(err)
                }
            }
            Err(err) => Err(err),
        }
    }
}

#[derive(Debug, Deserialize)]
struct MojangProfile {
    id: String,
    name: String,
}

pub async fn generate_whitelist(
    world_dir: &Path,
    config: &WorldConfig,
    resolver: &dyn NameResolver,
) -> Result<WhitelistReport> {
    let mut entries = Vec::new();
    let mut skipped = Vec::new();
    for member in &config.members {
        let name = member.minecraft.trim();
        if name.is_empty() {
            skipped.push(format!("{} has no Minecraft name", member.github));
            continue;
        }
        match resolver.resolve(name).await? {
            Some(identity) => entries.push(WhitelistEntry {
                uuid: identity.uuid,
                name: identity.name,
            }),
            None => {
                return Err(Error::invalid(format!(
                    "Minecraft username {name} (for GitHub user {}) does not exist.",
                    member.github
                ))
                .with_action("Fix the Minecraft name in Members and try again."));
            }
        }
    }
    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    entries.dedup_by(|a, b| a.uuid.eq_ignore_ascii_case(&b.uuid));
    if entries.is_empty() {
        return Err(Error::not_ready(
            "Nobody has a Minecraft username yet, so the whitelist would be empty and lock everyone out.",
        )
        .with_action("Open Members and add your Minecraft username first."));
    }
    std::fs::create_dir_all(world_dir)?;
    atomic_write(
        &world_dir.join("whitelist.json"),
        serde_json::to_vec_pretty(&entries)?.as_slice(),
    )?;
    Ok(WhitelistReport { entries, skipped })
}

pub fn whitelist_path(world_dir: &Path) -> PathBuf {
    world_dir.join("whitelist.json")
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'_' {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub fn dash_uuid(raw: &str) -> String {
    let hex: String = raw.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 {
        return raw.to_string();
    }
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::models::Member;

    struct FakeResolver {
        known: BTreeMap<String, String>,
        calls: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl NameResolver for FakeResolver {
        async fn resolve(&self, name: &str) -> Result<Option<PlayerIdentity>> {
            self.calls.lock().unwrap().push(name.to_string());
            Ok(self.known.get(name).map(|uuid| PlayerIdentity {
                name: name.to_string(),
                uuid: uuid.clone(),
            }))
        }
    }

    fn world() -> WorldConfig {
        let mut world = WorldConfig::new_owned("Friends", "1.21.4", "alice");
        world.members[0].minecraft = "AliceMC".into();
        world.members.push(Member {
            github: "bob".into(),
            minecraft: "BobMC".into(),
            iroh_id: String::new(),
        });
        world
    }

    #[tokio::test]
    async fn writes_expected_whitelist() {
        let dir = tempfile::tempdir().unwrap();
        let resolver = FakeResolver {
            known: BTreeMap::from([
                (
                    "AliceMC".into(),
                    "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(),
                ),
                (
                    "BobMC".into(),
                    "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb".into(),
                ),
            ]),
            calls: Mutex::new(Vec::new()),
        };
        let report = generate_whitelist(dir.path(), &world(), &resolver)
            .await
            .unwrap();
        assert_eq!(report.entries.len(), 2);
        let text = std::fs::read_to_string(whitelist_path(dir.path())).unwrap();
        assert!(text.contains("AliceMC"));
        assert!(text.contains("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"));
    }

    #[tokio::test]
    async fn skips_members_without_names_but_requires_one_entry() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = world();
        config.members[0].minecraft.clear();
        let resolver = FakeResolver {
            known: BTreeMap::from([(
                "BobMC".into(),
                "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb".into(),
            )]),
            calls: Mutex::new(Vec::new()),
        };
        let report = generate_whitelist(dir.path(), &config, &resolver)
            .await
            .unwrap();
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.skipped.len(), 1);

        config.members[1].minecraft.clear();
        let err = generate_whitelist(dir.path(), &config, &resolver)
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::NotReady);
    }

    #[tokio::test]
    async fn unknown_names_are_actionable_errors() {
        let dir = tempfile::tempdir().unwrap();
        let resolver = FakeResolver {
            known: BTreeMap::new(),
            calls: Mutex::new(Vec::new()),
        };
        let err = generate_whitelist(dir.path(), &world(), &resolver)
            .await
            .unwrap_err();
        assert!(err.message.contains("does not exist"));
    }

    #[test]
    fn formats_undashed_uuids() {
        assert_eq!(
            dash_uuid("069a79f444e94726a5befca90e38aaf5"),
            "069a79f4-44e9-4726-a5be-fca90e38aaf5"
        );
    }
}
