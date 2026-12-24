// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! The fixtures were created with py-qr-data-exchange 0.3.1 (`--max-size 500`).

use std::path::{Path, PathBuf};

use qr_data_exchange::{multi_part, service};

const PASSWORD: &str = "Pässwort 123";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn check(texts: &[String]) {
    let out = tempfile::tempdir().unwrap();
    let files = service::decrypt_to_dir(texts, PASSWORD, out.path()).unwrap();
    assert_eq!(files.len(), 2);
    let content = |name: &str| std::fs::read_to_string(out.path().join(name)).unwrap();
    assert_eq!(content("ordner/hallo.txt"), "Hallo aus Python\n");
    assert_eq!(content("ordner/sub/größe.txt"), "Größe: 5 µm\n");
}

#[test]
fn reads_images_from_python() {
    let mut images: Vec<_> = std::fs::read_dir(fixtures())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| service::has_extension(path, "png"))
        .collect();
    images.sort();
    assert!(images.len() > 1);
    let texts: Vec<_> = images.iter().map(|path| service::read(path).unwrap()).collect();
    check(&texts);
}

#[test]
fn reads_text_file_from_python() {
    let content = std::fs::read_to_string(fixtures().join("python_qr_texts.txt")).unwrap();
    check(&multi_part::split_texts(&content));
}
