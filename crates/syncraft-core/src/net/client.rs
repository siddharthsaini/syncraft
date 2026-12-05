//! Listen on localhost and bridge each Minecraft TCP connection to the host over iroh.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::RwLock;

use crate::error::{Error, Result};
use crate::net::{ALPN, identity::DeviceIdentity};

pub type TargetProvider = Arc<dyn Fn() -> Option<EndpointAddr> + Send + Sync>;
pub type LogSink = Arc<dyn Fn(String) + Send + Sync>;

pub struct ClientBridge {
    endpoint: Endpoint,
    local_port: u16,
    task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
    target: TargetProvider,
    status: Arc<RwLock<Option<String>>>,
}

impl std::fmt::Debug for ClientBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientBridge")
            .field("local_port", &self.local_port)
            .finish_non_exhaustive()
    }
}

impl ClientBridge {
    pub async fn start(
        identity: &DeviceIdentity,
        target_id: &str,
        preferred_port: u16,
        log: LogSink,
    ) -> Result<Self> {
        let endpoint_id = target_id.parse().map_err(|_| {
            Error::invalid("The host's iroh id in host.lock.json is not valid. Ask the host to stop and start hosting again.")
        })?;
        let target = Arc::new(RwLock::new(EndpointAddr::new(endpoint_id)));
        let provider: TargetProvider = {
            let target = target.clone();
            Arc::new(move || target.try_read().ok().map(|addr| addr.clone()))
        };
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
            log("iroh could not reach a relay yet; this may take another try.".into());
        }
        Self::start_with_endpoint(endpoint, provider, preferred_port, log).await
    }

    pub async fn start_with_endpoint(
        endpoint: Endpoint,
        target: TargetProvider,
        preferred_port: u16,
        log: LogSink,
    ) -> Result<Self> {
        let listener = bind_with_fallback(preferred_port).await?;
        let local_port = listener.local_addr()?.port();
        let endpoint_for_task = endpoint.clone();
        let target_for_task = target.clone();
        let status = Arc::new(RwLock::new(None));
        let status_for_task = status.clone();
        let task = tokio::spawn(async move {
            loop {
                let (tcp, _peer) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(err) => {
                        log(format!("local bridge listener stopped: {err}"));
                        break;
                    }
                };
                let endpoint = endpoint_for_task.clone();
                let target = target_for_task.clone();
                let log = log.clone();
                let status = status_for_task.clone();
                tokio::spawn(async move {
                    let Some(addr) = target() else {
                        let message = "The host's address is not available yet.".to_string();
                        *status.write().await = Some(message.clone());
                        log(message);
                        return;
                    };
                    let connection = match tokio::time::timeout(
                        Duration::from_secs(20),
                        endpoint.connect(addr, ALPN),
                    )
                    .await
                    {
                        Ok(Ok(connection)) => connection,
                        Ok(Err(err)) => {
                            let message = format!(
                                "Could not reach the host over iroh: {err}. Is the host still online?"
                            );
                            *status.write().await = Some(message.clone());
                            log(message);
                            return;
                        }
                        Err(_) => {
                            let message = "Timed out reaching the host over iroh.".to_string();
                            *status.write().await = Some(message.clone());
                            log(message);
                            return;
                        }
                    };
                    *status.write().await = None;
                    let (send, recv) = match connection.open_bi().await {
                        Ok(streams) => streams,
                        Err(err) => {
                            log(format!("Could not open an iroh stream: {err}"));
                            return;
                        }
                    };
                    bridge_stream(send, recv, tcp).await;
                });
            }
        });
        Ok(Self {
            endpoint,
            local_port,
            task: StdMutex::new(Some(task)),
            target,
            status,
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn address(&self) -> String {
        format!("localhost:{}", self.local_port)
    }

    pub async fn last_error(&self) -> Option<String> {
        self.status.read().await.clone()
    }

    pub fn target_provider(&self) -> TargetProvider {
        self.target.clone()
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

impl Drop for ClientBridge {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.task.lock()
            && let Some(task) = guard.take()
        {
            task.abort();
        }
    }
}

pub async fn bind_with_fallback(preferred: u16) -> Result<TcpListener> {
    let preferred = if preferred == 0 { 0 } else { preferred };
    if preferred == 0 {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| Error::network(format!("Could not open a local bridge port: {e}")));
    }
    for offset in 0..50u16 {
        let Some(port) = preferred.checked_add(offset) else {
            break;
        };
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        match TcpListener::bind(addr).await {
            Ok(listener) => return Ok(listener),
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(err) => {
                return Err(Error::network(format!("Could not listen on {addr}: {err}")));
            }
        }
    }
    Err(Error::network(format!(
        "No free local port found from {preferred} to {}.",
        preferred.saturating_add(49)
    )))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bind_falls_back_from_an_occupied_port() {
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = occupied.local_addr().unwrap().port();
        let listener = bind_with_fallback(port).await.unwrap();
        assert_ne!(listener.local_addr().unwrap().port(), port);
    }
}
