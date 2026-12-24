// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! Splits a payload into independently encrypted QR code strings and back.
//!
//! Wire format (shared with py-qr-data-exchange):
//!
//! ```text
//! base64(msgpack({'s': salt, 'e': SecretBox(msgpack({'v': 1, 'p': part, 't': total, 'd': chunk}))}))
//! ```
//!
//! The chunks are slices of a single xz-compressed tar archive.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::path::PathBuf;

use base64::{engine::general_purpose::STANDARD, Engine};
use liblzma::read::XzDecoder;
use liblzma::stream::{Check, Stream};
use liblzma::write::XzEncoder;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::archive::{self, ArchiveError};
use crate::crypto::{self, CryptoError, Salt};

const FORMAT_VERSION: u32 = 1;
/// Preset 9 with LZMA_PRESET_EXTREME; compression only runs once per transfer.
const LZMA_PRESET: u32 = 9 | (1 << 31);

#[derive(Error, Debug)]
pub enum QrError {
    #[error("No input paths provided")]
    NoInput,
    #[error("No QR codes provided")]
    NoParts,
    #[error("Maximum size of {0} bytes per QR code is too small to fit any data")]
    MaxSizeTooSmall(usize),
    #[error("Compression failed: {0}")]
    Compression(io::Error),
    #[error("Decryption failed. Wrong password or corrupted data.")]
    Decryption,
    #[error("Unsupported format version {0}")]
    UnsupportedVersion(u32),
    #[error("Inconsistent total_parts across parts")]
    InconsistentTotal,
    #[error("Missing parts: {0}")]
    MissingParts(String),
    #[error("Decompression failed. Parts may be corrupted or come from different encryption runs.")]
    Decompression,
    #[error(transparent)]
    Crypto(CryptoError),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
}

#[derive(Serialize, Deserialize)]
struct Outer {
    #[serde(rename = "s", with = "serde_bytes")]
    salt: Vec<u8>,
    #[serde(rename = "e", with = "serde_bytes")]
    encrypted: Vec<u8>,
}

/// The decrypted content of a single QR code.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Part {
    #[serde(rename = "v")]
    pub version: u32,
    #[serde(rename = "p")]
    pub number: u32,
    #[serde(rename = "t")]
    pub total: u32,
    #[serde(rename = "d", with = "serde_bytes")]
    pub data: Vec<u8>,
}

fn pack<T: Serialize>(value: &T) -> Vec<u8> {
    rmp_serde::to_vec_named(value).expect("serializing to memory cannot fail")
}

/// How many compressed bytes fit into one QR code of `max_qr_bytes` characters.
fn max_chunk_size(max_qr_bytes: usize) -> Result<usize, QrError> {
    // Same calculation as the Python tool: measure an empty part with large part
    // numbers, then keep a safety margin over the 3/4 that base64 allows for.
    let inner = pack(&Part { version: FORMAT_VERSION, number: 999_999_999, total: 999_999_999, data: vec![] });
    let outer = pack(&Outer { salt: vec![0; 16], encrypted: vec![0; inner.len() + crypto::OVERHEAD] });
    let overhead = STANDARD.encode(outer).len();

    match max_qr_bytes.saturating_sub(overhead) * 7 / 10 {
        0 => Err(QrError::MaxSizeTooSmall(max_qr_bytes)),
        size => Ok(size),
    }
}

/// Packs files and directories into one or more QR code strings.
pub fn serialize_paths(paths: &[PathBuf], password: &str, max_qr_bytes: usize) -> Result<Vec<String>, QrError> {
    if paths.is_empty() {
        return Err(QrError::NoInput);
    }
    let max_chunk = max_chunk_size(max_qr_bytes)?;
    let tar_bytes = archive::build(paths)?;
    let compressed = compress(&tar_bytes).map_err(QrError::Compression)?;
    tracing::info!(
        "Packed {} path(s): {} bytes tar -> {} bytes (lzma)",
        paths.len(),
        tar_bytes.len(),
        compressed.len()
    );

    let chunks = compressed.chunks(max_chunk);
    let total = chunks.len() as u32;
    chunks
        .zip(1..)
        .map(|(chunk, number)| {
            let part = Part { version: FORMAT_VERSION, number, total, data: chunk.to_vec() };
            let text = encrypt_part(&part, password)?;
            debug_assert!(text.len() <= max_qr_bytes);
            tracing::debug!("Part {number}/{total} created ({} bytes)", text.len());
            Ok(text)
        })
        .collect()
}

/// Every part gets its own salt and therefore its own full key derivation.
fn encrypt_part(part: &Part, password: &str) -> Result<String, QrError> {
    let salt = crypto::generate_salt().map_err(QrError::Crypto)?;
    let key = crypto::derive_key(password, &salt).map_err(QrError::Crypto)?;
    let encrypted = crypto::encrypt(&pack(part), &key);
    Ok(STANDARD.encode(pack(&Outer { salt: salt.0.to_vec(), encrypted })))
}

/// Decrypts a single QR code string on its own.
pub fn decrypt_part(text: &str, password: &str) -> Result<Part, QrError> {
    // Tolerate line breaks and the like, as Python's b64decode does.
    let base64: Vec<u8> = text
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        .collect();
    let packed = STANDARD.decode(base64).map_err(|_| QrError::Decryption)?;
    let outer: Outer = rmp_serde::from_slice(&packed).map_err(|_| QrError::Decryption)?;
    let salt = Salt::from_slice(&outer.salt).ok_or(QrError::Decryption)?;
    let key = crypto::derive_key(password, &salt).map_err(QrError::Crypto)?;
    let inner = crypto::decrypt(&outer.encrypted, &key).map_err(|_| QrError::Decryption)?;
    let part: Part = rmp_serde::from_slice(&inner).map_err(|_| QrError::Decryption)?;
    if part.version != FORMAT_VERSION {
        return Err(QrError::UnsupportedVersion(part.version));
    }
    Ok(part)
}

/// Decrypts and joins QR code strings (in any order) into the original tar archive.
pub fn deserialize_to_tar<S: AsRef<str>>(texts: &[S], password: &str) -> Result<Vec<u8>, QrError> {
    let parts = texts
        .iter()
        .map(|text| decrypt_part(text.as_ref(), password))
        .collect::<Result<Vec<_>, _>>()?;
    join_parts(parts)
}

/// Joins decrypted parts (in any order) into the original tar archive.
fn join_parts(parts: Vec<Part>) -> Result<Vec<u8>, QrError> {
    let total = parts.first().ok_or(QrError::NoParts)?.total;
    if parts.iter().any(|part| part.total != total || !(1..=total).contains(&part.number)) {
        return Err(QrError::InconsistentTotal);
    }
    // A part that was scanned twice counts once.
    let parts: BTreeMap<u32, Vec<u8>> = parts.into_iter().map(|part| (part.number, part.data)).collect();
    if parts.len() < total as usize {
        let missing: BTreeSet<u32> = (1..=total).filter(|n| !parts.contains_key(n)).collect();
        return Err(QrError::MissingParts(format!("{:?}", missing.into_iter().collect::<Vec<_>>())));
    }

    let compressed: Vec<u8> = parts.into_values().flatten().collect();
    decompress(&compressed).map_err(|_| QrError::Decompression)
}

fn compress(data: &[u8]) -> io::Result<Vec<u8>> {
    // CRC64 is what Python's lzma.compress uses.
    let stream = Stream::new_easy_encoder(LZMA_PRESET, Check::Crc64)?;
    let mut encoder = XzEncoder::new_stream(Vec::new(), stream);
    encoder.write_all(data)?;
    encoder.finish()
}

fn decompress(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut result = Vec::new();
    XzDecoder::new_multi_decoder(data).read_to_end(&mut result)?;
    Ok(result)
}

/// Splits text that contains any number of QR code strings into the single strings.
///
/// Handles the `*_qr_texts.txt` files with their `# Part x/y` lines as well as
/// strings that were pasted one after the other with or without separators.
pub fn split_texts(text: &str) -> Vec<String> {
    // base64 of the constant start of every part: a msgpack map whose first
    // entry is 's' with 16 bytes of binary data.
    const MARKER: &str = "gqFzxB";

    let starts: Vec<usize> = text.match_indices(MARKER).map(|(i, _)| i).collect();
    if starts.is_empty() {
        let text = text.trim();
        return if text.is_empty() { vec![] } else { vec![text.to_owned()] };
    }
    let ends = starts.iter().skip(1).copied().chain([text.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(&start, end)| {
            let part = text[start..end].split('#').next().unwrap_or_default();
            part.split_whitespace().collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "test-password123";

    fn noise(len: usize) -> Vec<u8> {
        let mut state = 1u32;
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn multi_part_roundtrip_in_any_order() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("large.bin");
        std::fs::write(&file, noise(1000)).unwrap();

        let mut texts = serialize_paths(&[file], PASSWORD, 800).unwrap();
        assert!(texts.len() > 2);
        assert!(texts.iter().all(|t| t.len() <= 800));

        let err = deserialize_to_tar(&texts[..texts.len() - 1], PASSWORD).unwrap_err();
        assert_eq!(err.to_string(), format!("Missing parts: [{}]", texts.len()));

        texts.reverse();
        texts.push(texts[0].clone());
        let tar = deserialize_to_tar(&texts, PASSWORD).unwrap();
        let files = archive::extract(&tar, &dir.path().join("out")).unwrap();
        assert_eq!(std::fs::read(&files[0]).unwrap(), noise(1000));
    }

    #[test]
    fn wrong_password_and_garbage_fail_to_decrypt() {
        let part = Part { version: 1, number: 1, total: 1, data: vec![1] };
        let text = encrypt_part(&part, PASSWORD).unwrap();
        assert!(matches!(decrypt_part(&text, "wrong"), Err(QrError::Decryption)));
        assert!(matches!(decrypt_part("not a real qr code", PASSWORD), Err(QrError::Decryption)));

        let future = encrypt_part(&Part { version: 2, ..part }, PASSWORD).unwrap();
        assert!(matches!(decrypt_part(&future, PASSWORD), Err(QrError::UnsupportedVersion(2))));
    }

    #[test]
    fn inconsistent_parts_are_rejected() {
        let part = |number, total| Part { version: 1, number, total, data: vec![] };
        assert!(matches!(join_parts(vec![part(1, 2), part(2, 3)]), Err(QrError::InconsistentTotal)));
        assert!(matches!(join_parts(vec![part(1, 2), part(5, 2)]), Err(QrError::InconsistentTotal)));
        assert!(matches!(join_parts(vec![part(1, 1)]), Err(QrError::Decompression)));
        assert!(matches!(join_parts(vec![]), Err(QrError::NoParts)));
    }

    #[test]
    fn too_small_max_size_is_rejected() {
        assert!(matches!(serialize_paths(&["x".into()], PASSWORD, 100), Err(QrError::MaxSizeTooSmall(100))));
    }

    #[test]
    fn texts_are_split() {
        let (a, b) = ("gqFzxBAaa==", "gqFzxBBbbb");
        let expected = [a, b];
        assert_eq!(split_texts(&format!("# Part 1/2\n{a}\n\n# Part 2/2\n{b}\n\n")), expected);
        assert_eq!(split_texts(&format!("# Part 1/2{a}# Part 2/2{b}")), expected);
        assert_eq!(split_texts(&format!("{a}{b}")), expected);
        assert_eq!(split_texts("gqFzxBAa\r\na==\r\n"), [a]);
        assert_eq!(split_texts(" other "), ["other"]);
        assert!(split_texts(" \n").is_empty());
    }
}
