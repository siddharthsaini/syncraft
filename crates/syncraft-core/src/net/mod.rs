//! The iroh peer-to-peer bridge for Minecraft's TCP protocol.

pub mod client;
pub mod host;
pub mod identity;
pub mod invite;

pub const ALPN: &[u8] = b"syncraft/mc/1";

#[cfg(test)]
mod bridge_tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::time::Duration;

    use iroh::endpoint::presets;
    use iroh::{Endpoint, SecretKey};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::RwLock;

    use super::ALPN;
    use super::client::{ClientBridge, TargetProvider};
    use super::host::{HostBridge, LogSink};

    async fn endpoint(key: SecretKey) -> Endpoint {
        Endpoint::builder(presets::Minimal)
            .secret_key(key)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap()
    }

    fn quiet() -> LogSink {
        Arc::new(|_| {})
    }

    async fn echo_server() -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = socket.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        if socket.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        port
    }

    async fn round_trip(port: u16, payload: &[u8]) -> std::io::Result<Vec<u8>> {
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut tcp = TcpStream::connect(("127.0.0.1", port)).await?;
            tcp.write_all(payload).await?;
            let mut out = vec![0u8; payload.len()];
            tcp.read_exact(&mut out).await?;
            Ok(out)
        })
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "bridge timed out"))?
    }

    #[tokio::test]
    async fn bridges_a_tcp_echo_end_to_end() {
        let echo_port = echo_server().await;
        let host_key = SecretKey::generate();
        let client_key = SecretKey::generate();
        let client_id = client_key.public().to_string();
        let host_ep = endpoint(host_key).await;
        let host_addr = host_ep.addr();
        let host = HostBridge::start_with_endpoint(
            host_ep,
            BTreeSet::from([client_id]),
            echo_port,
            quiet(),
            "host".into(),
        )
        .await
        .unwrap();
        let target: TargetProvider = Arc::new(move || Some(host_addr.clone()));
        let client_ep = endpoint(client_key).await;
        let bridge = ClientBridge::start_with_endpoint(client_ep, target, 0, quiet())
            .await
            .unwrap();
        let echoed = round_trip(bridge.local_port(), b"hello minecraft")
            .await
            .unwrap();
        assert_eq!(echoed, b"hello minecraft");
        bridge.stop().await;
        host.stop().await;
    }

    #[tokio::test]
    async fn rejects_a_non_member_endpoint() {
        let echo_port = echo_server().await;
        let host_key = SecretKey::generate();
        let client_key = SecretKey::generate();
        let host_ep = endpoint(host_key).await;
        let host_addr = host_ep.addr();
        // Allow a different id, not the connecting client.
        let host = HostBridge::start_with_endpoint(
            host_ep,
            BTreeSet::from([SecretKey::generate().public().to_string()]),
            echo_port,
            quiet(),
            "host".into(),
        )
        .await
        .unwrap();
        let target: TargetProvider = Arc::new(move || Some(host_addr.clone()));
        let bridge =
            ClientBridge::start_with_endpoint(endpoint(client_key).await, target, 0, quiet())
                .await
                .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            let mut tcp = TcpStream::connect(("127.0.0.1", bridge.local_port()))
                .await
                .unwrap();
            tcp.write_all(b"let me in").await.ok();
            let mut out = vec![0u8; 9];
            tcp.read_exact(&mut out).await
        })
        .await;
        assert!(
            matches!(result, Ok(Err(_)) | Err(_)),
            "non-member must not get an echo"
        );
        bridge.stop().await;
        host.stop().await;
    }

    #[tokio::test]
    async fn reconnects_after_the_host_restarts() {
        let echo_port = echo_server().await;
        let host_key = SecretKey::generate();
        let client_key = SecretKey::generate();
        let client_id = client_key.public().to_string();
        let host_ep1 = endpoint(host_key.clone()).await;
        let addr1 = host_ep1.addr();
        let host1 = HostBridge::start_with_endpoint(
            host_ep1,
            BTreeSet::from([client_id.clone()]),
            echo_port,
            quiet(),
            "host".into(),
        )
        .await
        .unwrap();
        let current = Arc::new(RwLock::new(addr1));
        let target: TargetProvider = {
            let current = current.clone();
            Arc::new(move || current.try_read().ok().map(|a| a.clone()))
        };
        let bridge =
            ClientBridge::start_with_endpoint(endpoint(client_key).await, target, 0, quiet())
                .await
                .unwrap();
        assert_eq!(
            round_trip(bridge.local_port(), b"first").await.unwrap(),
            b"first"
        );
        host1.stop().await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        let host_ep2 = endpoint(host_key).await;
        *current.write().await = host_ep2.addr();
        let host2 = HostBridge::start_with_endpoint(
            host_ep2,
            BTreeSet::from([client_id]),
            echo_port,
            quiet(),
            "host".into(),
        )
        .await
        .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            let mut last = None;
            for _ in 0..5 {
                match round_trip(bridge.local_port(), b"second").await {
                    Ok(v) => return Ok::<_, std::io::Error>(v),
                    Err(e) => last = Some(e),
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(last.unwrap_or_else(|| std::io::Error::other("no attempt")))
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result, b"second");
        bridge.stop().await;
        host2.stop().await;
    }
}
