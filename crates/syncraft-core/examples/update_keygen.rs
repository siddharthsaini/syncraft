//! Generate a primary and a backup ed25519 key for signing `latest.json`.
//!
//! Run it once, put the two secret seeds into the GitHub Actions secrets
//! `SYNCRAFT_UPDATE_SIGNING_KEY` and `SYNCRAFT_UPDATE_SIGNING_KEY_BACKUP`, and paste the two
//! public keys into `PRODUCTION_PUBLIC_KEYS` in `crates/syncraft-core/src/update/verify.rs`.
//!
//! The secret seed never leaves this machine except into the repository secret; the client only
//! ever embeds the public half.

use ed25519_dalek::SigningKey;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut public_keys = Vec::new();
    for (label, env) in [
        ("primary", "SYNCRAFT_UPDATE_SIGNING_KEY"),
        ("backup", "SYNCRAFT_UPDATE_SIGNING_KEY_BACKUP"),
    ] {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed)?;
        let key = SigningKey::from_bytes(&seed);
        let public = syncraft_core::update::verify::public_key_hex(&key);
        public_keys.push(public.clone());
        println!("== {label} ==");
        println!("public key (embed in PRODUCTION_PUBLIC_KEYS): {public}");
        println!("secret seed (store as {env}): {}", hex(&seed));
        println!();
    }
    println!("Rust snippet for crates/syncraft-core/src/update/verify.rs:");
    println!("pub const PRODUCTION_PUBLIC_KEYS: [&str; 2] = [");
    for public in &public_keys {
        println!("    \"{public}\",");
    }
    println!("];");
    println!();
    println!("Keep an offline copy of both secret seeds. Losing them means old installs cannot");
    println!("verify a release signed with a replacement key.");
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
