//! Local key storage: AES-256-GCM with a key file that never leaves the device.

use std::fs;
use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{AeadCore, Aes256Gcm, Key, Nonce};
use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;

pub struct SecretBox {
    cipher: Aes256Gcm,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Sealed {
    pub ciphertext: String,
    pub iv: String,
    pub auth_tag: String,
}

impl SecretBox {
    pub fn load_or_create(key_path: &Path) -> Result<Self> {
        let key_bytes = if key_path.exists() {
            fs::read(key_path).context("reading the local key file")?
        } else {
            if let Some(parent) = key_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let key = Aes256Gcm::generate_key(OsRng);
            let staged = key_path.with_extension("tmp");
            fs::write(&staged, key.as_slice()).context("saving the local key file")?;
            fs::rename(&staged, key_path).context("finalising the local key file")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(key_path, fs::Permissions::from_mode(0o600));
            }
            key.to_vec()
        };
        if key_bytes.len() != 32 {
            anyhow::bail!("the local key file is not 32 bytes");
        }
        let key = Key::<Aes256Gcm>::from_slice(&key_bytes);
        Ok(Self {
            cipher: Aes256Gcm::new(key),
        })
    }

    pub fn seal(&self, plaintext: &str) -> Result<Sealed> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let sealed = self
            .cipher
            .encrypt(&nonce, plaintext.as_bytes())
            .map_err(|_| anyhow::anyhow!("encrypting the key failed"))?;
        Ok(Sealed {
            ciphertext: B64.encode(&sealed),
            iv: B64.encode(nonce.as_slice()),
            auth_tag: String::new(),
        })
    }

    pub fn open(&self, sealed: &Sealed) -> Result<String> {
        let data = B64.decode(&sealed.ciphertext)?;
        let iv = B64.decode(&sealed.iv)?;
        let nonce = Nonce::from_slice(&iv);
        let plaintext = self
            .cipher
            .decrypt(nonce, data.as_ref())
            .map_err(|_| anyhow::anyhow!("the stored key could not be decrypted"))?;
        Ok(String::from_utf8_lossy(&plaintext).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_and_opens_a_key() {
        let dir = std::env::temp_dir().join(format!("axo-crypto-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("key.bin");
        let _ = fs::remove_file(&path);
        let secrets = SecretBox::load_or_create(&path).unwrap();
        let sealed = secrets.seal("sk-test-123").unwrap();
        assert!(!sealed.ciphertext.contains("sk-test"));
        assert_eq!(secrets.open(&sealed).unwrap(), "sk-test-123");
        let _ = fs::remove_dir_all(dir);
    }
}
