//! Enkripsi kredensial (AES-256-GCM), hash virtual key, dan hash password (Argon2id).

use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{AeadCore, Aes256Gcm, Nonce};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use rand::Rng;
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct Crypto {
    cipher: Aes256Gcm,
    pepper: String,
}

pub const KEY_PREFIX: &str = "sk-9r-";

impl Crypto {
    pub fn new(master_key: &str, pepper: &str) -> Crypto {
        let digest = Sha256::digest(master_key.as_bytes());
        let cipher = Aes256Gcm::new_from_slice(&digest).expect("32-byte key");
        Crypto { cipher, pepper: pepper.to_string() }
    }

    pub fn encrypt(&self, plain: &str) -> String {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ct = self.cipher.encrypt(&nonce, plain.as_bytes()).expect("encrypt");
        let mut buf = nonce.to_vec();
        buf.extend(ct);
        B64.encode(buf)
    }

    pub fn decrypt(&self, enc: &str) -> Option<String> {
        let raw = B64.decode(enc).ok()?;
        if raw.len() < 13 {
            return None;
        }
        let (n, ct) = raw.split_at(12);
        let pt = self.cipher.decrypt(Nonce::from_slice(n), ct).ok()?;
        String::from_utf8(pt).ok()
    }

    /// Hash SHA-256 berpepper untuk lookup virtual key.
    pub fn hash_key(&self, key: &str) -> String {
        let mut h = Sha256::new();
        h.update(self.pepper.as_bytes());
        h.update(b":");
        h.update(key.as_bytes());
        hex::encode(h.finalize())
    }

    /// Buat virtual key baru: (plaintext, prefix tampilan, hash).
    pub fn new_virtual_key(&self) -> (String, String, String) {
        const ALPHA: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        let mut rng = rand::thread_rng();
        let body: String = (0..40).map(|_| ALPHA[rng.gen_range(0..ALPHA.len())] as char).collect();
        let key = format!("{KEY_PREFIX}{body}");
        let prefix = format!("{}…{}", &key[..10], &key[key.len() - 4..]);
        let hash = self.hash_key(&key);
        (key, prefix, hash)
    }
}

pub fn hash_password(pw: &str) -> String {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default().hash_password(pw.as_bytes(), &salt).expect("argon2").to_string()
}

pub fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash).map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok()).unwrap_or(false)
}

/// Verifikasi Argon2id di thread pool blocking agar tidak menahan task routing.
pub async fn verify_password_blocking(pw: &str, hash: &str) -> bool {
    let (pw, hash) = (pw.to_string(), hash.to_string());
    tokio::task::spawn_blocking(move || verify_password(&pw, &hash)).await.unwrap_or(false)
}

/// Hash Argon2id di thread pool blocking.
pub async fn hash_password_blocking(pw: &str) -> String {
    let pw = pw.to_string();
    tokio::task::spawn_blocking(move || hash_password(&pw)).await.expect("argon2")
}

/// Hash tiruan supaya email yang tidak terdaftar memakan waktu verifikasi yang sama.
pub static DUMMY_HASH: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| hash_password(&random_token(16)));

pub fn random_token(len: usize) -> String {
    let mut b = vec![0u8; len];
    rand::thread_rng().fill(&mut b[..]);
    hex::encode(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_roundtrip() {
        let c = Crypto::new("m", "p");
        let e = c.encrypt("sk-secret");
        assert_ne!(e, "sk-secret");
        assert_eq!(c.decrypt(&e).unwrap(), "sk-secret");
        assert!(Crypto::new("other", "p").decrypt(&e).is_none());
    }

    #[test]
    fn virtual_key_hash_stable() {
        let c = Crypto::new("m", "p");
        let (k, prefix, h) = c.new_virtual_key();
        assert!(k.starts_with(KEY_PREFIX));
        assert_eq!(k.len(), KEY_PREFIX.len() + 40);
        assert!(prefix.contains('…'));
        assert_eq!(c.hash_key(&k), h);
        assert_ne!(Crypto::new("m", "q").hash_key(&k), h);
    }

    #[test]
    fn password() {
        let h = hash_password("rahasia");
        assert!(verify_password("rahasia", &h));
        assert!(!verify_password("salah", &h));
    }
}
