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

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use base64::{engine::general_purpose::STANDARD, Engine};
use liblzma::bufread::XzDecoder;
use liblzma::stream::{Check, Stream};
use liblzma::write::XzEncoder;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use thiserror::Error;

use crate::archive::{self, ArchiveError, MAX_ARCHIVE_SIZE};
use crate::crypto::{self, CryptoError, Salt};

const FORMAT_VERSION: u32 = 1;
/// Preset 9 with LZMA_PRESET_EXTREME; compression only runs once per transfer.
const LZMA_PRESET: u32 = 9 | (1 << 31);
/// Decoding our own preset needs about 65 MB; the stream itself could demand up to 4 GB.
const LZMA_MEMORY_LIMIT: u64 = 128 * 1024 * 1024;

/// Capacity of the largest QR code (version 40, error correction level L, byte mode).
pub const MAX_QR_TEXT_LENGTH: usize = 2953;
/// Every part costs a full Argon2i run, so this is already close to an hour of key derivation.
pub const MAX_TOTAL_PARTS: usize = 10_000;
/// From this many parts on, the user should be warned before encrypting.
pub const MANY_PARTS: usize = 50;
/// Rough estimate for a typical PC.
const SECONDS_PER_PART: f64 = 0.3;

#[derive(Error, Debug)]
pub enum QrError {
    #[error("No input paths provided")]
    NoInput,
    #[error("No QR codes provided")]
    NoParts,
    #[error("Maximum size of {0} bytes per QR code is too small to fit any data")]
    MaxSizeTooSmall(usize),
    #[error("Content is too large: it would need {0} QR codes, maximum is {MAX_TOTAL_PARTS}")]
    TooManyPartsNeeded(usize),
    #[error("Too many QR codes: {0}, maximum is {MAX_TOTAL_PARTS}")]
    TooManyParts(usize),
    #[error("Compression failed: {0}")]
    Compression(io::Error),
    #[error("Not a valid QR code text: {0}")]
    InvalidText(String),
    #[error("Decryption failed. Wrong password or corrupted data.")]
    Decryption,
    #[error("Malformed part data: {0}")]
    MalformedPart(String),
    #[error("Inconsistent total_parts across parts")]
    InconsistentTotal,
    #[error("Missing parts: {0:?}")]
    MissingParts(Vec<usize>),
    #[error("Some parts were given more than once")]
    DuplicateParts,
    #[error("Decompression failed. Parts may be corrupted or come from different encryption runs.")]
    Decompression,
    #[error("Decompressed content is larger than the maximum of {MAX_ARCHIVE_SIZE} bytes")]
    TooLarge,
    #[error(transparent)]
    Crypto(#[from] CryptoError),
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
    version: u32,
    #[serde(rename = "p")]
    pub number: usize,
    #[serde(rename = "t")]
    pub total: usize,
    #[serde(rename = "d", with = "serde_bytes")]
    data: Vec<u8>,
}

fn pack<T: Serialize>(value: &T) -> Vec<u8> {
    rmp_serde::to_vec_named(value).expect("serializing to memory cannot fail")
}

/// Accepts exactly the bytes that `pack` creates. This rules out additional or missing
/// keys, trailing data and other types, which serde alone would partly tolerate.
fn unpack<T: Serialize + DeserializeOwned>(packed: &[u8]) -> Option<T> {
    rmp_serde::from_slice(packed).ok().filter(|value| pack(value) == packed)
}

/// How many compressed bytes fit into one QR code of `max_qr_bytes` characters.
fn max_chunk_size(max_qr_bytes: usize) -> Result<usize, QrError> {
    // base64 encodes 3 bytes as 4 characters and pads incomplete groups.
    let capacity = max_qr_bytes.min(MAX_QR_TEXT_LENGTH) / 4 * 3;

    // Everything around the chunk has a fixed size, apart from a few header bytes that
    // depend on the values. Measuring with the largest possible ones is always enough.
    let inner = pack(&Part {
        version: FORMAT_VERSION,
        number: MAX_TOTAL_PARTS,
        total: MAX_TOTAL_PARTS,
        data: vec![0; capacity],
    });
    let outer = pack(&Outer { salt: vec![0; crypto::SALT_LENGTH], encrypted: vec![0; inner.len() + crypto::OVERHEAD] });
    match capacity.saturating_sub(outer.len() - capacity) {
        0 => Err(QrError::MaxSizeTooSmall(max_qr_bytes)),
        size => Ok(size),
    }
}

/// Compressed content, ready to be encrypted.
#[derive(Debug, Clone)]
pub struct Payload {
    compressed: Vec<u8>,
    max_chunk: usize,
}

impl Payload {
    /// Bundles and compresses files and directories for QR codes of `max_qr_bytes` characters.
    pub fn from_paths(paths: &[PathBuf], max_qr_bytes: usize) -> Result<Self, QrError> {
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
        let payload = Self { compressed, max_chunk };
        match payload.total_parts() {
            total if total > MAX_TOTAL_PARTS => Err(QrError::TooManyPartsNeeded(total)),
            _ => Ok(payload),
        }
    }

    pub fn total_parts(&self) -> usize {
        self.compressed.len().div_ceil(self.max_chunk)
    }

    /// A warning if there are so many parts that encrypting them takes a while.
    pub fn many_parts_warning(&self) -> Option<String> {
        let total = self.total_parts();
        let minutes = total as f64 * SECONDS_PER_PART / 60.0;
        let duration = if minutes < 1.0 {
            "less than a minute".to_owned()
        } else {
            format!("about {minutes:.0} minute(s)")
        };
        (total >= MANY_PARTS).then(|| {
            format!(
                "This needs {total} QR codes. Generating them takes {duration}, \
                 and all of them are needed to restore the files."
            )
        })
    }

    /// Encrypts every part and returns the QR code strings.
    pub fn encrypt(&self, password: &str) -> Result<Vec<String>, QrError> {
        let total = self.total_parts();
        self.compressed
            .chunks(self.max_chunk)
            .zip(1..)
            .map(|(chunk, number)| {
                let part = Part { version: FORMAT_VERSION, number, total, data: chunk.to_vec() };
                let text = encrypt_part(&pack(&part), password)?;
                tracing::debug!("Part {number}/{total} created ({} bytes)", text.len());
                Ok(text)
            })
            .collect()
    }
}

/// Every part gets its own salt and therefore its own full key derivation.
fn encrypt_part(packed: &[u8], password: &str) -> Result<String, QrError> {
    let salt = crypto::generate_salt()?;
    let key = crypto::derive_key(password, &salt)?;
    let encrypted = crypto::encrypt(packed, &key)?;
    Ok(STANDARD.encode(pack(&Outer { salt: salt.to_vec(), encrypted })))
}

/// Checks everything that is visible without the password.
fn unpack_outer(text: &str) -> Result<(Salt, Vec<u8>), QrError> {
    let invalid = |reason: &str| QrError::InvalidText(reason.to_owned());
    // Pasted texts may contain line breaks, which don't count towards the limit.
    let text: String = text.split_whitespace().collect();
    if text.len() > MAX_QR_TEXT_LENGTH {
        return Err(QrError::InvalidText(format!(
            "QR code text is too long: {} characters, maximum is {MAX_QR_TEXT_LENGTH}",
            text.len()
        )));
    }
    let packed = STANDARD.decode(text).map_err(|e| QrError::InvalidText(e.to_string()))?;
    let outer: Outer = unpack(&packed).ok_or_else(|| invalid("unexpected data structure"))?;
    let salt = Salt::try_from(outer.salt.as_slice()).map_err(|_| invalid("invalid salt"))?;
    if outer.encrypted.len() <= crypto::OVERHEAD {
        return Err(invalid("invalid encrypted data"));
    }
    Ok((salt, outer.encrypted))
}

/// Decrypts and checks a single QR code string on its own.
pub fn decrypt_part(text: &str, password: &str) -> Result<Part, QrError> {
    let (salt, encrypted) = unpack_outer(text)?;
    let key = crypto::derive_key(password, &salt)?;
    let inner = crypto::decrypt(&encrypted, &key).map_err(|_| QrError::Decryption)?;

    let malformed = |reason: String| Err(QrError::MalformedPart(reason));
    let Some(part) = unpack::<Part>(&inner) else {
        return malformed("unexpected data structure".to_owned());
    };
    if part.version != FORMAT_VERSION {
        return malformed(format!("unsupported format version {}", part.version));
    }
    if !(1..=part.total).contains(&part.number) || part.total > MAX_TOTAL_PARTS {
        return malformed(format!("invalid part number {} of {}", part.number, part.total));
    }
    if part.data.is_empty() {
        return malformed("invalid chunk data".to_owned());
    }
    Ok(part)
}

/// Decrypts and joins QR code strings (in any order) into the original tar archive.
pub fn deserialize_to_tar<S: AsRef<str>>(texts: &[S], password: &str) -> Result<Vec<u8>, QrError> {
    // Checked up front, before spending an Argon2i run on every one of them.
    if texts.len() > MAX_TOTAL_PARTS {
        return Err(QrError::TooManyParts(texts.len()));
    }
    let parts = texts
        .iter()
        .map(|text| decrypt_part(text.as_ref(), password))
        .collect::<Result<Vec<_>, _>>()?;
    join_parts(parts)
}

/// Joins decrypted parts (in any order) into the original tar archive.
fn join_parts(parts: Vec<Part>) -> Result<Vec<u8>, QrError> {
    let total = parts.first().ok_or(QrError::NoParts)?.total;
    if parts.iter().any(|part| part.total != total) {
        return Err(QrError::InconsistentTotal);
    }
    let count = parts.len();
    let parts: BTreeMap<usize, Vec<u8>> = parts.into_iter().map(|part| (part.number, part.data)).collect();
    let missing: Vec<usize> = (1..=total).filter(|number| !parts.contains_key(number)).collect();
    if !missing.is_empty() {
        return Err(QrError::MissingParts(missing));
    }
    if count != total {
        return Err(QrError::DuplicateParts);
    }
    let compressed: Vec<u8> = parts.into_values().flatten().collect();
    decompress(&compressed, MAX_ARCHIVE_SIZE)
}

fn compress(data: &[u8]) -> io::Result<Vec<u8>> {
    // CRC64 is what Python's lzma.compress uses.
    let stream = Stream::new_easy_encoder(LZMA_PRESET, Check::Crc64)?;
    let mut encoder = XzEncoder::new_stream(Vec::new(), stream);
    encoder.write_all(data)?;
    encoder.finish()
}

/// Decompresses exactly one complete xz stream, within the size and memory limits.
fn decompress(mut compressed: &[u8], max_size: usize) -> Result<Vec<u8>, QrError> {
    let stream = Stream::new_stream_decoder(LZMA_MEMORY_LIMIT, 0).map_err(|_| QrError::Decompression)?;
    let mut data = Vec::new();
    // One byte more than allowed, to tell "exactly at the limit" from "too large".
    XzDecoder::new_stream(&mut compressed, stream)
        .take(max_size as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| QrError::Decompression)?;
    if data.len() > max_size {
        return Err(QrError::TooLarge);
    }
    if !compressed.is_empty() {
        return Err(QrError::Decompression);
    }
    Ok(data)
}

/// Splits text that contains any number of QR code strings into the single strings.
///
/// Handles the `*_qr_texts.txt` files with their `# Part x/y` lines as well as
/// strings that were pasted one after the other with or without separators.
pub fn split_texts(text: &str) -> Vec<String> {
    // base64 of the constant start of every part: a msgpack map with two entries,
    // the first of which is 's' with 16 bytes of binary data.
    const MARKER: &str = "gqFzxB";

    let starts = text.match_indices(MARKER).map(|(i, _)| i);
    let mut bounds: Vec<usize> = std::iter::once(0).chain(starts).chain([text.len()]).collect();
    bounds.dedup();
    bounds
        .windows(2)
        .map(|range| {
            let part = text[range[0]..range[1]].split('#').next().unwrap_or_default();
            part.split_whitespace().collect::<String>()
        })
        .filter(|part| !part.is_empty())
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

    fn part(number: usize, total: usize) -> Part {
        Part { version: 1, number, total, data: vec![1] }
    }

    #[test]
    fn multi_part_roundtrip_in_any_order() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("large.bin");
        std::fs::write(&file, noise(1000)).unwrap();

        let payload = Payload::from_paths(&[file], 800).unwrap();
        let mut texts = payload.encrypt(PASSWORD).unwrap();
        assert!(texts.len() > 2 && texts.len() == payload.total_parts());
        assert!(texts.iter().all(|text| text.len() <= 800));
        assert!(payload.many_parts_warning().is_none());

        texts.reverse();
        let tar = deserialize_to_tar(&texts, PASSWORD).unwrap();
        let files = archive::extract(&tar, &dir.path().join("out")).unwrap();
        assert_eq!(std::fs::read(&files[0]).unwrap(), noise(1000));
    }

    #[test]
    fn chunks_use_the_full_capacity() {
        for (max_qr_bytes, limit) in [(2953, 2952), (800, 800), (99_999, 2952)] {
            let data = vec![0; max_chunk_size(max_qr_bytes).unwrap()];
            let inner = pack(&Part { data, ..part(MAX_TOTAL_PARTS, MAX_TOTAL_PARTS) });
            assert_eq!(encrypt_part(&inner, PASSWORD).unwrap().len(), limit);
        }
        assert!(matches!(max_chunk_size(80), Err(QrError::MaxSizeTooSmall(80))));
    }

    #[test]
    fn many_parts_cause_a_warning() {
        let payload = |parts: usize| Payload { compressed: vec![0; parts * 10], max_chunk: 10 };
        assert!(payload(49).many_parts_warning().is_none());
        assert!(payload(50).many_parts_warning().unwrap().contains("less than a minute"));
        assert!(payload(1000).many_parts_warning().unwrap().contains("about 5 minute(s)"));
    }

    #[test]
    fn malformed_texts_are_refused_before_key_derivation() {
        let outer = Outer { salt: vec![1; 16], encrypted: vec![1; 100] };
        let good = pack(&outer);
        assert!(unpack_outer(&STANDARD.encode(&good)).is_ok());
        // Strings instead of binary data, which serde_bytes would accept.
        let mut strings = good.clone();
        strings.splice(3..5, [0xb0]);

        for packed in [
            vec![],
            good[..good.len() - 1].to_vec(),
            [&good[..], &[0]].concat(),
            strings,
            rmp_serde::to_vec(&outer).unwrap(),
            pack(&Outer { salt: vec![1; 5], encrypted: vec![1; 100] }),
            pack(&Outer { salt: vec![1; 16], encrypted: vec![1; 40] }),
        ] {
            assert!(matches!(unpack_outer(&STANDARD.encode(&packed)), Err(QrError::InvalidText(_))));
        }
        let text = STANDARD.encode(&good);
        for damaged in [format!("#{text}"), format!("{text}!"), "A".repeat(MAX_QR_TEXT_LENGTH + 1)] {
            assert!(matches!(unpack_outer(&damaged), Err(QrError::InvalidText(_))));
        }
        assert!(unpack_outer(&format!(" {}\r\n{}\n", &text[..50], &text[50..])).is_ok());
    }

    #[test]
    fn wrong_password_fails_to_decrypt() {
        let text = encrypt_part(&pack(&part(1, 1)), PASSWORD).unwrap();
        assert!(decrypt_part(&text, PASSWORD).is_ok());
        assert!(matches!(decrypt_part(&text, "wrong"), Err(QrError::Decryption)));
    }

    #[test]
    fn malformed_parts_are_refused() {
        for bad in [
            Part { version: 2, ..part(1, 1) },
            Part { data: vec![], ..part(1, 1) },
            part(0, 1),
            part(2, 1),
            part(1, MAX_TOTAL_PARTS + 1),
        ] {
            let text = encrypt_part(&pack(&bad), PASSWORD).unwrap();
            assert!(matches!(decrypt_part(&text, PASSWORD), Err(QrError::MalformedPart(_))), "{bad:?}");
        }
    }

    #[test]
    fn unsuitable_sets_of_parts_are_refused() {
        let error = |parts| join_parts(parts).unwrap_err().to_string();
        assert_eq!(error(vec![part(1, 4), part(3, 4)]), "Missing parts: [2, 4]");
        assert!(error(vec![part(1, 2), part(2, 3)]).contains("Inconsistent"));
        assert!(error(vec![part(1, 1), part(1, 1)]).contains("more than once"));
        assert!(error(vec![part(1, 1)]).contains("Decompression failed"));
        assert!(error(vec![]).contains("No QR codes"));
    }

    #[test]
    fn only_one_complete_xz_stream_within_the_limit_is_accepted() {
        let xz = compress(&[0; 1000]).unwrap();
        assert_eq!(decompress(&xz, 1000).unwrap(), [0; 1000]);
        assert!(matches!(decompress(&xz, 999), Err(QrError::TooLarge)));
        for bad in [
            vec![],
            b"not xz".to_vec(),
            xz[..xz.len() - 1].to_vec(),
            [&xz[..], b"trailing"].concat(),
            [&xz[..], &xz[..]].concat(),
        ] {
            assert!(matches!(decompress(&bad, 5000), Err(QrError::Decompression)), "{}", bad.len());
        }
    }

    #[test]
    fn texts_are_split() {
        let (a, b) = ("gqFzxBAaa==", "gqFzxBBbbb");
        let expected = [a, b];
        assert_eq!(split_texts(&format!("# Part 1/2\n{a}\n\n# Part 2/2\n{b}\n\n")), expected);
        assert_eq!(split_texts(&format!("# Part 1/2{a}# Part 2/2{b}")), expected);
        assert_eq!(split_texts(&format!("{a}{b}")), expected);
        assert_eq!(split_texts("gqFzxBAa\r\na==\r\n"), [a]);
        assert_eq!(split_texts(&format!("other {a}")), ["other", a]);
        assert!(split_texts(" \n").is_empty());
    }
}
