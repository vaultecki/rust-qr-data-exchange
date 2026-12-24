// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! Encrypted file transfer via QR codes, wire-compatible with py-qr-data-exchange.

pub mod archive;
pub mod collector;
pub mod crypto;
pub mod multi_part;
pub mod service;

/// Capacity of the largest QR code (version 40, error correction level L, byte mode).
pub const DEFAULT_MAX_QR_BYTES: usize = 2953;
