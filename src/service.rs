// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! QR code images: generating, saving and reading them.

use std::path::{Path, PathBuf};

use image::{imageops, DynamicImage, GrayImage, Luma};
use qrcode::{render::svg, EcLevel, QrCode};
use thiserror::Error;

use crate::{archive, multi_part, multi_part::QrError};

#[derive(Error, Debug)]
pub enum ImageError {
    #[error("QR code could not be created: {0}")]
    Generate(#[from] qrcode::types::QrError),
    #[error("{}: {source}", path.display())]
    Image { path: PathBuf, source: image::ImageError },
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: std::io::Error },
    #[error("No QR code found in image.")]
    NotFound,
}

/// Renders the QR code with 10 pixels per module, like the Python tool.
pub fn render(text: &str) -> Result<GrayImage, ImageError> {
    let code = QrCode::with_error_correction_level(text, EcLevel::L)?;
    Ok(code.render::<Luma<u8>>().module_dimensions(10, 10).build())
}

/// Saves the QR code; the file extension selects the format (SVG or a pixel format).
pub fn save(text: &str, path: &Path) -> Result<(), ImageError> {
    if has_extension(path, "svg") {
        let code = QrCode::with_error_correction_level(text, EcLevel::L)?;
        let svg = code.render::<svg::Color>().module_dimensions(10, 10).build();
        return std::fs::write(path, svg).map_err(|source| ImageError::Io { path: path.to_owned(), source });
    }
    render(text)?
        .save(path)
        .map_err(|source| ImageError::Image { path: path.to_owned(), source })
}

pub fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

/// Reads the first QR code found in an image file.
pub fn read(path: &Path) -> Result<String, ImageError> {
    let error = |source| ImageError::Image { path: path.to_owned(), source };
    let image = image::ImageReader::open(path)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(|source| ImageError::Io { path: path.to_owned(), source })?
        .decode()
        .map_err(error)?;
    let image = flatten(image);

    // Blurry or large photos are often only recognized at another scale.
    let (width, height) = image.dimensions();
    [1.0, 0.5, 2.0, 0.75, 1.5]
        .into_iter()
        .filter_map(|scale: f32| {
            let (w, h) = ((width as f32 * scale) as u32, (height as f32 * scale) as u32);
            if scale == 1.0 {
                detect(image.clone())
            } else if w.min(h) >= 21 && w.max(h) <= 6000 {
                detect(imageops::resize(&image, w, h, imageops::FilterType::Triangle))
            } else {
                None
            }
        })
        .next()
        .ok_or(ImageError::NotFound)
}

fn detect(image: GrayImage) -> Option<String> {
    let mut image = rqrr::PreparedImage::prepare(image);
    image.detect_grids().iter().find_map(|grid| grid.decode().ok()).map(|(_, text)| text)
}

/// Converts to grayscale, with transparent areas shown on white.
fn flatten(image: DynamicImage) -> GrayImage {
    if !image.color().has_alpha() {
        return image.into_luma8();
    }
    let image = image.into_luma_alpha8();
    GrayImage::from_fn(image.width(), image.height(), |x, y| {
        let [luma, alpha] = image.get_pixel(x, y).0.map(u32::from);
        Luma([((luma * alpha + 255 * (255 - alpha)) / 255) as u8])
    })
}

/// Decrypts QR code strings (in any order) and extracts the files into `output_dir`.
pub fn decrypt_to_dir<S: AsRef<str>>(
    texts: &[S],
    password: &str,
    output_dir: &Path,
) -> Result<Vec<PathBuf>, QrError> {
    let tar_bytes = multi_part::deserialize_to_tar(texts, password)?;
    Ok(archive::extract(&tar_bytes, output_dir)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn largest_qr_code_can_be_saved_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let text: String = ('a'..='z').cycle().take(crate::DEFAULT_MAX_QR_BYTES).collect();
        for name in ["qr.png", "qr.jpg"] {
            let path = dir.path().join(name);
            save(&text, &path).unwrap();
            assert_eq!(read(&path).unwrap(), text);
        }
        save(&text, &dir.path().join("qr.svg")).unwrap();
        assert!(save(&format!("{text}x"), &dir.path().join("big.png")).is_err());
    }

    #[test]
    fn image_without_qr_code() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.png");
        GrayImage::from_pixel(100, 100, Luma([255])).save(&path).unwrap();
        assert!(matches!(read(&path), Err(ImageError::NotFound)));
    }
}
