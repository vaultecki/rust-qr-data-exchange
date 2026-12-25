// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! Argon2i key derivation and NaCl SecretBox encryption.

use sodiumoxide::crypto::{pwhash::argon2i13, secretbox};
use thiserror::Error;

pub use argon2i13::Salt;
pub use secretbox::Key;

/// Nonce and MAC that `encrypt` adds to the plaintext.
pub const OVERHEAD: usize = secretbox::NONCEBYTES + secretbox::MACBYTES;

#[derive(Error, Debug)]
pub enum CryptoError {
    #[error("libsodium could not be initialized")]
    Init,
    #[error("Password must not be empty")]
    EmptyPassword,
    #[error("Key derivation failed")]
    KeyDerivation,
    #[error("Decryption failed (bad key or corrupted data)")]
    Decryption,
}

fn init() -> Result<(), CryptoError> {
    sodiumoxide::init().map_err(|_| CryptoError::Init)
}

pub fn generate_salt() -> Result<Salt, CryptoError> {
    init()?;
    Ok(argon2i13::gen_salt())
}

// QR codes don't store these values, so changing them makes every existing one unreadable.
const OPSLIMIT: argon2i13::OpsLimit = argon2i13::OpsLimit(6);
const MEMLIMIT: argon2i13::MemLimit = argon2i13::MemLimit(128 * 1024 * 1024);

pub fn derive_key(password: &str, salt: &Salt) -> Result<Key, CryptoError> {
    init()?;
    if password.is_empty() {
        return Err(CryptoError::EmptyPassword);
    }
    let mut key = Key([0; secretbox::KEYBYTES]);
    argon2i13::derive_key(
        &mut key.0,
        password.as_bytes(),
        salt,
        OPSLIMIT,
        MEMLIMIT,
    )
    .map_err(|_| CryptoError::KeyDerivation)?;
    Ok(key)
}

/// Returns nonce + ciphertext, the layout PyNaCl's `SecretBox.encrypt` produces.
pub fn encrypt(data: &[u8], key: &Key) -> Vec<u8> {
    let nonce = secretbox::gen_nonce();
    let mut result = nonce.0.to_vec();
    result.extend(secretbox::seal(data, &nonce, key));
    result
}

pub fn decrypt(encrypted: &[u8], key: &Key) -> Result<Vec<u8>, CryptoError> {
    if encrypted.len() < OVERHEAD {
        return Err(CryptoError::Decryption);
    }
    let (nonce, ciphertext) = encrypted.split_at(secretbox::NONCEBYTES);
    let nonce = secretbox::Nonce::from_slice(nonce).ok_or(CryptoError::Decryption)?;
    secretbox::open(ciphertext, &nonce, key).map_err(|_| CryptoError::Decryption)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper_detection() {
        let key = derive_key("hello", &generate_salt().unwrap()).unwrap();
        let mut encrypted = encrypt(b"secret", &key);
        assert_eq!(encrypted.len(), 6 + OVERHEAD);
        assert_eq!(decrypt(&encrypted, &key).unwrap(), b"secret");

        *encrypted.last_mut().unwrap() ^= 1;
        assert!(decrypt(&encrypted, &key).is_err());
        assert!(decrypt(b"short", &key).is_err());
    }

    #[test]
    fn empty_password_is_rejected() {
        let salt = generate_salt().unwrap();
        assert!(matches!(derive_key("", &salt), Err(CryptoError::EmptyPassword)));
    }
}
