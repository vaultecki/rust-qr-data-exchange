// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! Argon2i key derivation and NaCl SecretBox encryption.

use argon2::{Algorithm, Argon2, Params, Version};
use crypto_secretbox::{aead::Aead, KeyInit, Nonce, XSalsa20Poly1305};
use thiserror::Error;

pub const SALT_LENGTH: usize = 16;
const KEY_LENGTH: usize = 32;
const NONCE_LENGTH: usize = 24;
const MAC_LENGTH: usize = 16;

pub type Salt = [u8; SALT_LENGTH];
pub type Key = XSalsa20Poly1305;

/// Nonce and MAC that `encrypt` adds to the plaintext.
pub const OVERHEAD: usize = NONCE_LENGTH + MAC_LENGTH;

#[derive(Error, Debug)]
pub enum CryptoError {
    #[error("The system provides no random numbers")]
    Random,
    #[error("Password must not be empty")]
    EmptyPassword,
    #[error("Key derivation failed")]
    KeyDerivation,
    #[error("Encryption failed")]
    Encryption,
    #[error("Decryption failed (bad key or corrupted data)")]
    Decryption,
}

fn random<const N: usize>() -> Result<[u8; N], CryptoError> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| CryptoError::Random)?;
    Ok(bytes)
}

pub fn generate_salt() -> Result<Salt, CryptoError> {
    random()
}

// QR codes don't store these values, so changing them makes every existing one unreadable.
// They match libsodium's crypto_pwhash with argon2i13, which always uses one lane.
const PASSES: u32 = 6;
const MEMORY_KIB: u32 = 128 * 1024;
const LANES: u32 = 1;

pub fn derive_key(password: &str, salt: &Salt) -> Result<Key, CryptoError> {
    if password.is_empty() {
        return Err(CryptoError::EmptyPassword);
    }
    let params = Params::new(MEMORY_KIB, PASSES, LANES, Some(KEY_LENGTH))
        .map_err(|_| CryptoError::KeyDerivation)?;
    let mut key = [0; KEY_LENGTH];
    Argon2::new(Algorithm::Argon2i, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|_| CryptoError::KeyDerivation)?;
    Ok(Key::new(&key.into()))
}

/// Returns nonce + ciphertext, the layout PyNaCl's `SecretBox.encrypt` produces.
pub fn encrypt(data: &[u8], key: &Key) -> Result<Vec<u8>, CryptoError> {
    let nonce: [u8; NONCE_LENGTH] = random()?;
    let mut result = nonce.to_vec();
    result.extend(key.encrypt(&Nonce::from(nonce), data).map_err(|_| CryptoError::Encryption)?);
    Ok(result)
}

pub fn decrypt(encrypted: &[u8], key: &Key) -> Result<Vec<u8>, CryptoError> {
    let (nonce, ciphertext) =
        encrypted.split_first_chunk::<NONCE_LENGTH>().ok_or(CryptoError::Decryption)?;
    key.decrypt(&Nonce::from(*nonce), ciphertext).map_err(|_| CryptoError::Decryption)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper_detection() {
        let key = derive_key("hello", &generate_salt().unwrap()).unwrap();
        let mut encrypted = encrypt(b"secret", &key).unwrap();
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
