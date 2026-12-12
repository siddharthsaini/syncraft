//! Build and sign `latest.json` from a release `dist/` folder.
//!
//! Used by `.github/workflows/release.yml` in the publish job, and usable locally to inspect or
//! re-sign a release. It shares the manifest types with the client, so the two can never drift.
//!
//! ```sh
//! SYNCRAFT_UPDATE_SIGNING_KEY=<seed hex> \
//!   cargo run -p syncraft-core --example make_update_manifest -- \
//!   --dist dist --tag v1.2.0 --mandatory=false --min-supported 1.1.0 \
//!   --notes "Fixes the thing"
//! ```
//!
//! The tag must equal the workspace version in `Cargo.toml`, otherwise installed clients would be
//! offered the same update forever. The generator writes `dist/latest.json` and
//! `dist/latest.json.sig` (base64).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ed25519_dalek::Signer;
use semver::Version;
use sha2::{Digest, Sha256};
use syncraft_core::update::manifest::{Manifest, PlatformAsset};
use syncraft_core::update::verify::{
    encode_signature, public_key_hex, signing_key_from_hex, verify_manifest,
};

const DEFAULT_REPO: &str = "siddharthsaini/syncraft";
const DEFAULT_CHANNEL: &str = "stable";
const EXPECTED_PLATFORMS: [&str; 3] = ["windows-x86_64", "macos-aarch64", "linux-x86_64"];

#[derive(Debug, Clone)]
struct Args {
    dist: PathBuf,
    tag: String,
    channel: String,
    mandatory: bool,
    min_supported: Option<String>,
    notes: String,
    published_at: Option<String>,
    repo: String,
    out: Option<PathBuf>,
    cargo_toml: PathBuf,
    allow_missing: bool,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("make_update_manifest: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let workspace_version = workspace_version(&args.cargo_toml)?;
    let tag_version = args
        .tag
        .strip_prefix('v')
        .ok_or_else(|| format!("tag {:?} must start with 'v' (e.g. v1.2.0)", args.tag))?;
    if tag_version != workspace_version {
        return Err(format!(
            "tag {:?} does not match the workspace version {workspace_version:?} in {}. Installed clients would be offered the same update forever.",
            args.tag,
            args.cargo_toml.display()
        ));
    }
    let version = Version::parse(tag_version)
        .map_err(|error| format!("tag {:?} is not semver: {error}", args.tag))?;

    let min_supported = match args.min_supported.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) => {
            let minimum = Version::parse(value)
                .map_err(|error| format!("--min-supported {value:?} is not semver: {error}"))?;
            if minimum.cmp_precedence(&version).is_gt() {
                return Err(format!(
                    "--min-supported {minimum} is newer than the release version {version}"
                ));
            }
            Some(value.to_string())
        }
    };

    let (platforms, missing) = collect_platforms(&args)?;
    if platforms.is_empty() {
        return Err(format!(
            "no release assets found in {} (expected Syncraft.exe and Syncraft-{}-… archives)",
            args.dist.display(),
            args.tag
        ));
    }
    if !args.allow_missing && !missing.is_empty() {
        return Err(format!(
            "missing release assets for {} in {}. Pass --allow-missing-platforms only if this is intentional.",
            missing.join(", "),
            args.dist.display()
        ));
    }

    let manifest = Manifest {
        schema: syncraft_core::update::MANIFEST_SCHEMA,
        channel: args.channel.clone(),
        version: version.to_string(),
        published_at: args.published_at.clone().unwrap_or_else(|| {
            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        }),
        mandatory: args.mandatory,
        min_supported_version: min_supported,
        notes: if args.notes.trim().is_empty() {
            format!("Syncraft {version} is available.")
        } else {
            args.notes.clone()
        },
        notes_url: Some(format!(
            "https://github.com/{}/releases/tag/{}",
            args.repo, args.tag
        )),
        platforms,
    };
    // The same validation the client runs, so a bad manifest fails here instead of on every
    // installed copy.
    manifest
        .validate()
        .map_err(|error| format!("the generated manifest is invalid: {error}"))?;
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("could not serialize the manifest: {error}"))?;

    let seed = [
        "SYNCRAFT_UPDATE_SIGNING_KEY",
        "SYNCRAFT_UPDATE_SIGNING_KEY_BACKUP",
    ]
    .into_iter()
    .find_map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()))
    .ok_or_else(|| {
        "SYNCRAFT_UPDATE_SIGNING_KEY (or …_BACKUP) must hold the 32-byte hex signing seed"
            .to_string()
    })?;
    let key = signing_key_from_hex(&seed).map_err(|error| error.message)?;
    let signature = key.sign(&bytes);

    let out = args
        .out
        .clone()
        .unwrap_or_else(|| args.dist.join("latest.json"));
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    std::fs::write(&out, &bytes)
        .map_err(|error| format!("could not write {}: {error}", out.display()))?;
    let sig_path = PathBuf::from(format!("{}.sig", out.display()));
    std::fs::write(&sig_path, encode_signature(&signature))
        .map_err(|error| format!("could not write {}: {error}", sig_path.display()))?;

    // Prove the pair we just wrote verifies against the public half before CI publishes it.
    verify_manifest(
        &[key.verifying_key()],
        &bytes,
        encode_signature(&signature).as_bytes(),
    )
    .map_err(|error| format!("the generated signature does not verify: {error}"))?;

    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    println!("wrote {} (base64 ed25519)", sig_path.display());
    println!("version {} channel {}", manifest.version, manifest.channel);
    println!("public key {}", public_key_hex(&key));
    for (platform, asset) in &manifest.platforms {
        println!(
            "  {platform}: {} ({} bytes, sha256 {}…)",
            asset.url,
            asset.size,
            &asset.sha256[..12]
        );
    }
    Ok(())
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        dist: PathBuf::from("dist"),
        tag: String::new(),
        channel: DEFAULT_CHANNEL.to_string(),
        mandatory: false,
        min_supported: None,
        notes: String::new(),
        published_at: None,
        repo: DEFAULT_REPO.to_string(),
        out: None,
        cargo_toml: PathBuf::from("Cargo.toml"),
        allow_missing: false,
    };
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut index = 0;
    while index < argv.len() {
        let flag = argv[index].clone();
        index += 1;
        let mut take = |name: &str| -> Result<String, String> {
            let value = argv
                .get(index)
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))?;
            index += 1;
            Ok(value)
        };
        match flag.as_str() {
            "--dist" => args.dist = PathBuf::from(take("--dist")?),
            "--tag" => args.tag = take("--tag")?,
            "--channel" => args.channel = take("--channel")?,
            "--min-supported" => args.min_supported = Some(take("--min-supported")?),
            "--notes" => args.notes = take("--notes")?,
            "--published-at" => args.published_at = Some(take("--published-at")?),
            "--repo" => args.repo = take("--repo")?,
            "--out" => args.out = Some(PathBuf::from(take("--out")?)),
            "--cargo-toml" => args.cargo_toml = PathBuf::from(take("--cargo-toml")?),
            "--mandatory" => {
                // Accept `--mandatory`, `--mandatory=true` and `--mandatory true`.
                args.mandatory = match argv.get(index).map(String::as_str) {
                    Some("true") | Some("false") => {
                        let raw = argv[index].clone();
                        index += 1;
                        parse_bool(&raw)?
                    }
                    _ => true,
                };
            }
            "--allow-missing-platforms" => args.allow_missing = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other if other.starts_with("--mandatory=") => {
                args.mandatory = parse_bool(&other["--mandatory=".len()..])?;
            }
            other => return Err(format!("unknown argument {other:?}\n\n{USAGE}")),
        }
    }
    if args.tag.trim().is_empty() {
        return Err(format!("--tag is required (e.g. v1.2.0)\n\n{USAGE}"));
    }
    Ok(args)
}

const USAGE: &str = "\
usage: make_update_manifest --tag v1.2.0 [options]
  --dist <dir>                 release assets (default: dist)
  --tag <vX.Y.Z>               release tag; must equal the workspace version
  --channel <name>             manifest channel (default: stable)
  --mandatory[=true|false]     force every older install to update
  --min-supported <version>    installs below this must update (no leading v)
  --notes <markdown>           banner notes (default: a one-line message)
  --published-at <rfc3339>     release time (default: now)
  --repo <owner/name>          GitHub repository (default: siddharthsaini/syncraft)
  --out <path>                 manifest path (default: <dist>/latest.json)
  --cargo-toml <path>          workspace manifest to validate against
  --allow-missing-platforms    do not require all three platform assets
";

fn parse_bool(raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" | "" => Ok(false),
        other => Err(format!("{other:?} is not a boolean")),
    }
}

fn workspace_version(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("could not read {}: {error}", path.display()))?;
    let mut in_workspace = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_workspace = line == "[workspace.package]";
            continue;
        }
        if in_workspace
            && let Some(rest) = line.strip_prefix("version")
            && let Some(value) = rest.trim().strip_prefix('=')
        {
            let value = value.trim().trim_matches('"');
            if !value.is_empty() {
                return Ok(value.to_string());
            }
        }
    }
    Err(format!(
        "could not find [workspace.package] version in {}",
        path.display()
    ))
}

fn collect_platforms(
    args: &Args,
) -> Result<(BTreeMap<String, PlatformAsset>, Vec<String>), String> {
    let entries = std::fs::read_dir(&args.dist)
        .map_err(|error| format!("could not read {}: {error}", args.dist.display()))?;
    let prefix = format!("Syncraft-{}-", args.tag);
    let mut platforms = BTreeMap::new();
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let (platform, format, entry_point) = if name == "Syncraft.exe" {
            ("windows-x86_64".to_string(), "exe", None)
        } else if name.starts_with(&prefix) && name.ends_with(".app.tar.gz") {
            let rest = &name[prefix.len()..name.len() - ".app.tar.gz".len()];
            let arch = macos_arch(rest.strip_prefix("macos-").unwrap_or(rest))?;
            (format!("macos-{arch}"), "app.tar.gz", None)
        } else if name.starts_with(&prefix) && name.ends_with(".tar.gz") {
            let rest = &name[prefix.len()..name.len() - ".tar.gz".len()];
            let arch = linux_arch(rest.strip_prefix("linux-").unwrap_or(rest))?;
            (
                format!("linux-{arch}"),
                "tar.gz",
                Some("syncraft-app".to_string()),
            )
        } else {
            continue;
        };
        let path = entry.path();
        let sha256 = sha256_file(&path)?;
        let size = std::fs::metadata(&path)
            .map_err(|error| format!("could not stat {}: {error}", path.display()))?
            .len();
        let url = format!(
            "https://github.com/{}/releases/download/{}/{}",
            args.repo, args.tag, name
        );
        platforms.insert(
            platform,
            PlatformAsset {
                url,
                sha256,
                size,
                format: format.to_string(),
                entry: entry_point,
            },
        );
    }
    let missing: Vec<String> = EXPECTED_PLATFORMS
        .iter()
        .filter(|platform| !platforms.contains_key(**platform))
        .map(|platform| (*platform).to_string())
        .collect();
    Ok((platforms, missing))
}

fn macos_arch(raw: &str) -> Result<&'static str, String> {
    match raw {
        "arm64" | "aarch64" => Ok("aarch64"),
        "x86_64" | "x64" | "amd64" => Ok("x86_64"),
        other => Err(format!("unknown macOS architecture {other:?}")),
    }
}

fn linux_arch(raw: &str) -> Result<&'static str, String> {
    match raw {
        "x86_64" | "x64" | "amd64" => Ok("x86_64"),
        "aarch64" | "arm64" => Ok("aarch64"),
        other => Err(format!("unknown Linux architecture {other:?}")),
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("could not open {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("could not read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}
