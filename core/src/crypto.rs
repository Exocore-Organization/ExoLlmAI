use crate::{Error, Result};
use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, KeyInit, OsRng},
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use hkdf::Hkdf;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::ZeroizeOnDrop;

const KEY_SIZE: usize = 32;
const NONCE_SIZE: usize = 12;
const SALT_SIZE: usize = 16;
const ITERATIONS: u32 = 100_000;

#[derive(ZeroizeOnDrop)]
#[zeroize(drop)]
pub struct MasterKey([u8; KEY_SIZE]);

impl MasterKey {
    pub fn from_env() -> Result<Self> {
        if let Ok(key_b64) = std::env::var("EXOLLMAPI_ENCRYPTION_KEY") {
            let decoded = BASE64.decode(key_b64)?;
            if decoded.len() != KEY_SIZE {
                return Err(Error::Crypto("Master key must be 32 bytes".into()));
            }
            let mut key = [0u8; KEY_SIZE];
            key.copy_from_slice(&decoded);
            return Ok(Self(key));
        }

        let mut key = [0u8; KEY_SIZE];
        OsRng.fill_bytes(&mut key);
        Ok(Self(key))
    }

    pub fn from_base64(value: &str) -> Result<Self> {
        let decoded = BASE64.decode(value.trim())?;
        if decoded.len() != KEY_SIZE {
            return Err(Error::Crypto("Master key must be 32 bytes".into()));
        }
        let mut key = [0u8; KEY_SIZE];
        key.copy_from_slice(&decoded);
        Ok(Self(key))
    }

    pub fn to_base64(&self) -> String {
        BASE64.encode(self.0)
    }

    /// Loads the encryption key from `EXOLLMAPI_ENCRYPTION_KEY`, then from the
    /// given file, creating and persisting a new random key if neither exists.
    /// This mirrors the original server which persists its encryption key so
    /// stored API keys survive restarts.
    pub fn load_or_create(path: &std::path::Path) -> Result<Self> {
        if let Ok(key_b64) = std::env::var("EXOLLMAPI_ENCRYPTION_KEY") {
            return Self::from_base64(&key_b64);
        }

        if path.exists() {
            let contents = std::fs::read_to_string(path)?;
            return Self::from_base64(&contents);
        }

        let mut key = [0u8; KEY_SIZE];
        OsRng.fill_bytes(&mut key);
        let master = Self(key);

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, master.to_base64())?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }

        Ok(master)
    }

    pub fn derive(&self, salt: &[u8], _iterations: u32) -> [u8; KEY_SIZE] {
        let hkdf = Hkdf::<Sha256>::new(Some(salt), &self.0);
        let mut derived = [0u8; KEY_SIZE];
        hkdf.expand(b"exollmapi-key-encryption", &mut derived)
            .expect("HKDF expand failed");
        derived
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedData {
    pub ciphertext: String,
    pub nonce: String,
    pub salt: String,
}

pub fn encrypt(plaintext: &[u8], master_key: &MasterKey) -> Result<EncryptedData> {
    let mut salt = [0u8; SALT_SIZE];
    OsRng.fill_bytes(&mut salt);

    let derived_key = master_key.derive(&salt, ITERATIONS);
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&derived_key));

    let mut nonce_bytes = [0u8; NONCE_SIZE];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|e| Error::Crypto(format!("Encryption failed: {}", e)))?;

    Ok(EncryptedData {
        ciphertext: BASE64.encode(&ciphertext),
        nonce: BASE64.encode(nonce_bytes),
        salt: BASE64.encode(salt),
    })
}

pub fn decrypt(encrypted: &EncryptedData, master_key: &MasterKey) -> Result<Vec<u8>> {
    let salt = BASE64.decode(&encrypted.salt)?;
    let nonce_bytes = BASE64.decode(&encrypted.nonce)?;
    let ciphertext = BASE64.decode(&encrypted.ciphertext)?;

    if nonce_bytes.len() != NONCE_SIZE {
        return Err(Error::Crypto("Invalid nonce size".into()));
    }

    let derived_key = master_key.derive(&salt, ITERATIONS);
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&derived_key));
    let nonce = Nonce::from_slice(&nonce_bytes);

    cipher
        .decrypt(nonce, ciphertext.as_ref())
        .map_err(|e| Error::Crypto(format!("Decryption failed: {}", e)))
}

pub fn encrypt_string(plaintext: &str, master_key: &MasterKey) -> Result<EncryptedData> {
    encrypt(plaintext.as_bytes(), master_key)
}

pub fn decrypt_string(encrypted: &EncryptedData, master_key: &MasterKey) -> Result<String> {
    let bytes = decrypt(encrypted, master_key)?;
    String::from_utf8(bytes).map_err(|e| Error::Utf8(e.utf8_error()))
}

pub fn hash_password(password: &str) -> Result<String> {
    bcrypt::hash(password, bcrypt::DEFAULT_COST).map_err(Error::Bcrypt)
}

pub fn verify_password(hash: &str, password: &str) -> Result<bool> {
    bcrypt::verify(password, hash).map_err(Error::Bcrypt)
}

pub fn generate_api_key(prefix: &str) -> String {
    let mut bytes = [0u8; 24];
    OsRng.fill_bytes(&mut bytes);
    format!(
        "{}_{}",
        prefix,
        BASE64.encode(bytes).replace(['+', '/', '='], "")
    )
}

pub fn generate_nonce() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    BASE64.encode(bytes).replace(['+', '/', '='], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypt_decrypt_roundtrip() {
        let master = MasterKey::from_env().unwrap();
        let plaintext = "test secret data";
        let encrypted = encrypt_string(plaintext, &master).unwrap();
        let decrypted = decrypt_string(&encrypted, &master).unwrap();
        assert_eq!(plaintext, decrypted);
    }

    #[test]
    fn test_password_hash_verify() {
        let password = "test_password_123";
        let hash = hash_password(password).unwrap();
        assert!(verify_password(&hash, password).unwrap());
        assert!(!verify_password(&hash, "wrong_password").unwrap());
    }
}
