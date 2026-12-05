//! The persistent device identity used for iroh. It lives in app data with owner-only perms.

use std::path::{Path, PathBuf};

use iroh::{EndpointId, SecretKey};

use crate::error::{Error, Result};
use crate::fsutil::{set_private_permissions, write_private};

pub struct DeviceIdentity {
    secret: SecretKey,
    path: PathBuf,
}

impl std::fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("public_id", &self.public_id())
            .field("path", &self.path)
            .finish()
    }
}

impl DeviceIdentity {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if path.exists() {
            let bytes = std::fs::read(path)?;
            if bytes.len() != 32 {
                return Err(Error::storage(format!(
                    "The device identity at {} is corrupt ({} bytes instead of 32).",
                    path.display(),
                    bytes.len()
                ))
                .with_action(
                    "Restore the file from a backup, or delete it to create a new identity. A new identity must be re-saved from Members.",
                ));
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            let secret = SecretKey::from_bytes(&key);
            set_private_permissions(path)?;
            return Ok(Self {
                secret,
                path: path.to_path_buf(),
            });
        }
        let secret = SecretKey::generate();
        write_private(path, &secret.to_bytes())?;
        Ok(Self {
            secret,
            path: path.to_path_buf(),
        })
    }

    pub fn secret_key(&self) -> SecretKey {
        self.secret.clone()
    }

    pub fn public_id(&self) -> String {
        self.public_key().to_string()
    }

    pub fn public_key(&self) -> EndpointId {
        self.secret.public()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_persists_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("iroh.key");
        let first = DeviceIdentity::load_or_create(&path).unwrap();
        let second = DeviceIdentity::load_or_create(&path).unwrap();
        assert_eq!(first.public_id(), second.public_id());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn corrupt_identity_is_an_error_not_a_silent_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("iroh.key");
        std::fs::write(&path, b"short").unwrap();
        assert!(DeviceIdentity::load_or_create(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"short");
    }
}
