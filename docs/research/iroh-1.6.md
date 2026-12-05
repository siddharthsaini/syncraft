# iroh 1.6.0 API notes (Syncraft M6)

Source read: `.cargo-home/registry/src/index.crates.io-1949cf8c6b5b557f/iroh-1.6.0`
(plus `iroh-base-1.6.0`, `noq-1.6.0`, `noq-proto-1.6.0`).
Paths below are relative to those crate roots.

The API calls in the snippets below were compile-checked against the real crates in a
scratch crate at `/tmp/iroh-check` (not in this workspace). Snippets elide surrounding
context, imports, and some error conversions:

```text
cargo check                                    # default iroh features
cargo check --features offline-test            # iroh/test-utils + iroh/unstable-custom-transports
cargo run --bin smoke                          # two endpoints, loopback, no relays
cargo run --features offline-test --bin smoke_offline
cargo run --features offline-test --bin smoke_offline_id
```

All passed. `smoke` and both offline smokes actually exchanged data; outputs at the end.

---

## 1. Persistent Endpoint identity (`SecretKey` → `EndpointId`)

`EndpointId` is a type alias of `PublicKey` (`iroh-base/src/key.rs:70`). The public id is
the Ed25519 public key. `SecretKey` is `Clone`, zeroizes on drop, and has **no `Display`**;
serialize the 32 raw bytes yourself.

| Operation | Exact API |
|---|---|
| generate | `SecretKey::generate() -> SecretKey` (`iroh-base/src/key.rs:318`) |
| serialize | `SecretKey::to_bytes() -> [u8; 32]` (`:332`) |
| reload | `SecretKey::from_bytes(&[u8; 32]) -> SecretKey` (infallible, `:337`) |
| reload from 64-char hex string | `SecretKey::from_str(&s)` (`FromStr`, `:267`; accepts hex or base32) |
| public id | `SecretKey::public() -> PublicKey` (`:299`) |
| id string | `EndpointId: Display` → lowercase hex, 64 chars (`PublicKey` `Display`, `:223`) |
| parse id string | `EndpointId: FromStr` → hex or base32 (`:244`) |
| live key from endpoint | `Endpoint::secret_key(&self) -> &SecretKey` (`src/endpoint.rs:1219`) |

Compile-checked pattern (hex is a good on-disk/keyring format; `hex` crate is already in
the workspace):

```rust
use iroh::{EndpointId, SecretKey};

let secret = SecretKey::generate();
let stored: String = hex::encode(secret.to_bytes()); // 64 chars

let bytes: [u8; 32] = hex::decode(&stored)?.try_into()
    .map_err(|_| anyhow::anyhow!("secret key must be 32 bytes"))?;
let reloaded = SecretKey::from_bytes(&bytes);
// or: let reloaded: SecretKey = stored.parse()?;

let id: EndpointId = reloaded.public();
let id_string: String = id.to_string();          // hex
let parsed: EndpointId = id_string.parse()?;
assert_eq!(id, parsed);
```

`SecretKey` also implements serde (`Serialize` delegates to `ed25519_dalek::SigningKey`,
which serializes raw bytes, not a hex string). Prefer `to_bytes` + hex over a serde
format, so the stored format does not depend on a transitive crate's serde choice.

Key must stay stable across restarts. If it is regenerated, the EndpointId changes and
peers' stored addresses stop working. iroh 1.6.0 provides **no key-file/keystore API**;
Syncraft must store/load it (keyring is already a workspace dependency).

`EndpointId::to_z32()` / `from_z32()` exist (`iroh-base/src/key.rs:164,169`) but are for
DNS/pkarr labels. Use `Display`/`FromStr` (hex) for app-level ids.

---

## 2. Building the Endpoint with ALPN and default relays

`builder(preset)` and `bind(preset)` (`src/endpoint.rs:992,997`):

```rust
pub fn builder(preset: impl Preset) -> Builder;
pub async fn bind(preset: impl Preset) -> Result<Self, BindError>; // = builder(preset).bind()
```

`Endpoint::bind(presets::N0)` is exactly `Endpoint::builder(presets::N0).bind()`.
But `Endpoint::bind` cannot set an ALPN, and an endpoint with **zero ALPNs cannot accept
application connections**. For a server/acceptor use the builder:

```rust
use iroh::{Endpoint, SecretKey, endpoint::presets};

const ALPN: &[u8] = b"syncraft/mc/1";

let endpoint = Endpoint::builder(presets::N0)
    .secret_key(secret)                 // optional; without it a random key is generated
    .alpns(vec![ALPN.to_vec()])         // required on the accepting side
    .bind()                             // presets::N0 already selects default relays
    .await?;
```

What `presets::N0` does (`src/endpoint/presets.rs`):
- installs the rustls crypto provider (needs one of the `tls-ring` / `tls-aws-lc-rs`
  features; iroh 1.6.0's defaults include `tls-ring`, and the workspace uses defaults);
- adds `PkarrPublisher::n0_dns()`, `PkarrResolver::n0_dns()`, and (non-wasm)
  `DnsAddressLookup::n0_dns()`, i.e. publishing/resolving via `iroh.link`;
- sets `relay_mode(default_relay_mode())`, which is `RelayMode::Default` unless
  `IROH_FORCE_STAGING_RELAYS` is set (`src/endpoint.rs:2107`).

`RelayMode::Default` uses four n0 relays (`src/defaults.rs:23`):
`use1-1`, `usw1-1`, `euc1-1`, `aps1-1` `.relay.n0.iroh.link`. You do not need to add
`.relay_mode(RelayMode::Default)`; the preset does it.

Variants:
- `presets::Minimal` — only the crypto provider. IP sockets (0.0.0.0/[::]), **no relay,
  no address lookup** (`Builder::empty` defaults, `src/endpoint.rs:194`). Best for tests.
- `presets::N0DisableRelay` — `N0` plus `RelayMode::Disabled`. It still enables DNS/pkarr
  publishing and resolving, so it is **not** an offline preset.
- `presets::Empty` — nothing; `.bind()` fails (`InvalidCryptoProvider`) unless you call
  `.crypto_provider(...)`.

ALPNs are an ordered list; first match wins. The server's ALPN list is part of its TLS
config. If the endpoint was bound without ALPNs, `endpoint.set_alpns(vec![...])` can
replace the list before accepting (`src/endpoint.rs:1012`).

Useful getters: `endpoint.id() -> EndpointId` (`:1227`),
`endpoint.secret_key() -> &SecretKey` (`:1219`), `endpoint.addr() -> EndpointAddr`
(`:1243`), `endpoint.bound_sockets() -> Vec<SocketAddr>` (`:1496`). `Endpoint` is
`Clone` (cheap `Arc` clone), so it can be shared with accept/proxy tasks.

`relay_mode(RelayMode::Disabled)` for LAN/direct-only; `RelayMode::Custom(RelayMap)` for
your own relay. `endpoint.online().await` waits for a home relay and **pends forever when
no relays are configured** (`src/endpoint.rs:1360`); do not call it in
`RelayMode::Disabled` tests.

---

## 3. Accepting, inspecting, and rejecting incoming connections

Types (`src/endpoint/connection.rs`):
- `Endpoint::accept(&self) -> Accept<'_>`; `Accept: Future<Output = Option<Incoming>>`.
  It yields `None` only when the endpoint is closed (`:99,106`).
- `Incoming` (`:133`):
  - `incoming.await` → `Result<Connection, ConnectingError>` (`IntoFuture`, `:232`);
  - `incoming.accept() -> Result<Accepting, ConnectionError>` (`:148`), then
    `accepting.await -> Result<Connection, ConnectingError>` (`:671`);
  - `incoming.refuse()` (`:175`) rejects before the handshake (sends CONNECTION_CLOSE);
  - `incoming.ignore()` (`:192`) silently drops it;
  - `remote_addr()`, `remote_addr_validated()`, `local_addr()`.
- `Connection::remote_id(&self) -> EndpointId` on a handshake-completed connection
  (`:1167`); it is authenticated by the TLS/QUIC handshake, not user-supplied.
- `Accepting::alpn(&mut self) -> Result<Vec<u8>, AlpnError>` (`:666`) lets you inspect the
  negotiated ALPN before finishing the accept.

Compile-checked:

```rust
use iroh::{Endpoint, EndpointId, endpoint::Connection};

async fn accept_one(ep: &Endpoint) -> anyhow::Result<Connection> {
    let incoming = ep.accept().await.context("endpoint closed")?;

    // Option A: reject without completing the handshake.
    // incoming.refuse();

    // Option B: complete the handshake, then decide.
    let accepting = incoming.accept()?;      // Err: ConnectionError
    let conn = accepting.await?;             // Err: ConnectingError
    let remote: EndpointId = conn.remote_id();

    if !is_allowed(remote) {
        conn.close(1u32.into(), b"not authorized");
    }
    Ok(conn)
}
```

For deferring/refusing based on `remote_id`, `Builder::hooks()` can implement
`EndpointHooks` and return `BeforeConnectOutcome::Reject` / `AfterHandshakeOutcome` before
the connection is handed to the app (`endpoint::hooks`, `Builder::hooks` at
`src/endpoint.rs:815`). Closing after accept is enough for M6.

---

## 4. Bidirectional streams and TCP ↔ QUIC byte copying

### Stream API

`Connection::open_bi(&self) -> OpenBi<'_>` and
`Connection::accept_bi(&self) -> AcceptBi<'_>` (`src/endpoint/connection.rs:896,912`);
awaiting either gives `Result<(SendStream, RecvStream), ConnectionError>`.

**Lazy stream creation is a trap**: opening a bi stream is not visible to the peer until
the opener writes bytes. `accept_bi()` will not resolve for a stream that has only been
opened (`src/endpoint.rs` module docs; `noq` stream docs). Send a preface/header
immediately, or start copying immediately. For a TCP proxy, the local TCP client usually
provides bytes right away, but do not design "open stream, then wait for peer".

`SendStream` (`noq-1.6.0/src/send_stream.rs`):
- `write_all(&mut self, &[u8]) -> Result<(), WriteError>` (`:74`)
- `finish(&mut self) -> Result<(), ClosedStream>` (`:189`), not async: queues FIN.
- `reset(&mut self, VarInt) -> Result<(), ClosedStream>` (`:213`) aborts the send side.
- `stopped(&self) -> Stopped`; `stopped().await -> Result<Option<VarInt>, StoppedError>`
  (`:321,533`). `None` means the peer acknowledged all stream data after `finish`; `Some`
  means the peer stopped/reset with that code. This is the way to know delivery before
  dropping/ending the process.
- Dropping a `SendStream` automatically calls `finish()` (`Drop`, `:419`). Explicit
  `finish()` is clearer; dropping is not a hard abort.

`RecvStream` (`noq-1.6.0/src/recv_stream.rs`):
- `read(&mut self, &mut [u8]) -> Result<Option<usize>, ReadError>` (`:76`).
  `Ok(None)` = peer finished; `Ok(Some(n))` may be short. Cancel-safe.
- `read_exact(&mut self, &mut [u8]) -> Result<(), ReadExactError>` (`:89`), not
  cancel-safe.
- `read_to_end(&mut self, size_limit: usize) -> Result<Vec<u8>, ReadToEndError>`
  (`:270`), not cancel-safe, needs a size limit.
- `stop(&mut self, VarInt) -> Result<(), ClosedStream>` (`:285`); sends STOP_SENDING.
- Dropping a `RecvStream` with unread data sends `stop(0)` (`Drop`, `:627`).

Error enums:
- `ReadError` (`recv_stream.rs:658`): `Reset(VarInt)`, `ConnectionLost(ConnectionError)`,
  `ClosedStream`, `ZeroRttRejected`.
- `ReadExactError` (`:775`): `FinishedEarly(usize)`, `ReadError(ReadError)`.
- `ReadToEndError` (`:592`): `Read(ReadError)`, `TooLong`.
- `WriteError` (`send_stream.rs:445`): `Stopped(VarInt)`, `ConnectionLost(ConnectionError)`,
  `ClosedStream`, `ZeroRttRejected`.
- `finish`/`reset` return `ClosedStream` (stream already closed/finished).
- `open_bi`/`accept_bi` return `ConnectionError`
  (`noq-proto-1.6.0/src/connection/mod.rs:7508`):
  `VersionMismatch`, `TransportError`, `ConnectionClosed`, `ApplicationClosed`,
  `Reset`, `TimedOut`, `LocallyClosed`, `CidsExhausted`.
  `ApplicationClosed(ApplicationClose { error_code: VarInt, reason: Bytes })`;
  code 0 is the normal application close.

All of these implement `std::error::Error`, so `?` into `anyhow` works (verified).

### Recommended continuous copy: `copy_bidirectional`

`RecvStream` and `SendStream` implement `tokio::io::AsyncRead` / `AsyncWrite`
unconditionally (`recv_stream.rs:616`, `send_stream.rs:399`; tokio is a non-optional dep).
They are two halves, so wrap them for `tokio::io::copy_bidirectional`, which handles both
half-closes: EOF on one side becomes `shutdown()` (QUIC `finish()` / TCP write shutdown)
on the other.

```rust
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use iroh::endpoint::{RecvStream, SendStream};

struct QuicBi { send: SendStream, recv: RecvStream }

impl AsyncRead for QuicBi {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>)
        -> Poll<std::io::Result<()>>
    {
        // UFCS is required; see note below.
        AsyncRead::poll_read(Pin::new(&mut self.recv), cx, buf)
    }
}

impl AsyncWrite for QuicBi {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8])
        -> Poll<std::io::Result<usize>>
    {
        AsyncWrite::poll_write(Pin::new(&mut self.send), cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>)
        -> Poll<std::io::Result<()>>
    {
        AsyncWrite::poll_flush(Pin::new(&mut self.send), cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>)
        -> Poll<std::io::Result<()>>
    {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.send), cx) // -> SendStream::finish()
    }
}

async fn proxy(conn: iroh::endpoint::Connection, mut tcp: tokio::net::TcpStream)
    -> anyhow::Result<()>
{
    let (send, recv) = conn.accept_bi().await?; // or conn.open_bi() on the dialing side
    let mut quic = QuicBi { send, recv };
    let (_tcp_to_quic, _quic_to_tcp) =
        tokio::io::copy_bidirectional(&mut tcp, &mut quic).await?;
    Ok(())
}
```

Compile note: `SendStream` has an **inherent** `poll_write(self: Pin<&mut Self>, ...) ->
Poll<Result<usize, noq::WriteError>>` (`send_stream.rs:351`), which shadows the trait
method in method-call syntax. `Pin::new(&mut self.send).poll_write(cx, buf)` fails with
E0308; use `AsyncWrite::poll_write(Pin::new(...), cx, buf)` (this exact error was hit and
fixed in the scratch crate).

### Alternative: two copy tasks (also compile-checked)

```rust
let (mut send, mut recv) = conn.accept_bi().await?;
let (mut tcp_rx, mut tcp_tx) = tcp.into_split();

let up = async {
    tokio::io::copy(&mut tcp_rx, &mut send).await?; // TCP -> QUIC
    send.finish()?;                                  // FIN when TCP read EOF
    Ok::<_, anyhow::Error>(())
};
let down = async {
    tokio::io::copy(&mut recv, &mut tcp_tx).await?;  // QUIC -> TCP
    tcp_tx.shutdown().await?;                        // TCP half-close on QUIC FIN
    Ok::<_, anyhow::Error>(())
};
tokio::try_join!(up, down)?;
```

Both tasks run concurrently; `try_join!` cancels the other direction on error. If the
connection should live beyond the local TCP socket, keep reading until QUIC EOF and keep
the `Connection` handle alive (below).

### Shutdown / lifetime hazards (important)

- `finish()` is only the send-half close. The receive half stays open, and the peer's
  `read` returns `Ok(None)` once it consumes all data.
- Dropping the last `Connection` handle (including clones/streams) **immediately closes
  the connection with code 0 and an empty reason**, and the peer may discard buffered data
  (`src/endpoint/connection.rs:736` docs; `noq` `ConnectionRef::drop` calls
  `implicit_close`, `noq-1.6.0/src/connection.rs:1420`).
- Reproduced in `smoke`: server called `send.finish()` and then let the `Connection` drop;
  client `read_to_end` failed with `read error: connection lost / closed by peer: 0`
  even though the echo had been written. Keeping the connection (or streams) alive until
  the peer closes fixed it.
- For graceful proxy shutdown: after `send.finish()`, optionally
  `let _ = send.stopped().await?;` (peer acked stream data), then `conn.close(0u32.into(),
  b"done")`, then `endpoint.close().await`.
- `Connection::close(&self, VarInt, &[u8])` is **not async**; it queues CONNECTION_CLOSE.
  `conn.closed().await -> ConnectionError` waits for either side to close.
- `Endpoint::close(&self).await` closes all connections (code 0/empty reason) and waits
  for close notifications; docs estimate up to ~3 s in bad cases (`src/endpoint.rs:1765`).
  Call it on app shutdown.

---

## 5. Connecting with only an `EndpointId`

`Endpoint::connect` takes `impl Into<EndpointAddr>` (`src/endpoint.rs:1096`), and
`EndpointId` implements `Into<EndpointAddr>` (`iroh-base/src/endpoint_addr.rs:155`).
Exact constructors:

```rust
let conn = endpoint.connect(peer_id, ALPN).await?;             // only id
let addr = EndpointAddr::from(peer_id);                        // equivalent empty addr
let addr = EndpointAddr::new(peer_id);                         // same
let addr = EndpointAddr::new(peer_id).with_ip_addr(sock);      // explicit direct addr
let addr = EndpointAddr::new(peer_id).with_relay_url(relay);   // explicit relay
let addr = EndpointAddr::from_parts(peer_id, [TransportAddr::Ip(sock)]);
```

`EndpointAddr` has public `id: EndpointId` and `addrs: BTreeSet<TransportAddr>` and is
serde-serializable, so Syncraft can exchange it out of band.

With only an id, resolution relies entirely on configured `AddressLookup` services. With
`presets::N0`, that is pkarr/DNS (`iroh.link`); it resolves the peer's relay URL and/or
direct addresses. This is what makes `connect(id, alpn)` work. If there is no lookup
result and no addresses, the error is
`ConnectError::Connect { source: ConnectWithOptsError::NoAddress { source: AddressLookupFailed } }`
(`src/endpoint.rs:946`). With `presets::Minimal` and only an id, this is the expected
failure. Other connect errors: `SelfConnect`, `InvalidAlpn` (empty ALPN), `EndpointClosed`,
`LocallyRejected`, `Noq` (QUIC), then `ConnectError::Connecting` /
`ConnectError::Connection`.

Design caveat for M6: default-DNS id-only dialing depends on the peer having successfully
published its current address record and on that record propagating. iroh 1.6.0 exposes no
"wait until my address is published" API. First-dial after startup can fail even though
the peer is online. Prefer exchanging the peer's `EndpointAddr` (id + relay URL + observed
direct addresses) over Syncraft's existing signaling channel, and keep id-only lookup as a
fallback with retry/backoff. Also, private/LAN peers with no relay will never be found by
pkarr/DNS; give them explicit direct addresses (`EndpointAddr::with_ip_addr`) or use
`RelayMode::Disabled` + direct addresses.

---

## 6. Closing cleanly (summary)

```rust
// per connection
conn.close(0u32.into(), b"done"); // queued, sync
// endpoint
endpoint.close().await;           // drains close notifications, closes leftovers
```

Ordering for a proxy: stop accepting new TCP, let active copies finish/half-close, finish
send streams, optionally `stopped().await`, then close connections, then endpoint. Do not
drop `Endpoint`/`Connection` while bytes are still buffered.

---

## 7. Testing two endpoints in-process

### Smallest localhost test (no extra iroh features)

Use `presets::Minimal` + `RelayMode::Disabled` + loopback UDP sockets. This was compiled
and run; it exchanged an echo and produced `OK`:

```rust
use std::net::Ipv4Addr;
use iroh::{Endpoint, EndpointAddr, RelayMode, endpoint::presets};

const ALPN: &[u8] = b"syncraft/mc/1";

let server = Endpoint::builder(presets::Minimal)
    .alpns(vec![ALPN.to_vec()])
    .relay_mode(RelayMode::Disabled)
    .clear_ip_transports()                 // drop default 0.0.0.0/[::] sockets
    .bind_addr((Ipv4Addr::LOCALHOST, 0))?  // UDP 127.0.0.1:<random>
    .bind()
    .await?;

let server_addr = EndpointAddr::new(server.id())
    .with_ip_addr(server.bound_sockets()[0]);

let client = Endpoint::builder(presets::Minimal)
    .relay_mode(RelayMode::Disabled)
    .clear_ip_transports()
    .bind_addr((Ipv4Addr::LOCALHOST, 0))?
    .bind()
    .await?;

let conn = client.connect(server_addr, ALPN).await?;
```

This test needs no relay, DNS, or internet access: no relay/address lookup is configured
and the endpoints communicate over loopback UDP. This is the recommended M6 integration
test. (`bind_addr` is `#[cfg(not(wasm_browser))]`; Syncraft is
desktop-only.)

### Fully in-memory (optional, feature-gated)

iroh ships an in-memory custom transport. It requires **both** features:
`test-utils` (gates the `iroh::test_utils` module) and `unstable-custom-transports`
(gates `test_utils::test_transport`). Verified running with no IP transports; QUIC packets
move through in-memory `mpsc` channels:

```toml
[dev-dependencies]
iroh = { version = "1.6.0", features = ["test-utils", "unstable-custom-transports"] }
```

```rust
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey, endpoint::presets};
use iroh::test_utils::test_transport::TestNetwork;

let net = TestNetwork::new();
let k1 = SecretKey::generate();
let k2 = SecretKey::generate();
let t1 = net.create_transport(k1.public())?;
let t2 = net.create_transport(k2.public())?;

let server = Endpoint::builder(presets::Minimal)
    .secret_key(k1.clone())
    .preset(t1)                 // adds custom transport + TestNetwork address lookup
    .alpns(vec![ALPN.to_vec()])
    .relay_mode(RelayMode::Disabled)
    .clear_ip_transports()
    .bind().await?;

let client = Endpoint::builder(presets::Minimal)
    .secret_key(k2.clone())
    .preset(t2)
    .relay_mode(RelayMode::Disabled)
    .clear_ip_transports()
    .bind().await?;

// Resolution works from the id alone through TestNetwork's AddressLookup.
let conn = client.connect(EndpointAddr::new(k1.public()), ALPN).await?;
```

`TestNetwork` also has an in-memory `AddressLookup`; `builder.preset(Arc<TestTransport>)`
installs both. Alternatively `.add_custom_transport(t)` + an explicit
`EndpointAddr::from_parts(id, [TransportAddr::Custom(to_custom_addr(id))])` (also
compile-checked and run). Do not pass `presets::N0` here: it installs DNS publishing.

Costs/risks of the in-memory route: `test-utils` pulls in `iroh-relay/server`, `axum`,
`simple-dns`; `unstable-custom-transports` is explicitly unstable. Keep both in
`[dev-dependencies]` only. `TestNetwork` channels are bounded (256 packets) and drop
packets when full (`test_transport.rs`), so it is a lossy smoke test, not a throughput
test.

`presets::N0DisableRelay` is not an offline test preset: it still publishes/resolves via
n0 DNS/pkarr.

---

## 8. Crates needed

- `tokio` with `rt-multi-thread`, `macros`, `net`, `io-util`, `sync`, `time` (workspace
  already has `features = ["full"]`).
- `hex` (workspace has `0.4`) or `base32`/`base64` for key storage.
- `anyhow`/`thiserror` optional; iroh errors are `std::error::Error`.
- `futures-util` only if you use watcher `Stream`s / `StreamExt`; not needed for the
  proxy copy loop.
- No `n0-error`, `noq`, or `bytes` direct dependency needed: iroh re-exports the stream
  types and errors (`iroh::endpoint::{SendStream, RecvStream, ReadError, ...}`).
- Test-only: `iroh` features `test-utils`, `unstable-custom-transports`; no extra crate.
- `tokio-util` only if you want `CancellationToken` for proxy shutdown; not required.

---

## 9. M6 blockers / risks

1. **No key persistence in iroh.** Syncraft must add secure storage for the 32-byte secret
   and reload it with `SecretKey::from_bytes`; regenerate only on explicit identity reset.
   Losing/changing it changes the EndpointId.
2. **`connect(id, alpn)` is not a guarantee.** It only works if address lookup returns an
   addr. n0 DNS/pkarr publication is asynchronous and has no completion API; first dial
   after startup, offline peers, and LAN-only peers can fail. Exchange `EndpointAddr`
   (serde) out of band and use id-only lookup as a fallback.
3. **Relay dependency for NAT.** Default N0 relays are external infrastructure. Pure
   direct mode requires reachable addresses; `endpoint.online().await` hangs forever when
   relays are disabled. Do not block app startup on `online()` without a timeout.
4. **Lazy QUIC streams.** `open_bi()` alone does not wake the peer's `accept_bi()`. Send a
   preface/header or start copying immediately. QUIC streams preserve byte order but not
   message boundaries, which is fine for a TCP byte-stream proxy, but any app-level
   framing must be explicit.
5. **Connection lifetime vs buffered data.** Dropping the last `Connection` closes with
   code 0 and can discard bytes that were written but not yet delivered. Keep the
   connection alive until the peer is done (or await `send.stopped()`), then close.
   Without this, the proxy can truncate the final response (reproduced in `smoke`).
6. **`presets::N0` needs a crypto-provider feature.** It is present with iroh defaults
   (`tls-ring`). With `default-features = false` and no TLS provider feature,
   `presets::N0`/`Minimal` do not exist at compile time; with `presets::Empty`, `bind`
   fails with `BindError::InvalidCryptoProvider`.
7. **In-memory tests are feature-gated and lossy.** `test-utils` + `unstable-custom-transports`
   are dev-only and add a large dependency tree; the test transport drops packets under
   load. Use the loopback UDP test for realistic behavior.

---

## Verification appendix

Scratch crate manifest: iroh 1.6.0 (defaults), tokio full, anyhow 1, hex 0.4;
`offline-test` feature adds iroh features `test-utils` + `unstable-custom-transports`.

Observed `cargo run --bin smoke` (loopback, `RelayMode::Disabled`):

```text
server id=c7f9...50e1 sockets=[127.0.0.1:58273]
accepted from b167...4738
echoed 15 bytes
client got: "hello over iroh"
OK
```

(The first run failed with `read error: connection lost / closed by peer: 0` because the
server task dropped its `Connection` immediately after `finish()`; keeping it alive until
`conn.closed()` produced the successful run above.)

Observed `cargo run --features offline-test --bin smoke_offline_id` (no IP sockets):

```text
accepted from id 944967...69be and echoed 7 bytes
client got "id only" using only its EndpointId
```

`cargo check --features offline-test` also validated `presets::N0DisableRelay`,
`EndpointAddr::from(id)`, `Endpoint::online`, and the `QuicBi` adapter.
