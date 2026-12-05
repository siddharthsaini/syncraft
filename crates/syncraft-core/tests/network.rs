//! Clearly marked network integration tests. Run with:
//! `cargo test -p syncraft-core --test network -- --ignored --nocapture`

use syncraft_core::http::HttpClient;
use syncraft_core::jre::JreManager;
use syncraft_core::mojang::MojangClient;
use syncraft_core::paths::DataPaths;

#[tokio::test]
#[ignore = "network: downloads the official Minecraft jar and a Temurin JRE (~100 MB)"]
async fn downloads_and_verifies_a_real_version_and_jre() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    paths.ensure().unwrap();
    let http = HttpClient::new().unwrap();
    let mojang = MojangClient::new(http.clone(), paths.clone());
    let jre = JreManager::new(http, paths.clone());
    let details = mojang.version_details("1.21.4").await.unwrap();
    assert_eq!(details.id, "1.21.4");
    let (jar, details) = mojang.ensure_server_jar("1.21.4", None).await.unwrap();
    assert!(jar.exists());
    let header = std::fs::read(&jar).unwrap();
    assert_eq!(&header[..2], b"PK", "server jar should be a zip");
    assert_eq!(details.java_major, 21);
    let java = jre.ensure_java(21, None).await.unwrap();
    assert!(java.java.exists());
    assert!(
        java.version_line.to_ascii_lowercase().contains("version"),
        "{}",
        java.version_line
    );
}
