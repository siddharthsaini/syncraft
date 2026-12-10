#![cfg(unix)]

//! End-to-end coverage for the Java runtime archive extraction that hosting performs on Linux.
//!
//! Temurin's Linux JRE archives duplicate the `legal/` licence files as *relative symbolic links*
//! (145 of them in 21.0.13). The installer used to reject every link, so hosting on Linux failed
//! right after the download finished.
//!
//! Failure modes this test exists to catch:
//! - A runtime archive with internal links is refused (the reported bug).
//! - The links are dropped, so licence files and any linked binaries are missing.
//! - A link with an absolute or escaping target is accepted (a symlink-chain escape).
//! - A later archive entry is written through a link planted by an earlier one.
//! - Extraction into a staging folder and the rename into the final folder break the links.

use std::path::Path;

use syncraft_core::jre::{JavaInstall, extract_tar_gz};

fn add_file(
    builder: &mut tar::Builder<flate2::write::GzEncoder<std::fs::File>>,
    path: &str,
    body: &[u8],
    mode: u32,
) {
    let mut header = tar::Header::new_gnu();
    header.set_path(path).unwrap();
    header.set_size(body.len() as u64);
    header.set_mode(mode);
    header.set_cksum();
    builder.append(&header, body).unwrap();
}

fn add_symlink(
    builder: &mut tar::Builder<flate2::write::GzEncoder<std::fs::File>>,
    path: &str,
    target: &str,
) {
    let mut header = tar::Header::new_gnu();
    header.set_path(path).unwrap();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_link_name(target).unwrap();
    header.set_size(0);
    header.set_mode(0o777);
    header.set_cksum();
    builder.append(&header, &[][..]).unwrap();
}

/// A miniature Temurin layout: the real archive's `legal/` links plus a runnable `bin/java`.
fn temurin_like_archive(root: &Path) -> std::path::PathBuf {
    let archive = root.join("OpenJDK21U-jre_x64_linux_hotspot.tar.gz");
    let file = std::fs::File::create(&archive).unwrap();
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    let base = "jdk-21.0.13.1+2-jre";
    add_file(
        &mut builder,
        &format!("{base}/bin/java"),
        b"#!/bin/sh\necho 'openjdk version \"21.0.13\" 2025-11-18' >&2\n",
        0o755,
    );
    add_file(
        &mut builder,
        &format!("{base}/lib/server/libjvm.so"),
        b"shared object",
        0o755,
    );
    add_file(
        &mut builder,
        &format!("{base}/legal/java.base/LICENSE"),
        b"GPLv2 + Classpath",
        0o644,
    );
    // The same relative target style the Temurin archive uses between legal subdirectories.
    add_symlink(
        &mut builder,
        &format!("{base}/legal/java.xml/LICENSE"),
        "../java.base/LICENSE",
    );
    add_symlink(
        &mut builder,
        &format!("{base}/lib/libjvm.so"),
        "server/libjvm.so",
    );
    builder.finish().unwrap();
    drop(builder);
    archive
}

#[test]
fn extracts_a_temurin_style_archive_with_internal_links() {
    let dir = tempfile::tempdir().unwrap();
    let archive = temurin_like_archive(dir.path());
    // The installer extracts into a staging folder and renames it into place afterwards; links must
    // stay relative to survive that move.
    let stage = dir.path().join(".stage-test");
    let runtime = stage.join("runtime");
    std::fs::create_dir_all(&runtime).unwrap();
    extract_tar_gz(&archive, &runtime).unwrap();

    let final_dir = dir.path().join("21");
    std::fs::rename(&stage, &final_dir).unwrap();

    let base = final_dir.join("runtime/jdk-21.0.13.1+2-jre");
    assert_eq!(
        std::fs::read(base.join("legal/java.xml/LICENSE")).unwrap(),
        b"GPLv2 + Classpath",
        "the legal link must resolve after the staging rename"
    );
    assert_eq!(
        std::fs::read(base.join("lib/libjvm.so")).unwrap(),
        b"shared object",
        "the library link must resolve after the staging rename"
    );
    assert!(
        std::fs::symlink_metadata(base.join("lib/libjvm.so"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    // Discovery must find and actually run the runtime.
    let install = JavaInstall::from_dir(&final_dir.join("runtime"), 21).unwrap();
    assert!(install.java.ends_with("bin/java"));
    assert!(
        install.version_line.contains("21.0.13"),
        "{}",
        install.version_line
    );

    let links: Vec<String> = walkdir::WalkDir::new(&final_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_symlink())
        .map(|entry| {
            format!(
                "{} -> {}",
                entry
                    .path()
                    .strip_prefix(&final_dir)
                    .unwrap_or(entry.path())
                    .display(),
                std::fs::read_link(entry.path()).unwrap().display()
            )
        })
        .collect();
    let artifact_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
    std::fs::create_dir_all(&artifact_dir).unwrap();
    let artifact = artifact_dir.join("jre-archive.json");
    let report = serde_json::json!({
        "scenario": "extract a Temurin-style JRE archive, rename the staging folder, run java",
        "links": links,
        "java_version_line": install.version_line,
        "java_relative": install
            .java
            .strip_prefix(&final_dir)
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
    });
    std::fs::write(&artifact, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!("jre_archive_e2e passed; artifact: {}", artifact.display());
}

#[test]
fn rejects_links_that_leave_the_extraction_folder() {
    for target in ["../../../etc/passwd", "/etc/passwd"] {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("escape.tar.gz");
        let file = std::fs::File::create(&archive).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        add_symlink(&mut builder, "jdk/legal/escape", target);
        builder.finish().unwrap();
        drop(builder);

        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let err = extract_tar_gz(&archive, &out).unwrap_err();
        assert!(
            err.message.contains("symbolic link"),
            "unexpected error for {target}: {err:?}"
        );
    }
}

#[test]
fn rejects_writes_through_a_planted_link() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("through.tar.gz");
    let file = std::fs::File::create(&archive).unwrap();
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    add_symlink(&mut builder, "jdk/legal", ".");
    add_file(&mut builder, "jdk/legal/escaped.txt", b"pwned", 0o644);
    builder.finish().unwrap();
    drop(builder);

    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let err = extract_tar_gz(&archive, &out).unwrap_err();
    assert!(err.message.contains("symbolic link"), "{err:?}");
    assert!(!out.join("jdk/escaped.txt").exists());
}

/// Repeatable check against the real Adoptium archive. Download any Temurin JRE `.tar.gz`, then:
///
/// ```text
/// SYNCRAFT_TEMURIN_ARCHIVE=/path/to/OpenJDK21U-jre_x64_linux_hotspot_*.tar.gz \
///   cargo test -p syncraft-core --test jre_archive -- --ignored
/// ```
///
/// Only extraction is checked here: the archive is for the host's platform, which may differ from
/// the machine running the test.
#[test]
#[ignore]
fn extracts_a_real_temurin_archive() {
    let Ok(archive) = std::env::var("SYNCRAFT_TEMURIN_ARCHIVE") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("runtime");
    std::fs::create_dir_all(&out).unwrap();
    extract_tar_gz(Path::new(&archive), &out).unwrap();

    let mut links = 0usize;
    for entry in walkdir::WalkDir::new(&out).follow_links(false) {
        let entry = entry.unwrap();
        if !entry.file_type().is_symlink() {
            continue;
        }
        links += 1;
        let target = std::fs::read_link(entry.path()).unwrap();
        assert!(
            target.is_relative(),
            "{} points outside the runtime: {}",
            entry.path().display(),
            target.display()
        );
        assert!(
            entry
                .path()
                .canonicalize()
                .unwrap()
                .starts_with(out.canonicalize().unwrap()),
            "{} escapes the runtime",
            entry.path().display()
        );
    }
    assert!(links > 0, "expected Temurin's legal links: {}", archive);

    let artifact_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-artifacts");
    std::fs::create_dir_all(&artifact_dir).unwrap();
    let artifact = artifact_dir.join("temurin-archive.json");
    let report = serde_json::json!({
        "scenario": "extract the real Adoptium Temurin JRE archive",
        "archive": archive,
        "symlinks_extracted": links,
        "all_links_stay_inside": true,
    });
    std::fs::write(&artifact, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!(
        "temurin_archive_e2e passed; artifact: {}",
        artifact.display()
    );
}
