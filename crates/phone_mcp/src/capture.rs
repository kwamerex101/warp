//! Image encoding and run-folder naming for the run loop.

use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageError, ImageFormat};

const MAX_JPEG_EDGE: u32 = 1024;
const JPEG_QUALITY: u8 = 70;
const MAX_SLUG_LEN: usize = 40;

/// Re-encodes a PNG as a JPEG whose long edge is at most [`MAX_JPEG_EDGE`] pixels.
pub(crate) fn to_jpeg(png: &[u8]) -> Result<Vec<u8>, ImageError> {
    let mut image = image::load_from_memory_with_format(png, ImageFormat::Png)?;
    if image.width().max(image.height()) > MAX_JPEG_EDGE {
        image = image.resize(MAX_JPEG_EDGE, MAX_JPEG_EDGE, FilterType::Triangle);
    }
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut Cursor::new(&mut jpeg), JPEG_QUALITY)
        .encode_image(&image.to_rgb8())?;
    Ok(jpeg)
}

/// The goal lowercased with runs of non-alphanumerics collapsed to `-`, for a folder name.
pub(crate) fn slug(goal: &str) -> String {
    let mut slug = String::new();
    for c in goal.chars() {
        if c.is_alphanumeric() {
            slug.extend(c.to_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug: String = slug.trim_matches('-').chars().take(MAX_SLUG_LEN).collect();
    slug.truncate(slug.trim_end_matches('-').len());
    if slug.is_empty() {
        "run".to_owned()
    } else {
        slug
    }
}

pub(crate) fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis())
}
