//! Measure the guest join path with the production transport.
//!
//! Two `presets::N0` endpoints, discovery by node id only (like
//! `EndpointAddr::new(host_id)` in `net::client.rs`), then a Minecraft-sized
//! bulk transfer in the host-to-guest direction.
//!
//! Two scenarios are measured:
//! - `direct`: both endpoints keep IP transports, so on one machine the LAN
//!   path wins. This is the floor for the join path.
//! - `relay-only`: the guest has no IP transports, which is what a friend
//!   behind a symmetric NAT ends up with. The relay carries the world.
//!
//! Run with: `cargo run -p syncraft-core --example join_latency`

use std::time::{Duration, Instant};

use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr};
use serde_json::{Map, Value, json};

const ALPN: &[u8] = b"syncraft/mc/1";
const BULK_BYTES: usize = 4 * 1024 * 1024;
const BULK_BUDGET: Duration = Duration::from_secs(20);
const CMD_ECHO: u8 = 1;
const CMD_BULK: u8 = 2;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "iroh=warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let mut report = Map::new();
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();

    let began = Instant::now();
    let host = Endpoint::builder(presets::N0)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await?;
    report.insert(
        "host_bind_ms".into(),
        json!(began.elapsed().as_millis() as u64),
    );
    let host_online = wait_online(&host).await;
    report.insert(
        "host_online".into(),
        json!({ "connected": host_online.connected, "elapsed_ms": host_online.elapsed_ms }),
    );
    report.insert("host_id".into(), json!(host.id().to_string()));
    spawn_accept_loop(host.clone());

    let mut scenarios = Map::new();
    for (label, clear_ip) in [("direct", false), ("relay-only", true)] {
        scenarios.insert(label.into(), json!(scenario(&host, label, clear_ip).await?));
    }
    report.insert("scenarios".into(), Value::Object(scenarios));

    finish(report, started)?;
    Ok(())
}

async fn scenario(
    host: &Endpoint,
    label: &str,
    clear_ip: bool,
) -> Result<Value, Box<dyn std::error::Error>> {
    let began = Instant::now();
    let mut builder = Endpoint::builder(presets::N0).alpns(vec![ALPN.to_vec()]);
    if clear_ip {
        builder = builder.clear_ip_transports();
    }
    let guest = builder.bind().await?;
    let bind_ms = began.elapsed().as_millis() as u64;
    let online = wait_online(&guest).await;

    let mut out = Map::new();
    out.insert("guest_bind_ms".into(), json!(bind_ms));
    out.insert("guest_online".into(), json!(online.connected));
    out.insert("guest_online_ms".into(), json!(online.elapsed_ms));

    let connect = time_connect(&guest, EndpointAddr::new(host.id()), label).await;
    out.insert("connect".into(), connect.0.clone());
    let Some(connection) = connect.1 else {
        return Ok(Value::Object(out));
    };

    tokio::time::sleep(Duration::from_millis(1000)).await;
    out.insert("paths".into(), paths(&connection));

    let mut rtts = Vec::new();
    for _ in 0..3 {
        let started = Instant::now();
        let mut stream = connection.open_bi().await?;
        stream.0.write_all(&[CMD_ECHO]).await?;
        stream.0.write_all(&[0x42; 8]).await?;
        let mut reply = [0u8; 8];
        stream.1.read_exact(&mut reply).await?;
        rtts.push(started.elapsed().as_millis() as u64);
    }
    out.insert("handshake_rtt_ms".into(), json!(rtts));

    let mut stream = connection.open_bi().await?;
    stream.0.write_all(&[CMD_BULK]).await?;
    stream
        .0
        .write_all(&(BULK_BYTES as u32).to_le_bytes())
        .await?;
    let mut buf = vec![0u8; 32 * 1024];
    let began = Instant::now();
    let mut received = 0usize;
    loop {
        if began.elapsed() > BULK_BUDGET {
            break;
        }
        match tokio::time::timeout(Duration::from_secs(5), stream.1.read(&mut buf)).await {
            Ok(Ok(Some(0))) | Ok(Ok(None)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(Some(n))) => {
                received += n;
                if received >= BULK_BYTES {
                    break;
                }
            }
        }
    }
    let elapsed = began.elapsed();
    out.insert(
        "bulk_host_to_guest".into(),
        json!({
            "requested_bytes": BULK_BYTES,
            "received_bytes": received,
            "elapsed_ms": elapsed.as_millis() as u64,
            "mb_per_second": round2(received as f64 / (1024.0 * 1024.0) / elapsed.as_secs_f64()),
        }),
    );

    let second = time_connect(&guest, EndpointAddr::new(host.id()), "warm").await;
    out.insert("connect_second".into(), second.0);

    guest.close().await;
    Ok(Value::Object(out))
}

async fn time_connect(
    endpoint: &Endpoint,
    addr: EndpointAddr,
    label: &str,
) -> (Value, Option<iroh::endpoint::Connection>) {
    let began = Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(25), endpoint.connect(addr, ALPN)).await;
    let elapsed = began.elapsed().as_millis() as u64;
    let (ok, error) = match &result {
        Ok(Ok(_)) => (true, None),
        Ok(Err(err)) => (false, Some(err.to_string())),
        Err(_) => (false, Some("timed out after 25s".to_string())),
    };
    eprintln!("{label} connect: {elapsed}ms ok={ok} error={error:?}");
    let value = json!({
        "label": label,
        "elapsed_ms": elapsed,
        "ok": ok,
        "error": error,
    });
    match result {
        Ok(Ok(connection)) => (value, Some(connection)),
        _ => (value, None),
    }
}

struct Online {
    connected: bool,
    elapsed_ms: u64,
}

async fn wait_online(endpoint: &Endpoint) -> Online {
    let began = Instant::now();
    let connected = tokio::time::timeout(Duration::from_secs(20), endpoint.online())
        .await
        .is_ok();
    Online {
        connected,
        elapsed_ms: began.elapsed().as_millis() as u64,
    }
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn spawn_accept_loop(endpoint: Endpoint) {
    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let Ok(connecting) = incoming.accept() else {
                continue;
            };
            tokio::spawn(async move {
                let Ok(connection) = connecting.await else {
                    return;
                };
                loop {
                    let Ok((mut send, mut recv)) = connection.accept_bi().await else {
                        break;
                    };
                    tokio::spawn(async move {
                        let mut command = [0u8; 1];
                        if recv.read_exact(&mut command).await.is_err() {
                            return;
                        }
                        match command[0] {
                            CMD_ECHO => {
                                let mut payload = vec![0u8; 8];
                                if recv.read_exact(&mut payload).await.is_ok() {
                                    let _ = send.write_all(&payload).await;
                                }
                            }
                            CMD_BULK => {
                                let mut length = [0u8; 4];
                                if recv.read_exact(&mut length).await.is_ok() {
                                    let total = u32::from_le_bytes(length) as usize;
                                    let chunk = vec![0x11u8; 32 * 1024];
                                    let mut sent = 0usize;
                                    while sent < total {
                                        let n = (total - sent).min(chunk.len());
                                        if send.write_all(&chunk[..n]).await.is_err() {
                                            break;
                                        }
                                        sent += n;
                                    }
                                }
                            }
                            _ => {}
                        }
                        let _ = send.finish();
                    });
                }
            });
        }
    });
}

fn paths(connection: &iroh::endpoint::Connection) -> Value {
    json!(
        connection
            .paths()
            .iter()
            .map(|path| json!({
                "relay": path.is_relay(),
                "selected": path.is_selected(),
                "remote": path.remote_addr().to_string(),
            }))
            .collect::<Vec<_>>()
    )
}

fn finish(report: Map<String, Value>, started: u64) -> Result<(), Box<dyn std::error::Error>> {
    let mut artifact = report.clone();
    artifact.insert("sampled_at_unix".into(), json!(started));
    let value = Value::Object(artifact);
    let path = std::path::Path::new("target/test-artifacts/join-path-latency.json");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(&value)?)?;
    println!("{}", serde_json::to_string_pretty(&Value::Object(report))?);
    println!("\nartifact: {}", path.display());
    Ok(())
}
