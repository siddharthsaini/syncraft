//! Invite links over iroh.
//!
//! GitHub invitations remain the source of truth for access. This module only carries the
//! *notification* when the invitee's app cannot see the GitHub invitation yet: the host keeps a
//! small always-on iroh endpoint, and a ticket in the link lets one peer fetch one pending request.
//!
//! The ticket is a capability, not authorization: it reveals a repository name and a world name to
//! whoever holds it, but accepting still happens on GitHub, and `import_repo` verifies
//! `syncraft.toml` membership before adding anything.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::AsyncWriteExt;
use tokio::sync::RwLock;

use crate::error::{Error, Result};
use crate::models::IncomingInvite;
use crate::net::identity::DeviceIdentity;

pub const INVITE_ALPN: &[u8] = b"syncraft/invite/1";

const LINK_PREFIX: &str = "syncraft:invite/";
const LINK_PREFIX_SLASHES: &str = "syncraft://invite/";
const MAX_FRAME: usize = 64 * 1024;
const TICKET_LIFETIME_DAYS: i64 = 7;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Ticket {
    v: u8,
    peer: String,
    token: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct WireRequest {
    token: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WireReply {
    Invite { invite: IncomingInvite },
    Denied { message: String },
}

/// Build the link a host sends to the invited friend.
pub fn invite_link(peer: &str, token: &str) -> String {
    let ticket = Ticket {
        v: 1,
        peer: peer.to_string(),
        token: token.to_string(),
    };
    let json = serde_json::to_vec(&ticket).unwrap_or_default();
    format!("{LINK_PREFIX}{}", URL_SAFE_NO_PAD.encode(json))
}

/// Parse a pasted link into the host's endpoint id and its ticket token.
pub fn parse_invite_link(raw: &str) -> Result<(iroh::EndpointId, String)> {
    let trimmed = raw.trim();
    let payload = trimmed
        .strip_prefix(LINK_PREFIX)
        .or_else(|| trimmed.strip_prefix(LINK_PREFIX_SLASHES))
        .ok_or_else(|| {
            Error::invalid(
                "That is not a Syncraft invite link. It should start with syncraft:invite/.",
            )
        })?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('/'))
        .map_err(|_| Error::invalid("That invite link is incomplete or corrupted."))?;
    let ticket: Ticket = serde_json::from_slice(&bytes)
        .map_err(|_| Error::invalid("That invite link is incomplete or corrupted."))?;
    if ticket.v != 1 {
        return Err(Error::invalid(
            "That invite link was made by a newer Syncraft. Update this app.",
        ));
    }
    if ticket.token.trim().is_empty() {
        return Err(Error::invalid("That invite link is missing its ticket."));
    }
    let peer = ticket.peer.parse().map_err(|_| {
        Error::invalid("That invite link names an invalid Syncraft device. Ask for a new link.")
    })?;
    Ok((peer, ticket.token))
}

fn ticket_expired(issued: &Option<DateTime<Utc>>) -> bool {
    issued.is_some_and(|at| Utc::now() - at > chrono::Duration::days(TICKET_LIFETIME_DAYS))
}

/// The host side: an always-on endpoint that answers one ticket with one pending request.
pub struct InviteHost {
    endpoint: Endpoint,
    tickets: Arc<RwLock<HashMap<String, IncomingInvite>>>,
    task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for InviteHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InviteHost")
            .field("public_id", &self.endpoint.id().to_string())
            .finish_non_exhaustive()
    }
}

impl InviteHost {
    pub async fn start(
        identity: &DeviceIdentity,
        tickets: HashMap<String, IncomingInvite>,
    ) -> Result<Self> {
        let endpoint = Endpoint::builder(presets::N0)
            .secret_key(identity.secret_key())
            .alpns(vec![INVITE_ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| Error::network(format!("Could not start the invite endpoint: {e}")))?;
        Self::start_with_endpoint(endpoint, tickets).await
    }

    pub async fn start_with_endpoint(
        endpoint: Endpoint,
        tickets: HashMap<String, IncomingInvite>,
    ) -> Result<Self> {
        let tickets = Arc::new(RwLock::new(tickets));
        let endpoint_for_task = endpoint.clone();
        let tickets_for_task = tickets.clone();
        let task = tokio::spawn(async move {
            while let Some(incoming) = endpoint_for_task.accept().await {
                let accepting = match incoming.accept() {
                    Ok(accepting) => accepting,
                    Err(err) => {
                        tracing::debug!(error = %err, "invite endpoint rejected a connection");
                        continue;
                    }
                };
                let connection = match accepting.await {
                    Ok(connection) => connection,
                    Err(err) => {
                        tracing::debug!(error = %err, "invite handshake failed");
                        continue;
                    }
                };
                let tickets = tickets_for_task.clone();
                tokio::spawn(async move { serve(connection, tickets).await });
            }
        });
        Ok(Self {
            endpoint,
            tickets,
            task: StdMutex::new(Some(task)),
        })
    }

    pub fn endpoint_id(&self) -> String {
        self.endpoint.id().to_string()
    }

    pub async fn add(&self, token: String, invite: IncomingInvite) {
        self.tickets.write().await.insert(token, invite);
    }

    /// Drop every outstanding ticket for a repository, so removing a member cancels the link.
    pub async fn remove_repo(&self, repo_full_name: &str) {
        self.tickets
            .write()
            .await
            .retain(|_, invite| invite.repo_full_name != repo_full_name);
    }

    pub async fn snapshot(&self) -> HashMap<String, IncomingInvite> {
        self.tickets.read().await.clone()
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

impl Drop for InviteHost {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.task.lock()
            && let Some(task) = guard.take()
        {
            task.abort();
        }
    }
}

async fn serve(
    connection: iroh::endpoint::Connection,
    tickets: Arc<RwLock<HashMap<String, IncomingInvite>>>,
) {
    let Ok((mut send, mut recv)) = connection.accept_bi().await else {
        return;
    };
    let request: WireRequest = match read_frame(&mut recv).await {
        Ok(request) => request,
        Err(err) => {
            tracing::debug!(error = %err, "invite request frame was unreadable");
            return;
        }
    };
    let invite = tickets.read().await.get(&request.token).cloned();
    let reply = match invite {
        Some(invite) if !ticket_expired(&invite.received_at) => WireReply::Invite { invite },
        _ => WireReply::Denied {
            message: "This invite link is no longer valid. Ask the host to send a new one.".into(),
        },
    };
    if let Err(err) = write_frame(&mut send, &reply).await {
        tracing::debug!(error = %err, "invite reply could not be written");
    }
    let _ = send.finish();
    // Give the peer time to read the reply before the connection goes away. The client closes as
    // soon as it has the frame.
    let _ = tokio::time::timeout(Duration::from_secs(5), connection.closed()).await;
}

/// The friend side: resolve a pasted link and fetch the pending request from the host.
pub async fn fetch_invite(raw_link: &str) -> Result<IncomingInvite> {
    let (peer, token) = parse_invite_link(raw_link)?;
    let endpoint = Endpoint::builder(presets::N0)
        .secret_key(iroh::SecretKey::generate())
        .alpns(vec![INVITE_ALPN.to_vec()])
        .bind()
        .await
        .map_err(|e| Error::network(format!("Could not start the iroh endpoint: {e}")))?;
    let result = fetch_from(&endpoint, EndpointAddr::new(peer), token).await;
    endpoint.close().await;
    result
}

async fn fetch_from(
    endpoint: &Endpoint,
    addr: EndpointAddr,
    token: String,
) -> Result<IncomingInvite> {
    let connection = match tokio::time::timeout(
        Duration::from_secs(20),
        endpoint.connect(addr, INVITE_ALPN),
    )
    .await
    {
        Ok(Ok(connection)) => connection,
        Ok(Err(err)) => {
            return Err(Error::network(format!(
                "Could not reach the host over iroh: {err}."
            ))
            .with_action(
                "Ask the host to keep Syncraft open and send the link again, or use the GitHub invitation email.",
            ));
        }
        Err(_) => {
            return Err(Error::network("The host did not answer over iroh in time.")
                .with_action("Ask the host to keep Syncraft open, then try the link again."));
        }
    };
    let (mut send, mut recv) = connection
        .open_bi()
        .await
        .map_err(|e| Error::network(format!("Could not open an iroh stream: {e}")))?;
    write_frame(&mut send, &WireRequest { token }).await?;
    let reply: WireReply =
        match tokio::time::timeout(Duration::from_secs(15), read_frame(&mut recv)).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(err)) => return Err(err),
            Err(_) => {
                return Err(Error::network("The host did not send the request in time.")
                    .with_action("Try the link again while the host keeps Syncraft open."));
            }
        };
    connection.close(0u32.into(), b"done");
    match reply {
        WireReply::Invite { mut invite } => {
            invite.received_at = Some(Utc::now());
            Ok(invite)
        }
        WireReply::Denied { message } => Err(Error::not_ready(message)),
    }
}

async fn write_frame<T: Serialize>(send: &mut iroh::endpoint::SendStream, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_FRAME {
        return Err(Error::invalid("The invite message is too large."));
    }
    send.write_all(&(bytes.len() as u32).to_be_bytes())
        .await
        .map_err(|e| Error::network(format!("Could not write the invite message: {e}")))?;
    send.write_all(&bytes)
        .await
        .map_err(|e| Error::network(format!("Could not write the invite message: {e}")))?;
    send.flush()
        .await
        .map_err(|e| Error::network(format!("Could not write the invite message: {e}")))
}

async fn read_frame<T: DeserializeOwned>(recv: &mut iroh::endpoint::RecvStream) -> Result<T> {
    let mut header = [0u8; 4];
    recv.read_exact(&mut header)
        .await
        .map_err(|e| Error::network(format!("The invite message ended early: {e}")))?;
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(Error::network("The invite message had an invalid size."));
    }
    let mut bytes = vec![0u8; len];
    recv.read_exact(&mut bytes)
        .await
        .map_err(|e| Error::network(format!("The invite message ended early: {e}")))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| Error::network("The invite message was not readable."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_round_trip_through_the_ticket() {
        let id = iroh::SecretKey::generate().public().to_string();
        let link = invite_link(&id, "ticket-123");
        let (peer, token) = parse_invite_link(&link).unwrap();
        assert_eq!(peer.to_string(), id);
        assert_eq!(token, "ticket-123");
        assert!(parse_invite_link("https://example.com").is_err());
    }

    fn sample() -> IncomingInvite {
        IncomingInvite {
            repo_full_name: "alice/syncraft-friends".into(),
            world_name: "Friends".into(),
            invitee: "bob".into(),
            inviter: "alice".into(),
            html_url: "https://github.com/alice/syncraft-friends/invitations".into(),
            received_at: Some(Utc::now()),
        }
    }

    async fn endpoint(key: iroh::SecretKey) -> Endpoint {
        Endpoint::builder(presets::Minimal)
            .secret_key(key)
            .alpns(vec![INVITE_ALPN.to_vec()])
            .bind()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_ticket_delivers_its_request_over_iroh() {
        let host_key = iroh::SecretKey::generate();
        let host_ep = endpoint(host_key.clone()).await;
        let host_addr = host_ep.addr();
        let token = "ticket-abc".to_string();
        let host =
            InviteHost::start_with_endpoint(host_ep, HashMap::from([(token.clone(), sample())]))
                .await
                .unwrap();
        let client_ep = endpoint(iroh::SecretKey::generate()).await;
        let fetched = fetch_from(&client_ep, host_addr, token).await.unwrap();
        assert_eq!(fetched.repo_full_name, "alice/syncraft-friends");
        assert_eq!(fetched.inviter, "alice");
        assert!(fetched.received_at.is_some());
        client_ep.close().await;
        host.stop().await;
    }

    #[tokio::test]
    async fn an_unknown_ticket_is_denied() {
        let host_ep = endpoint(iroh::SecretKey::generate()).await;
        let host_addr = host_ep.addr();
        let host = InviteHost::start_with_endpoint(
            host_ep,
            HashMap::from([("known".to_string(), sample())]),
        )
        .await
        .unwrap();
        let client_ep = endpoint(iroh::SecretKey::generate()).await;
        let error = fetch_from(&client_ep, host_addr, "unknown".into())
            .await
            .unwrap_err();
        assert!(error.message.contains("no longer valid"));
        client_ep.close().await;
        host.stop().await;
    }
}
