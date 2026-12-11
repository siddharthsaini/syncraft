//! Temurin JRE resolution, verified download, safe extraction, and discovery.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil::{atomic_write, contained_join, safe_relative_path};
use crate::http::{Checksum, HttpClient, ProgressCallback};
use crate::paths::DataPaths;

const ADOPTIUM_ASSETS: &str = "https://api.adoptium.net/v3/assets/latest";
const MAX_EXTRACTED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 20_000;

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    binary: Binary,
}

#[derive(Debug, Clone, Deserialize)]
struct Binary {
    package: Package,
}

#[derive(Debug, Clone, Deserialize)]
struct Package {
    link: String,
    checksum: String,
    name: String,
    size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaInstall {
    pub root: PathBuf,
    pub java: PathBuf,
    pub major: u32,
    pub version_line: String,
}

impl JavaInstall {
    pub fn from_dir(root: &Path, major: u32) -> Result<Self> {
        let java = find_java(root).ok_or_else(|| {
            Error::storage(format!(
                "The Java runtime in {} is incomplete. Delete it and retry.",
                root.display()
            ))
        })?;
        let version_line = java_version_sync(&java)?;
        Ok(Self {
            root: root.to_path_buf(),
            java,
            major,
            version_line,
        })
    }

    pub fn load_metadata(root: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(root.join("syncraft-jre.json")).ok()?;
        let info: JavaInfo = serde_json::from_str(&text).ok()?;
        let java = root.join(info.java_relative);
        if !java.exists() {
            return None;
        }
        Some(Self {
            root: root.to_path_buf(),
            java,
            major: info.major,
            version_line: info.version_line,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct JavaInfo {
    major: u32,
    java_relative: String,
    version_line: String,
    archive: String,
}

#[derive(Clone)]
pub struct JreManager {
    http: HttpClient,
    paths: DataPaths,
    os: String,
    arch: String,
}

impl JreManager {
    pub fn new(http: HttpClient, paths: DataPaths) -> Self {
        Self {
            http,
            paths,
            os: current_os().to_string(),
            arch: current_arch().to_string(),
        }
    }

    #[cfg(test)]
    pub fn with_platform(mut self, os: &str, arch: &str) -> Self {
        self.os = os.to_string();
        self.arch = arch.to_string();
        self
    }

    pub async fn ensure_java(
        &self,
        requested_major: u32,
        progress: Option<ProgressCallback>,
    ) -> Result<JavaInstall> {
        // Offline first: an already installed JRE (including a mapped major) means no network.
        for major in [
            requested_major,
            fallback_major(requested_major, &self.os, &self.arch),
        ] {
            if let Some(install) = JavaInstall::load_metadata(&self.paths.jre(major)) {
                if let Some(cb) = &progress {
                    let len = std::fs::metadata(&install.java)
                        .map(|m| m.len())
                        .unwrap_or(0);
                    cb(len, Some(len));
                }
                return Ok(install);
            }
        }
        let pkg = self.resolve(requested_major).await?;
        let actual_major = pkg.0;
        let package = pkg.1;
        let final_dir = self.paths.jre(actual_major);
        if let Some(install) = JavaInstall::load_metadata(&final_dir) {
            if let Some(cb) = &progress {
                cb(package.size, Some(package.size));
            }
            return Ok(install);
        }
        if final_dir.exists() {
            tracing::warn!("removing incomplete JRE at {}", final_dir.display());
            std::fs::remove_dir_all(&final_dir)?;
        }

        let stage = self
            .paths
            .jre_dir()
            .join(format!(".stage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&stage)?;
        let archive_path = stage.join(&package.name);
        let result = async {
            if let Some(cb) = &progress {
                cb(0, Some(package.size));
            }
            self.http
                .download(
                    &package.link,
                    &archive_path,
                    Some(Checksum::Sha256(package.checksum.clone())),
                    progress.clone(),
                )
                .await?;
            let extract_dir = stage.join("runtime");
            std::fs::create_dir_all(&extract_dir)?;
            if package.name.ends_with(".zip") {
                extract_zip(&archive_path, &extract_dir)?;
            } else if package.name.ends_with(".tar.gz") || package.name.ends_with(".tgz") {
                extract_tar_gz(&archive_path, &extract_dir)?;
            } else {
                return Err(Error::storage(format!(
                    "Unsupported Java archive format: {}",
                    package.name
                )));
            }
            let java = find_java(&extract_dir).ok_or_else(|| {
                Error::storage("The downloaded Java runtime did not contain a java executable.")
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = std::fs::metadata(&java) {
                    let mut perms = meta.permissions();
                    perms.set_mode(perms.mode() | 0o755);
                    let _ = std::fs::set_permissions(&java, perms);
                }
            }
            let version_line = run_java_version(&java).await?;
            let relative = java
                .strip_prefix(&stage)
                .map_err(|_| Error::storage("Could not locate the extracted Java runtime."))?
                .to_path_buf();
            if final_dir.exists() {
                std::fs::remove_dir_all(&stage)?;
            } else {
                std::fs::rename(&stage, &final_dir).map_err(|e| {
                    Error::storage(format!("Could not finish installing Java: {e}"))
                })?;
            }
            let final_java = final_dir.join(&relative);
            let info = JavaInfo {
                major: actual_major,
                java_relative: relative.to_string_lossy().replace('\\', "/"),
                version_line: version_line.clone(),
                archive: package.name.clone(),
            };
            atomic_write(
                &final_dir.join("syncraft-jre.json"),
                serde_json::to_vec_pretty(&info)?.as_slice(),
            )?;
            Ok(JavaInstall {
                root: final_dir.clone(),
                java: final_java,
                major: actual_major,
                version_line,
            })
        }
        .await;
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&stage);
        }
        result
    }

    async fn resolve(&self, requested: u32) -> Result<(u32, Package)> {
        if let Some(package) = self.fetch_asset(requested).await? {
            return Ok((requested, package));
        }
        let fallback = fallback_major(requested, &self.os, &self.arch);
        if fallback == requested {
            return Err(Error::network(format!(
                "No Temurin JRE is available for Java {requested} on this platform."
            )));
        }
        tracing::warn!("Java {requested} unavailable; using nearest Temurin Java {fallback}");
        let package = self.fetch_asset(fallback).await?.ok_or_else(|| {
            Error::network(format!(
                "Temurin has no JRE for Java {fallback} on {}-{}.",
                self.os, self.arch
            ))
        })?;
        Ok((fallback, package))
    }

    async fn fetch_asset(&self, major: u32) -> Result<Option<Package>> {
        let url = format!(
            "{ADOPTIUM_ASSETS}/{major}/hotspot?architecture={}&image_type=jre&os={}&vendor=eclipse",
            url_encode(&self.arch),
            url_encode(&self.os)
        );
        let assets: Vec<Asset> = match self.http.get_json(&url).await {
            Ok(assets) => assets,
            Err(err) if err.kind == crate::error::ErrorKind::Network => return Err(err),
            Err(_) => Vec::new(),
        };
        Ok(assets.into_iter().next().map(|a| a.binary.package))
    }
}

pub fn current_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "mac",
        "windows" => "windows",
        _ => "linux",
    }
}

pub fn current_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        other => other,
    }
}

pub fn fallback_major(requested: u32, os: &str, arch: &str) -> u32 {
    let candidates: Vec<u32> = [8, 11, 17, 21, 25]
        .into_iter()
        .filter(|major| !(os == "mac" && arch == "aarch64" && *major == 8))
        .collect();
    candidates
        .iter()
        .copied()
        .find(|major| *major >= requested)
        .unwrap_or_else(|| *candidates.last().expect("non-empty candidates"))
}

fn url_encode(value: &str) -> String {
    value.replace(' ', "%20")
}

fn find_java(root: &Path) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "java.exe" } else { "java" };
    let mut best: Option<PathBuf> = None;
    for entry in walkdir::WalkDir::new(root).max_depth(8).follow_links(false) {
        let Ok(entry) = entry else { continue };
        // A runtime may point `bin/java` at a versioned binary. Walk does not follow the link, but
        // the link itself still names the executable.
        let is_file = entry.file_type().is_file()
            || (entry.file_type().is_symlink()
                && std::fs::metadata(entry.path()).is_ok_and(|meta| meta.is_file()));
        if is_file && entry.file_name() == exe {
            let path = entry.into_path();
            let better = best
                .as_ref()
                .map(|current| path.components().count() < current.components().count())
                .unwrap_or(true);
            if better {
                best = Some(path);
            }
        }
    }
    best
}

pub fn extract_zip(archive: &Path, dest: &Path) -> Result<()> {
    use std::io::Read as _;
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file)?;
    if zip.len() > MAX_ARCHIVE_ENTRIES {
        return Err(Error::storage(
            "Archive contains too many entries; refusing to extract it.",
        ));
    }
    let mut total_bytes = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(relative) = entry.enclosed_name() else {
            return Err(Error::storage(format!(
                "Archive entry {} escapes the extraction folder.",
                entry.name()
            )));
        };
        if !safe_relative_path(&relative) {
            return Err(Error::storage("Archive contains an unsafe path."));
        }
        let out = contained_join(dest, &relative)?;
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(mode) = entry.unix_mode() {
            // 0o120000 is a symbolic link. The JDK archives do not need links on Windows;
            // refusing them also prevents an archive from planting a link outside the folder.
            if mode & 0o170000 == 0o120000 {
                continue;
            }
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let remaining = MAX_EXTRACTED_BYTES.saturating_sub(total_bytes);
        let mut output = std::fs::File::create(&out)?;
        let copied = std::io::copy(&mut (&mut entry).take(remaining + 1), &mut output)?;
        total_bytes = total_bytes.saturating_add(copied);
        if total_bytes > MAX_EXTRACTED_BYTES {
            return Err(Error::storage(
                "Archive unpacks to more data than Syncraft allows; refusing it.",
            ));
        }
    }
    Ok(())
}

pub fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);
    let mut entries_seen = 0usize;
    let mut total_bytes = 0u64;
    for entry in tar.entries()? {
        entries_seen += 1;
        if entries_seen > MAX_ARCHIVE_ENTRIES {
            return Err(Error::storage(
                "Archive contains too many entries; refusing to extract it.",
            ));
        }
        let mut entry = entry.map_err(|e| Error::storage(format!("Invalid tar archive: {e}")))?;
        let path = entry.path()?.to_path_buf();
        if !safe_relative_path(&path) {
            return Err(Error::storage("Archive contains an unsafe path."));
        }
        let out = contained_join(dest, &path)?;
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            ensure_extraction_target(dest, &out)?;
            std::fs::create_dir_all(&out)?;
        } else if kind.is_file() {
            let size = entry.size();
            total_bytes = total_bytes.checked_add(size).ok_or_else(|| {
                Error::storage("Archive unpacks to more data than Syncraft allows; refusing it.")
            })?;
            if total_bytes > MAX_EXTRACTED_BYTES {
                return Err(Error::storage(
                    "Archive unpacks to more data than Syncraft allows; refusing it.",
                ));
            }
            ensure_extraction_target(dest, &out)?;
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            entry.unpack(&out)?;
        } else if kind.is_symlink() {
            // Temurin's Linux JRE ships the duplicated `legal/` licence files as relative
            // symbolic links. They are part of the runtime, so accept links that stay inside the
            // extraction folder, and refuse absolute or escaping targets.
            let target = entry
                .link_name()?
                .ok_or_else(|| {
                    Error::storage("The Java archive contains a symbolic link without a target.")
                })?
                .into_owned();
            create_archive_symlink(dest, &out, &target)?;
        } else {
            // Devices, FIFOs and hard links have no place in a Java runtime.
            tracing::debug!("skipping unusual tar entry {}", out.display());
        }
    }
    Ok(())
}

/// Reject an entry that would be written through a symbolic link created by an earlier entry, or
/// over a link itself. With this in place, accepting contained links cannot redirect a write
/// outside the extraction folder.
fn ensure_extraction_target(dest: &Path, out: &Path) -> Result<()> {
    let relative = out
        .strip_prefix(dest)
        .map_err(|_| Error::storage("Archive contains a path that escapes the destination."))?;
    let mut current = dest.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        current.push(component);
        if components.peek().is_none() {
            break;
        }
        if std::fs::symlink_metadata(&current)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(Error::storage(
                "The Java archive writes through a symbolic link, which Syncraft does not accept.",
            ));
        }
    }
    if std::fs::symlink_metadata(out)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(Error::storage(
            "The Java archive contains two entries for the same path, one a symbolic link.",
        ));
    }
    Ok(())
}

/// Whether `target`, read relative to the link's folder, resolves to a path inside `dest`.
/// The link itself keeps the archive's relative target so moving the staged runtime into place
/// does not break it.
fn symlink_stays_inside(dest: &Path, out: &Path, target: &Path) -> bool {
    use std::path::Component;
    if target.is_absolute() || target.as_os_str().is_empty() {
        return false;
    }
    let Some(parent) = out.parent() else {
        return false;
    };
    let mut current = parent.to_path_buf();
    for component in target.components() {
        match component {
            Component::Normal(part) => current.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !current.pop() {
                    return false;
                }
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
        if !current.starts_with(dest) {
            return false;
        }
    }
    current.starts_with(dest)
}

fn create_archive_symlink(dest: &Path, out: &Path, target: &Path) -> Result<()> {
    ensure_extraction_target(dest, out)?;
    if !symlink_stays_inside(dest, out, target) {
        return Err(Error::storage(
            "The Java archive contains a symbolic link that points outside its folder.",
        ));
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        if std::fs::symlink_metadata(out).is_ok() {
            return Err(Error::storage(
                "The Java archive contains two entries for the same path.",
            ));
        }
        std::os::unix::fs::symlink(target, out).map_err(|e| {
            Error::storage(format!(
                "Could not create the symbolic link {}: {e}",
                out.display()
            ))
        })?;
    }
    #[cfg(not(unix))]
    {
        // Windows archives are zips, which carry no links; a tar with links cannot be used there.
        let _ = (target, out);
        tracing::debug!("skipping a symbolic link in a tar archive on this platform");
    }
    Ok(())
}

pub async fn run_java_version(java: &Path) -> Result<String> {
    let output = tokio::process::Command::new(java)
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| Error::storage(format!("Could not run {}: {e}", java.display())))?;
    if !output.status.success() {
        return Err(Error::storage(format!(
            "{} could not start (exit {:?}). The Java download may be incomplete.",
            java.display(),
            output.status.code()
        )));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stderr
        .lines()
        .chain(stdout.lines())
        .find(|line| line.to_ascii_lowercase().contains("version"))
        .unwrap_or("java (version unknown)")
        .trim()
        .to_string();
    Ok(line)
}

fn java_version_sync(java: &Path) -> Result<String> {
    let output = std::process::Command::new(java)
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Error::storage(format!("Could not run {}: {e}", java.display())))?;
    if !output.status.success() {
        return Err(Error::storage(format!(
            "{} could not start.",
            java.display()
        )));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stderr
        .lines()
        .chain(stdout.lines())
        .find(|line| line.to_ascii_lowercase().contains("version"))
        .unwrap_or("java (version unknown)")
        .trim()
        .to_string();
    Ok(line)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn fallback_prefers_newer_available() {
        assert_eq!(fallback_major(16, "linux", "x64"), 17);
        assert_eq!(fallback_major(8, "mac", "aarch64"), 11);
        assert_eq!(fallback_major(8, "linux", "x64"), 8);
        assert_eq!(fallback_major(30, "linux", "x64"), 25);
    }

    #[test]
    fn zip_slip_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("evil.zip");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("../escape.txt", options).unwrap();
            zip.write_all(b"pwned").unwrap();
            zip.finish().unwrap();
        }
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        assert!(extract_zip(&archive, &out).is_err());
        assert!(!dir.path().join("escape.txt").exists());
    }

    #[test]
    fn extract_zip_writes_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("ok.zip");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("jdk/Contents/Home/bin/java", options)
                .unwrap();
            zip.write_all(b"#!/bin/sh\n").unwrap();
            zip.finish().unwrap();
        }
        let out = dir.path().join("out");
        extract_zip(&archive, &out).unwrap();
        assert!(out.join("jdk/Contents/Home/bin/java").exists());
    }

    #[test]
    fn tar_path_traversal_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("evil.tar.gz");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_path("ok").unwrap();
            {
                let bytes = header.as_mut_bytes();
                bytes[..9].copy_from_slice(b"../escape");
                bytes[9] = 0;
            }
            header.set_size(5);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append(&header, &b"pwned"[..]).unwrap();
            builder.finish().unwrap();
        }
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        assert!(extract_tar_gz(&archive, &out).is_err());
    }

    #[tokio::test]
    async fn cached_jre_works_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::paths::DataPaths::at(dir.path());
        paths.ensure().unwrap();
        let root = paths.jre(21);
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/java"), b"").unwrap();
        std::fs::write(
            root.join("syncraft-jre.json"),
            br#"{"major":21,"java_relative":"bin/java","version_line":"cached","archive":"x.tar.gz"}"#,
        )
        .unwrap();
        let manager = JreManager::new(HttpClient::new().unwrap(), paths);
        let install = manager.ensure_java(21, None).await.unwrap();
        assert_eq!(install.major, 21);
        assert!(install.java.exists());
    }

    #[cfg(unix)]
    #[test]
    fn tar_internal_symlinks_are_created() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("links.tar.gz");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_path("legal/java.base/LICENSE").unwrap();
            header.set_size(7);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append(&header, &b"licence"[..]).unwrap();
            let mut header = tar::Header::new_gnu();
            header.set_path("legal/java.xml/LICENSE").unwrap();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("../java.base/LICENSE").unwrap();
            header.set_size(0);
            header.set_mode(0o777);
            header.set_cksum();
            builder.append(&header, &[][..]).unwrap();
            builder.finish().unwrap();
        }
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        extract_tar_gz(&archive, &out).unwrap();
        let link = out.join("legal/java.xml/LICENSE");
        assert!(link.is_symlink());
        assert_eq!(std::fs::read(link).unwrap(), b"licence");
    }

    #[test]
    fn tar_symlinks_outside_the_folder_are_rejected() {
        for (name, target) in [
            ("escape.tar.gz", "../../escape"),
            ("absolute.tar.gz", "/etc/passwd"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join(name);
            {
                let file = std::fs::File::create(&archive).unwrap();
                let enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
                let mut builder = tar::Builder::new(enc);
                let mut header = tar::Header::new_gnu();
                header.set_path("link").unwrap();
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name(target).unwrap();
                header.set_size(0);
                header.set_mode(0o777);
                header.set_cksum();
                builder.append(&header, &[][..]).unwrap();
                builder.finish().unwrap();
            }
            let out = dir.path().join("out");
            std::fs::create_dir_all(&out).unwrap();
            let err = extract_tar_gz(&archive, &out).unwrap_err();
            assert!(
                err.message.contains("symbolic link"),
                "unexpected error for {target}: {err:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn tar_writes_through_a_symlink_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("through.tar.gz");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_path("link").unwrap();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name(".").unwrap();
            header.set_size(0);
            header.set_mode(0o777);
            header.set_cksum();
            builder.append(&header, &[][..]).unwrap();
            let mut header = tar::Header::new_gnu();
            header.set_path("link/escaped.txt").unwrap();
            header.set_size(5);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append(&header, &b"pwned"[..]).unwrap();
            builder.finish().unwrap();
        }
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let err = extract_tar_gz(&archive, &out).unwrap_err();
        assert!(err.message.contains("symbolic link"), "{err:?}");
        assert!(!out.join("escaped.txt").exists());
    }

    #[test]
    fn finds_the_shortest_java_binary() {
        let dir = tempfile::tempdir().unwrap();
        let exe = if cfg!(windows) { "java.exe" } else { "java" };
        let a = dir.path().join("runtime/Contents/Home/bin").join(exe);
        std::fs::create_dir_all(a.parent().unwrap()).unwrap();
        std::fs::write(&a, b"").unwrap();
        let b = dir.path().join("other/bin").join(exe);
        std::fs::create_dir_all(b.parent().unwrap()).unwrap();
        std::fs::write(&b, b"").unwrap();
        assert!(find_java(dir.path()).is_some());
    }
}
