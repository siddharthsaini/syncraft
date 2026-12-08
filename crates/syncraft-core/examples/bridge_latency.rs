//! End-to-end timing of the real Syncraft bridge over the public iroh relay.
//!
//! This uses the production `HostBridge` and `ClientBridge` (not a
//! reimplementation), points the guest bridge at the host by node id only, and
//! drives a Minecraft-sized bulk transfer through the guest's localhost
//! listener. The guest endpoint has no IP transports, so the transfer takes the
//! relay path that a symmetric NAT forces.
//!
//! Run with: `cargo run -p syncraft-core --example bridge_latency`

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, SecretKey};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use syncraft_core::net::ALPN;
use syncraft_core::net::client::{ClientBridge, TargetProvider};
use syncraft_core::net::host::HostBridge;

const BULK_BYTES: usize = 4 * 1024 * 1024;
const BULK_BUDGET: Duration = Duration::from_secs(25);

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut report = Map::new();

    // Stand-in for the vanilla server: stream BULK_BYTES to every connection.
    let server_port = bulk_server().await?;
    report.insert("server_port".into(), json!(server_port));

    let host_begin = Instant::now();
    let host_ep = Endpoint::builder(presets::N0)
        .secret_key(SecretKey::generate())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await?;
    let host_online = tokio::time::timeout(Duration::from_secs(25), host_ep.online())
        .await
        .is_ok();
    report.insert(
        "host_bind_ms".into(),
        json!(host_begin.elapsed().as_millis() as u64),
    );
    report.insert("host_online".into(), json!(host_online));

    let guest_key = SecretKey::generate();
    let guest_id = guest_key.public().to_string();
    let host_id = host_ep.id();

    let allowed: BTreeSet<String> = [guest_id.clone()].into_iter().collect();
    let quiet: Arc<dyn Fn(String) + Send + Sync> =
        Arc::new(|line: String| eprintln!("[bridge] {line}"));
    let host = HostBridge::start_with_endpoint(
        host_ep.clone(),
        allowed,
        server_port,
        quiet.clone(),
        host_id.to_string(),
    )
    .await?;

    let guest_begin = Instant::now();
    let guest_ep = Endpoint::builder(presets::N0)
        .secret_key(guest_key)
        .alpns(vec![ALPN.to_vec()])
        .clear_ip_transports()
        .bind()
        .await?;
    let guest_online = tokio::time::timeout(Duration::from_secs(25), guest_ep.online())
        .await
        .is_ok();
    report.insert(
        "guest_bind_ms".into(),
        json!(guest_begin.elapsed().as_millis() as u64),
    );
    report.insert("guest_online".into(), json!(guest_online));

    let target: TargetProvider = {
        let addr = EndpointAddr::new(host_id);
        Arc::new(move || Some(addr.clone()))
    };
    let bridge_start = Instant::now();
    let bridge = ClientBridge::start_with_endpoint(guest_ep, target, 0, quiet).await?;
    report.insert(
        "bridge_listener_ready_ms".into(),
        json!(bridge_start.elapsed().as_millis() as u64),
    );
    report.insert("local_port".into(), json!(bridge.local_port()));

    // First TCP connection: Minecraft's status ping.
    let first = join_round(bridge.local_port(), 64 * 1024).await?;
    report.insert("first_tcp_connection".into(), first);

    // Second TCP connection: Minecraft's login and terrain transfer.
    let second = join_round(bridge.local_port(), BULK_BYTES).await?;
    report.insert("second_tcp_connection".into(), second);
    report.insert("bridge_last_error".into(), json!(bridge.last_error().await));

    bridge.stop().await;
    host.stop().await;

    let value = Value::Object(report.clone());
    let path = std::path::Path::new("target/test-artifacts/bridge-latency.json");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut artifact = report;
    artifact.insert(
        "sampled_at_unix".into(),
        json!(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs()
        ),
    );
    std::fs::write(
        path,
        serde_json::to_string_pretty(&Value::Object(artifact))?,
    )?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    println!("\nartifact: {}", path.display());
    Ok(())
}

async fn join_round(port: u16, expected: usize) -> Result<Value, Box<dyn std::error::Error>> {
    let began = Instant::now();
    let mut tcp = TcpStream::connect(("127.0.0.1", port)).await?;
    let connected = began.elapsed().as_millis() as u64;

    // Minecraft sends its handshake packet before it reads anything; QUIC
    // bi-streams stay lazy until bytes arrive, so send a stand-in first.
    tcp.write_all(&[0x42u8; 64]).await?;

    let mut buf = vec![0u8; 32 * 1024];
    let first_byte_begin = Instant::now();
    let first = tokio::time::timeout(Duration::from_secs(30), tcp.read(&mut buf)).await;
    let first_byte = match first {
        Ok(Ok(n)) if n > 0 => Some(first_byte_begin.elapsed().as_millis() as u64),
        _ => None,
    };

    let mut received = match &first {
        Ok(Ok(n)) => *n,
        _ => 0,
    };
    let bulk_begin = Instant::now();
    while received < expected && bulk_begin.elapsed() < BULK_BUDGET {
        match tokio::time::timeout(Duration::from_secs(5), tcp.read(&mut buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(n)) => received += n,
        }
    }
    let bulk = bulk_begin.elapsed();
    Ok(json!({
        "tcp_connect_ms": connected,
        "time_to_first_byte_ms": first_byte,
        "received_bytes": received,
        "expected_bytes": expected,
        "bulk_elapsed_ms": bulk.as_millis() as u64,
        "mb_per_second": round2(received as f64 / (1024.0 * 1024.0) / bulk.as_secs_f64()),
    }))
}

async fn bulk_server() -> Result<u16, Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let chunk = vec![0x11u8; 32 * 1024];
                let mut sent = 0usize;
                while sent < BULK_BYTES {
                    let n = (BULK_BYTES - sent).min(chunk.len());
                    if socket.write_all(&chunk[..n]).await.is_err() {
                        return;
                    }
                    sent += n;
                }
                let _ = socket.shutdown().await;
            });
        }
    });
    Ok(port)
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
