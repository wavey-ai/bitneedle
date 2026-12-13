// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

use anyhow::{bail, Result};

pub mod field;
pub use field::{
    decode_toned_field, dequantize_5bit, encode_toned_field, pack_q5_cells_delta, quantize_5bit,
    tone_field_spans, unpack_q5_cells_delta, ToneField, TONE_FIELD_DEFAULT_FEEDBACK_Q8,
    TONE_FIELD_DEFAULT_GAP_LIGHTNESS_Q8, TONE_FIELD_DEFAULT_GRID, TONE_FIELD_MAX_FEEDBACK_Q8,
    TONE_FIELD_MAX_GRID, TONE_FIELD_MIN_GRID,
};

/// Number of RGB pixels needed to carry `byte_length` bytes at 3 bytes per pixel.
pub fn pixel_count_for_byte_length(byte_length: usize) -> usize {
    byte_length.div_ceil(3)
}

/// Recovers the byte stream packed into the RGB channels of an RGBA buffer,
/// skipping fully transparent pixels. When `byte_length` is given the result
/// is truncated to that length.
pub fn rgba_to_bytes(rgba: &[u8], byte_length: Option<usize>) -> Result<Vec<u8>> {
    if rgba.len() % 4 != 0 {
        bail!("RGBA length must be divisible by 4");
    }

    let mut bytes = Vec::with_capacity((rgba.len() / 4) * 3);
    for chunk in rgba.chunks_exact(4) {
        if chunk[3] == 0 {
            continue;
        }
        bytes.extend_from_slice(&chunk[..3]);
    }

    if let Some(byte_length) = byte_length {
        if byte_length > bytes.len() {
            bail!("requested byte length exceeds decoded RGB payload");
        }
        bytes.truncate(byte_length);
    }

    Ok(bytes)
}

/// Packs a byte stream into opaque RGBA pixels, 3 bytes per pixel.
pub fn bytes_to_rgba(bytes: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(pixel_count_for_byte_length(bytes.len()) * 4);
    for chunk in bytes.chunks(3) {
        let mut pixel = [0u8, 0, 0, 255];
        pixel[..chunk.len()].copy_from_slice(chunk);
        rgba.extend_from_slice(&pixel);
    }
    rgba
}

/// Recovers the byte stream packed into grayscale RGBA pixels, skipping fully
/// transparent pixels.
pub fn grayscale_rgba_to_bytes(rgba: &[u8], byte_length: Option<usize>) -> Result<Vec<u8>> {
    if rgba.len() % 4 != 0 {
        bail!("RGBA length must be divisible by 4");
    }

    let mut bytes = Vec::with_capacity(rgba.len() / 4);
    for chunk in rgba.chunks_exact(4) {
        if chunk[3] == 0 {
            continue;
        }
        if chunk[0] != chunk[1] || chunk[1] != chunk[2] {
            bail!("pixel is not grayscale");
        }
        bytes.push(chunk[0]);
    }

    if let Some(byte_length) = byte_length {
        if byte_length > bytes.len() {
            bail!("requested byte length exceeds decoded grayscale payload");
        }
        bytes.truncate(byte_length);
    }

    Ok(bytes)
}

/// Copies the RGB channels of one pixel to another, leaving alpha untouched.
pub fn copy_rgb(
    source: &[u8],
    source_pixel_index: usize,
    target: &mut [u8],
    target_pixel_index: usize,
) {
    let source_offset = source_pixel_index * 4;
    let target_offset = target_pixel_index * 4;
    target[target_offset] = source[source_offset];
    target[target_offset + 1] = source[source_offset + 1];
    target[target_offset + 2] = source[source_offset + 2];
}

/// Exact integer Rec. 709 luma scaled by 256 (`54*R + 183*G + 19*B`, range `0..=65280`).
#[inline]
pub const fn luma_rec709_q8(r: u8, g: u8, b: u8) -> u32 {
    54 * (r as u32) + 183 * (g as u32) + 19 * (b as u32)
}

/// Exact integer Rec. 709 luma of an RGBA pixel scaled by 256 (`0..=65280`).
#[inline]
pub fn pixel_luma_rec709_q8(data: &[u8], pixel_index: usize) -> u32 {
    let offset = pixel_index * 4;
    luma_rec709_q8(data[offset], data[offset + 1], data[offset + 2])
}

/// Rounded 8-bit integer Rec. 709 luma (`0..=255`).
#[inline]
pub fn luma_rec709_u8(r: u8, g: u8, b: u8) -> u8 {
    ((luma_rec709_q8(r, g, b) + 128) >> 8).min(255) as u8
}

/// Parses `#RGB` or `#RRGGBB` (with or without leading `#`) into `[R, G, B]`.
pub fn parse_hex_rgb(raw: &str) -> Option<[u8; 3]> {
    let trimmed = raw.trim().strip_prefix('#').unwrap_or_else(|| raw.trim());
    match trimmed.len() {
        3 => {
            let r = u8::from_str_radix(&trimmed[0..1], 16).ok()?;
            let g = u8::from_str_radix(&trimmed[1..2], 16).ok()?;
            let b = u8::from_str_radix(&trimmed[2..3], 16).ok()?;
            Some([r * 17, g * 17, b * 17])
        }
        6 => {
            let r = u8::from_str_radix(&trimmed[0..2], 16).ok()?;
            let g = u8::from_str_radix(&trimmed[2..4], 16).ok()?;
            let b = u8::from_str_radix(&trimmed[4..6], 16).ok()?;
            Some([r, g, b])
        }
        _ => None,
    }
}
