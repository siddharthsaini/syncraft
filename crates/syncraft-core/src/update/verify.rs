//! ed25519 trust anchors for the update manifest.
//!
//! Syncraft does not rely on the operating system's code signing (no Developer ID, no
//! Authenticode): the manifest signature is verified against two public keys compiled into the
//! binary. Either key may sign a release, so a lost or unavailable primary can be replaced by
//! the backup without shipping a build that trusts nothing.

use base64::Engine as _;
use ed25519_dalek::{Signature, SigningKey, VerifyingKey};

use crate::error::{Error, Result};

/// SHA-256 is not involved here; ed25519 signs the exact manifest bytes.
pub const PUBLIC_KEY_LEN: usize = 32;
pub const SIGNATURE_LEN: usize = 64;

/// Primary and backup release-signing public keys (32-byte hex). The matching private seeds live
/// only in the `SYNCRAFT_UPDATE_SIGNING_KEY` / `SYNCRAFT_UPDATE_SIGNING_KEY_BACKUP` Actions
/// secrets. A fork must replace both entries with its own keys (see `docs/UPDATES.md`).
pub const PRODUCTION_PUBLIC_KEYS: [&str; 2] = [
    // primary
    "4c8d432e9367ee4c6f88db6a531db565b42987711fb75d30c427936b77db918b",
    // backup
    "6cb20cadadeebf489da9f1ff7086b9787a8a192dc8b1e694a681a27b93fe93e6",
];

/// Parse trusted public keys from hex. At least one valid key is required: an updater with no
/// trust anchor would silently accept nothing (or, worse if this returned an empty list and the
/// caller treated that as "no check"), so it fails closed here.
pub fn parse_public_keys(values: &[String]) -> Result<Vec<VerifyingKey>> {
    let mut keys = Vec::new();
    for value in values {
        let bytes = hex::decode(value.trim()).map_err(|_| {
            Error::config(
                "An update public key is not valid hex; the updater cannot verify releases.",
            )
        })?;
        let bytes: [u8; PUBLIC_KEY_LEN] = bytes.try_into().map_err(|_| {
            Error::config(
                "An update public key is not 32 bytes; the updater cannot verify releases.",
            )
        })?;
        let key = VerifyingKey::from_bytes(&bytes).map_err(|_| {
            Error::config(
                "An update public key is not a valid ed25519 point; the updater cannot verify releases.",
            )
        })?;
        keys.push(key);
    }
    if keys.is_empty() {
        return Err(Error::config(
            "No update public key is configured; refusing to run the updater.",
        ));
    }
    Ok(keys)
}

/// A parsed detached signature. Accepts base64 (the release format) or 128 hex characters, so an
/// operator can inspect or hand-written a signature either way.
pub fn decode_signature(raw: &[u8]) -> Result<Signature> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| Error::network("The update signature is not text."))?
        .trim();
    let bytes = if text.len() == SIGNATURE_LEN * 2 && text.chars().all(|c| c.is_ascii_hexdigit()) {
        hex::decode(text).map_err(|_| Error::network("The update signature is not valid hex."))?
    } else {
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .map_err(|_| Error::network("The update signature is not valid base64."))?
    };
    let bytes: [u8; SIGNATURE_LEN] = bytes
        .try_into()
        .map_err(|_| Error::network("The update signature is the wrong length."))?;
    Ok(Signature::from_bytes(&bytes))
}

/// Encode a signature the way the release workflow writes `latest.json.sig`.
pub fn encode_signature(signature: &Signature) -> String {
    base64::engine::general_purpose::STANDARD.encode(signature.to_bytes())
}

/// Build a signing key from the 32-byte hex seed used by the Actions secret.
pub fn signing_key_from_hex(seed: &str) -> Result<SigningKey> {
    let bytes = hex::decode(seed.trim())
        .map_err(|_| Error::config("SYNCRAFT_UPDATE_SIGNING_KEY is not valid hex."))?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| Error::config("SYNCRAFT_UPDATE_SIGNING_KEY must be a 32-byte seed."))?;
    Ok(SigningKey::from_bytes(&bytes))
}

/// Verify the signature over the manifest bytes with any of the trusted keys. This must happen
/// before the bytes are parsed as JSON.
pub fn verify_manifest(keys: &[VerifyingKey], manifest: &[u8], signature: &[u8]) -> Result<()> {
    let signature = decode_signature(signature)?;
    for key in keys {
        // `verify_strict` rejects small-order public keys and non-canonical signatures.
        if key.verify_strict(manifest, &signature).is_ok() {
            return Ok(());
        }
    }
    Err(Error::network(
        "The update manifest's signature is invalid. Syncraft will not install it.",
    )
    .with_action(
        "A network proxy or a tampered release may be involved. Retry from a trusted connection.",
    ))
}

/// The public half of a signing key, for `update_keygen` and the release runbook.
pub fn public_key_hex(key: &SigningKey) -> String {
    hex::encode(key.verifying_key().to_bytes())
}
