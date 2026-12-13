// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

#![doc = include_str!("../README.md")]

use anyhow::{bail, Result};

pub mod field;
pub use field::{
    decode_toned_field, dequantize_5bit, encode_toned_field, pack_q5_cells_delta, quantize_5bit,
    tone_field_spans, unpack_q5_cells_delta, ToneField, TONE_FIELD_DEFAULT_FEEDBACK_Q8,
    TONE_FIELD_DEFAULT_GAP_LIGHTNESS_Q8, TONE_FIELD_DEFAULT_GRID, TONE_FIELD_MAX_FEEDBACK_Q8,
    TONE_FIELD_MAX_GRID, TONE_FIELD_MIN_GRID,
};

pub mod oklch;
pub use oklch::{
    adaptive_gap_tone_lightness, lighten_base_oklch, oklch_lightness, validate_gap_tone_lightness,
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

/// Packs a byte stream into opaque RGBA pixels, 3 bytes per pixel. The final
/// pixel is zero-padded when the length is not a multiple of 3.
pub fn bytes_to_rgba(bytes: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(pixel_count_for_byte_length(bytes.len()) * 4);

    for chunk in bytes.chunks(3) {
        let mut pixel = [0u8, 0, 0, 255];
        pixel[..chunk.len()].copy_from_slice(chunk);
        rgba.extend_from_slice(&pixel);
    }

    rgba
}

/// Packs a byte stream into opaque grayscale RGBA pixels, one byte per pixel
/// with R = G = B = byte.
pub fn bytes_to_grayscale_rgba(bytes: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(bytes.len() * 4);
    for &byte in bytes {
        rgba.extend_from_slice(&[byte, byte, byte, 255]);
    }
    rgba
}

/// Recovers the byte stream packed into grayscale RGBA pixels, skipping fully
/// transparent pixels. Fails if an opaque pixel is not grayscale (R = G = B).
/// When `byte_length` is given the result is truncated to that length.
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

/// Side length of the smallest square that holds `pixel_count` pixels.
pub fn square_side_for_pixel_count(pixel_count: usize) -> usize {
    let mut side = (pixel_count as f64).sqrt() as usize;
    while side * side < pixel_count {
        side += 1;
    }
    side
}

/// Encodes an RGBA buffer as the smallest square PNG that fits its pixels,
/// padding the remainder of the square with fully transparent pixels.
pub fn rgba_to_square_png(rgba: &[u8]) -> Result<Vec<u8>> {
    if rgba.len() % 4 != 0 {
        bail!("RGBA length must be divisible by 4");
    }
    let pixel_count = rgba.len() / 4;
    if pixel_count == 0 {
        bail!("cannot encode an empty RGBA buffer as PNG");
    }

    let side = square_side_for_pixel_count(pixel_count);
    let mut padded = rgba.to_vec();
    padded.resize(side * side * 4, 0);

    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, side as u32, side as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&padded)?;
    writer.finish()?;

    Ok(out)
}

/// Decodes a PNG produced by [`rgba_to_square_png`] back into its RGBA buffer.
pub fn square_png_to_rgba(png_bytes: &[u8]) -> Result<Vec<u8>> {
    let decoder = png::Decoder::new(png_bytes);
    let mut reader = decoder.read_info()?;
    let mut buffer = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buffer)?;

    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        bail!("expected an 8-bit RGBA PNG");
    }

    buffer.truncate(info.buffer_size());
    Ok(buffer)
}

/// Parses a CSS hex colour (`#RGB` or `#RRGGBB`, with or without `#`) into `[R, G, B]`.
pub fn parse_hex_rgb(value: &str) -> Result<[u8; 3]> {
    let raw = value.trim().trim_start_matches('#');
    let expanded = match raw.len() {
        3 => raw.chars().flat_map(|ch| [ch, ch]).collect::<String>(),
        6 => raw.to_string(),
        _ => bail!("invalid hex colour: {value}"),
    };
    let parsed = u32::from_str_radix(&expanded, 16)
        .map_err(|_| anyhow::anyhow!("invalid hex colour: {value}"))?;
    Ok([
        ((parsed >> 16) & 0xff) as u8,
        ((parsed >> 8) & 0xff) as u8,
        (parsed & 0xff) as u8,
    ])
}

/// Normalizes a CSS-style hex colour (with or without `#`, 3 or 6 digits) to
/// uppercase `#RRGGBB`, falling back to white on invalid input.
pub fn normalized_hex_color(value: Option<&str>) -> String {
    let [r, g, b] = value
        .and_then(|s| parse_hex_rgb(s).ok())
        .unwrap_or([255, 255, 255]);
    format!("#{r:02X}{g:02X}{b:02X}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb24_and_grayscale_round_trip() {
        let data = b"Wavey Record Format 1.0";
        let rgba = bytes_to_rgba(data);
        assert_eq!(rgba_to_bytes(&rgba, Some(data.len())).unwrap(), data);

        let gray = bytes_to_grayscale_rgba(data);
        assert_eq!(grayscale_rgba_to_bytes(&gray, Some(data.len())).unwrap(), data);
    }

    #[test]
    fn integer_luma_bounds_and_hex_parsing() {
        assert_eq!(luma_rec709_q8(0, 0, 0), 0);
        assert_eq!(luma_rec709_u8(255, 255, 255), 255);
        assert_eq!(parse_hex_rgb("#ff2582").unwrap(), [255, 37, 130]);
        assert_eq!(normalized_hex_color(Some("abc")), "#AABBCC");
    }
}
