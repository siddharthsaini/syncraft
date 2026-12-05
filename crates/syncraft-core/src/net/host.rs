//! Accept iroh connections from members and bridge each QUIC stream to the local Minecraft port.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use iroh::Endpoint;
use iroh::endpoint::{Connection, presets};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::RwLock;

use crate::error::{Error, Result};
use crate::net::{ALPN, identity::DeviceIdentity};

pub type LogSink = Arc<dyn Fn(String) + Send + Sync>;

pub struct HostBridge {
    endpoint: Endpoint,
    allowed: Arc<RwLock<BTreeSet<String>>>,
    task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
    local_port: u16,
    public_id: String,
}

impl std::fmt::Debug for HostBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostBridge")
            .field("local_port", &self.local_port)
            .field("public_id", &self.public_id)
            .finish_non_exhaustive()
    }
}

impl HostBridge {
    /// Start the production bridge. It waits briefly for a relay so the address gets published,
    /// but a local-only network still works.
    pub async fn start(
        identity: &DeviceIdentity,
        allowed: BTreeSet<String>,
        server_port: u16,
        log: LogSink,
    ) -> Result<Self> {
        let endpoint = Endpoint::builder(presets::N0)
            .secret_key(identity.secret_key())
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| Error::network(format!("Could not start the iroh endpoint: {e}")))?;
        if tokio::time::timeout(Duration::from_secs(12), endpoint.online())
            .await
            .is_err()
        {
            log("iroh could not reach a relay yet; friends outside your local network may not connect.".into());
        }
        let public_id = endpoint.id().to_string();
        Self::start_with_endpoint(endpoint, allowed, server_port, log, public_id).await
    }

    /// Start with an endpoint supplied by a test or a custom transport.
    pub async fn start_with_endpoint(
        endpoint: Endpoint,
        allowed: BTreeSet<String>,
        server_port: u16,
        log: LogSink,
        public_id: String,
    ) -> Result<Self> {
        if server_port == 0 {
            return Err(Error::invalid(
                "The local Minecraft server port is not set.",
            ));
        }
        let endpoint_for_task = endpoint.clone();
        let allowed = Arc::new(RwLock::new(allowed));
        let allowed_for_task = allowed.clone();
        let log_for_task = log.clone();
        let task = tokio::spawn(async move {
            while let Some(incoming) = endpoint_for_task.accept().await {
                let accepting = match incoming.accept() {
                    Ok(accepting) => accepting,
                    Err(err) => {
                        log_for_task(format!(
                            "iroh rejected a malformed incoming connection: {err}"
                        ));
                        continue;
                    }
                };
                let connection = match accepting.await {
                    Ok(connection) => connection,
                    Err(err) => {
                        log_for_task(format!("iroh handshake failed: {err}"));
                        continue;
                    }
                };
                let allowed = allowed_for_task.clone();
                let log = log_for_task.clone();
                tokio::spawn(async move {
                    handle_connection(connection, server_port, allowed, log).await;
                });
            }
        });
        Ok(Self {
            endpoint,
            allowed,
            task: StdMutex::new(Some(task)),
            local_port: server_port,
            public_id,
        })
    }

    pub fn public_id(&self) -> &str {
        &self.public_id
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub async fn set_allowed(&self, allowed: BTreeSet<String>) {
        *self.allowed.write().await = allowed;
    }

    pub async fn stop(&self) {
        self.endpoint.close().await;
        if let Ok(mut guard) = self.task.lock()
            && let Some(task) = guard.take()
        {
            task.abort();
        }
    }
}

impl Drop for HostBridge {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.task.lock()
            && let Some(task) = guard.take()
        {
            task.abort();
        }
    }
}

async fn handle_connection(
    connection: Connection,
    server_port: u16,
    allowed: Arc<RwLock<BTreeSet<String>>>,
    log: LogSink,
) {
    let remote_id = connection.remote_id().to_string();
    {
        let permitted = allowed.read().await.contains(&remote_id);
        if !permitted {
            log(format!(
                "Refused iroh connection from {remote_id}: not a member."
            ));
            connection.close(1u32.into(), b"not a member");
            return;
        }
    }
    log(format!("iroh member connected: {remote_id}"));
    loop {
        match connection.accept_bi().await {
            Ok((send, recv)) => {
                let log = log.clone();
                tokio::spawn(async move {
                    match TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], server_port))).await
                    {
                        Ok(tcp) => bridge_stream(send, recv, tcp).await,
                        Err(err) => log(format!(
                            "Could not connect an iroh stream to Minecraft on port {server_port}: {err}"
                        )),
                    }
                });
            }
            Err(err) => {
                tracing::debug!("iroh connection from {remote_id} ended: {err}");
                break;
            }
        }
    }
}

async fn bridge_stream(
    mut send: iroh::endpoint::SendStream,
    mut recv: iroh::endpoint::RecvStream,
    tcp: TcpStream,
) {
    let (mut tcp_reader, mut tcp_writer) = tcp.into_split();
    let quic_to_tcp = tokio::spawn(async move {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match recv.read(&mut buf).await {
                Ok(Some(0)) | Ok(None) => {
                    let _ = tcp_writer.shutdown().await;
                    return true;
                }
                Ok(Some(n)) => {
                    if tcp_writer.write_all(&buf[..n]).await.is_err() {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
    });
    let tcp_to_quic = tokio::spawn(async move {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match tcp_reader.read(&mut buf).await {
                Ok(0) => {
                    let _ = send.finish();
                    return true;
                }
                Ok(n) => {
                    if send.write_all(&buf[..n]).await.is_err() {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
    });
    drive_pair(quic_to_tcp, tcp_to_quic).await;
}

async fn drive_pair(a: tokio::task::JoinHandle<bool>, b: tokio::task::JoinHandle<bool>) {
    let mut a = Some(a);
    let mut b = Some(b);
    while a.is_some() || b.is_some() {
        tokio::select! {
            result = async { a.as_mut().expect("checked").await }, if a.is_some() => {
                a = None;
                if !matches!(result, Ok(true)) {
                    if let Some(other) = b.take() { other.abort(); }
                    return;
                }
            }
            result = async { b.as_mut().expect("checked").await }, if b.is_some() => {
                b = None;
                if !matches!(result, Ok(true)) {
                    if let Some(other) = a.take() { other.abort(); }
                    return;
                }
            }
        }
    }
}
