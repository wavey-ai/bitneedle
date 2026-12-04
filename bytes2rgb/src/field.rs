// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: licence@yl.vin

//! Continuous background tone field decoder (`toned-v3`).
//!
//! Decoder-only counterpart to `record-groove`'s continuous tone field:
//! evaluates an `N × N` (`1..=64`) RGB background grid at every groove pixel
//! by exact deterministic integer bilinear interpolation, reconstructs the
//! equal-span RGB cube around each pixel's target colour in O(1) time with
//! zero lookup tables, and inverts the lossless causal blue-noise error
//! feedback along the groove.

use anyhow::{bail, ensure, Result};

pub const TONE_FIELD_MIN_GRID: u8 = 1;
pub const TONE_FIELD_MAX_GRID: u8 = 64;
pub const TONE_FIELD_DEFAULT_GRID: u8 = 32;
pub const TONE_FIELD_MAX_FEEDBACK_Q8: u8 = 224;
pub const TONE_FIELD_DEFAULT_FEEDBACK_Q8: u8 = 168;
pub const TONE_FIELD_DEFAULT_GAP_LIGHTNESS_Q8: u8 = 0;
const TONE_FIELD_ERR_CLAMP: i32 = 96;

/// Continuous background field configuration for `toned-v3`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToneField {
    /// Grid side `N` (`1..=64`). `cells` holds `N * N` RGB samples in row-major
    /// scanline order across the record canvas. `N = 1` represents a flat single
    /// colour across the entire groove.
    pub grid_size: u8,
    /// Bits carried per groove pixel (`1..=24`).
    pub bits_per_pixel: u32,
    /// Causal blue-noise error-feedback gain in 0.8 fixed point (`0..=224`).
    /// `0` disables feedback; `168` (`~0.656`) is the house default.
    pub feedback_q8: u8,
    /// How far track-gap pixels lift toward white `(255, 255, 255)` in 0.8
    /// fixed point (`0..=255`). `0` keeps track gaps seamless with the artwork.
    pub gap_lightness_q8: u8,
    /// Whether wire encoding stores raw 8-bit RGB cells (`true`, e.g. `1×1`
    /// solid tone) or 5-bit delta-Brotli compressed cells (`false`, standard
    /// continuous field).
    pub raw_8bit_cells: bool,
    /// `grid_size * grid_size` RGB samples in row-major order (`0..=255` each).
    pub cells: Vec<[u8; 3]>,
    /// Strictly increasing non-zero byte offsets where the groove alternates
    /// between track and gap tone, starting in track tone at byte offset zero.
    pub gap_switch_offsets: Vec<usize>,
}

/// Deterministic equal-span channel widths `(span_r, span_g, span_b)` for any
/// `bits_per_pixel` in `1..=24`, satisfying `span_r * span_g * span_b >= 2^bpp`
/// with `span_r - span_b <= 1` so channel means remain unbiased against `0`
/// and `255` gamut walls.
pub fn tone_field_spans(bits_per_pixel: u32) -> Result<(i32, i32, i32)> {
    if !(1..=24).contains(&bits_per_pixel) {
        bail!("tone field bits per pixel must be between 1 and 24, got {bits_per_pixel}");
    }
    let target = 1u64 << bits_per_pixel;
    let mut s = 1u64;
    while s * s * s < target {
        s += 1;
    }
    let r = s;
    let mut g = s;
    let mut b = s;
    if b > 1 && r * g * (b - 1) >= target {
        b -= 1;
    }
    if g > 1 && r * (g - 1) * b >= target {
        g -= 1;
    }
    Ok((r as i32, g as i32, b as i32))
}

/// Quantize an 8-bit RGB channel to 5 bits (`0..=31`).
#[inline]
pub fn quantize_5bit(value: u8) -> u8 {
    ((usize::from(value) * 31 + 127) / 255) as u8
}

/// Reconstruct an 8-bit RGB channel from a 5-bit value (`0..=31`), mapping
/// `0 -> 0` and `31 -> 255` exactly.
#[inline]
pub fn dequantize_5bit(q: u8) -> u8 {
    ((usize::from(q.min(31)) * 255 + 15) / 31) as u8
}

impl ToneField {
    pub fn validate(&self) -> Result<()> {
        if !(TONE_FIELD_MIN_GRID..=TONE_FIELD_MAX_GRID).contains(&self.grid_size) {
            bail!(
                "tone field grid_size must be between {TONE_FIELD_MIN_GRID} and {TONE_FIELD_MAX_GRID}, got {}",
                self.grid_size
            );
        }
        let expected_cells = usize::from(self.grid_size) * usize::from(self.grid_size);
        if self.cells.len() != expected_cells {
            bail!(
                "tone field has {} cells for a {}x{} grid (expected {expected_cells})",
                self.cells.len(),
                self.grid_size,
                self.grid_size
            );
        }
        tone_field_spans(self.bits_per_pixel)?;
        if self.feedback_q8 > TONE_FIELD_MAX_FEEDBACK_Q8 {
            bail!(
                "tone field feedback_q8 {} exceeds maximum {TONE_FIELD_MAX_FEEDBACK_Q8}",
                self.feedback_q8
            );
        }
        for pair in self.gap_switch_offsets.windows(2) {
            if pair[1] <= pair[0] {
                bail!("tone field gap switch offsets must be strictly increasing");
            }
        }
        if self.gap_switch_offsets.first() == Some(&0) {
            bail!("tone field cannot switch to gap tone at byte offset zero");
        }
        Ok(())
    }

    /// Number of groove pixels required to carry `byte_length` bytes.
    pub fn pixel_count(&self, byte_length: usize) -> usize {
        let bits = self.bits_per_pixel.max(1) as usize;
        byte_length.saturating_mul(8).div_ceil(bits)
    }

    /// Mean RGB of the field (used to pick a matching trailer base tone).
    pub fn mean_color(&self) -> [u8; 3] {
        if self.cells.is_empty() {
            return [128, 128, 128];
        }
        let mut sum = [0u64; 3];
        for &cell in &self.cells {
            sum[0] += u64::from(cell[0]);
            sum[1] += u64::from(cell[1]);
            sum[2] += u64::from(cell[2]);
        }
        let n = self.cells.len() as u64;
        [
            ((sum[0] + n / 2) / n).min(255) as u8,
            ((sum[1] + n / 2) / n).min(255) as u8,
            ((sum[2] + n / 2) / n).min(255) as u8,
        ]
    }

    /// Whether pixel `pixel_index` falls in a track gap.
    #[inline]
    pub fn is_gap(&self, pixel_index: usize) -> bool {
        if self.gap_switch_offsets.is_empty() {
            return false;
        }
        let byte_offset = pixel_index.saturating_mul(self.bits_per_pixel as usize) / 8;
        let switches_passed = self
            .gap_switch_offsets
            .partition_point(|&offset| offset <= byte_offset);
        switches_passed % 2 == 1
    }

    /// Pure-integer bilinear interpolation of the background colour at canvas
    /// pixel `(x, y)` on a `width × height` raster. Bit-exact on every CPU/WASM.
    #[inline]
    pub fn sample_bg(&self, x: usize, y: usize, width: usize, height: usize) -> [i32; 3] {
        let n = usize::from(self.grid_size);
        if n == 1 {
            let c = self.cells[0];
            return [i32::from(c[0]), i32::from(c[1]), i32::from(c[2])];
        }
        let n_i64 = n as i64;
        let w_i64 = width.max(1) as i64;
        let h_i64 = height.max(1) as i64;
        let max_fixed = (n_i64 - 1) * 256;
        let fx = (((x as i64 * 2 + 1) * n_i64 * 256) / (w_i64 * 2) - 128).clamp(0, max_fixed);
        let fy = (((y as i64 * 2 + 1) * n_i64 * 256) / (h_i64 * 2) - 128).clamp(0, max_fixed);
        let gx0 = (fx >> 8) as usize;
        let gy0 = (fy >> 8) as usize;
        let gx1 = (gx0 + 1).min(n - 1);
        let gy1 = (gy0 + 1).min(n - 1);
        let wx = (fx & 255) as i32;
        let wy = (fy & 255) as i32;
        let c00 = self.cells[gy0 * n + gx0];
        let c10 = self.cells[gy0 * n + gx1];
        let c01 = self.cells[gy1 * n + gx0];
        let c11 = self.cells[gy1 * n + gx1];
        let mut out = [0i32; 3];
        for ch in 0..3 {
            let top = i32::from(c00[ch]) * (256 - wx) + i32::from(c10[ch]) * wx;
            let bot = i32::from(c01[ch]) * (256 - wx) + i32::from(c11[ch]) * wx;
            out[ch] = (top * (256 - wy) + bot * wy + 32_768) >> 16;
        }
        out
    }

    #[inline]
    fn effective_bg(
        &self,
        pixel_index: usize,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) -> [i32; 3] {
        let mut bg = self.sample_bg(x, y, width, height);
        if self.gap_lightness_q8 > 0 && self.is_gap(pixel_index) {
            let lift = i32::from(self.gap_lightness_q8);
            for ch in &mut bg {
                *ch += ((255 - *ch) * lift + 128) >> 8;
            }
        }
        bg
    }
}

#[inline]
fn window_low(target: i32, span: i32) -> i32 {
    (target - span / 2).clamp(0, 256 - span)
}

fn unpack_words(words: &[u32], bits_per_pixel: u32, byte_length: Option<usize>) -> Vec<u8> {
    let total_bytes = byte_length
        .unwrap_or_else(|| words.len().saturating_mul(bits_per_pixel as usize) / 8);
    let mut out = Vec::with_capacity(total_bytes);
    let mut acc = 0u64;
    let mut acc_bits = 0u32;
    for &word in words {
        acc = (acc << bits_per_pixel) | u64::from(word);
        acc_bits += bits_per_pixel;
        while acc_bits >= 8 && out.len() < total_bytes {
            out.push(((acc >> (acc_bits - 8)) & 0xFF) as u8);
            acc_bits -= 8;
            acc &= (1u64 << acc_bits) - 1;
        }
    }
    out
}

/// Decodes `toned-v3` RGBA groove pixels back to exact payload bytes.
pub fn decode_toned_field(
    rgba: &[u8],
    field: &ToneField,
    coords: &[(usize, usize)],
    width: usize,
    height: usize,
    byte_length: Option<usize>,
) -> Result<Vec<u8>> {
    field.validate()?;
    if !rgba.len().is_multiple_of(4) {
        bail!("RGBA length must be divisible by 4");
    }
    let pixel_count = rgba.len() / 4;
    if coords.len() != pixel_count {
        bail!(
            "{} pixel coordinates given for {pixel_count} field-toned pixels",
            coords.len()
        );
    }
    if let Some(len) = byte_length {
        let needed = field.pixel_count(len);
        if needed > pixel_count {
            bail!(
                "{len} bytes need {needed} pixels at {} bits per pixel; only {pixel_count} were lifted",
                field.bits_per_pixel
            );
        }
    }

    let (span_r, span_g, span_b) = tone_field_spans(field.bits_per_pixel)?;
    let feedback = i32::from(field.feedback_q8);
    let max_word = 1u32 << field.bits_per_pixel;
    let mut words = Vec::with_capacity(pixel_count);
    let mut err = [0i32; 3];

    for (pixel_index, (&(x, y), chunk)) in coords.iter().zip(rgba.chunks_exact(4)).enumerate() {
        let bg = field.effective_bg(pixel_index, x, y, width, height);
        let target_r = (bg[0] - ((err[0] * feedback) >> 8)).clamp(0, 255);
        let target_g = (bg[1] - ((err[1] * feedback) >> 8)).clamp(0, 255);
        let target_b = (bg[2] - ((err[2] * feedback) >> 8)).clamp(0, 255);

        let r = i32::from(chunk[0]);
        let g = i32::from(chunk[1]);
        let b = i32::from(chunk[2]);

        let dr = r - window_low(target_r, span_r);
        let dg = g - window_low(target_g, span_g);
        let db = b - window_low(target_b, span_b);
        ensure!(
            (0..span_r).contains(&dr) && (0..span_g).contains(&dg) && (0..span_b).contains(&db),
            "tone field pixel {pixel_index} RGB ({r}, {g}, {b}) falls outside local window around ({target_r}, {target_g}, {target_b})"
        );
        let w = (dg + span_g * (dr + span_r * db)) as u32;
        ensure!(
            w < max_word,
            "tone field pixel {pixel_index} decoded word {w} exceeds {}-bit range",
            field.bits_per_pixel
        );
        words.push(w);

        err[0] = (r - bg[0]).clamp(-TONE_FIELD_ERR_CLAMP, TONE_FIELD_ERR_CLAMP);
        err[1] = (g - bg[1]).clamp(-TONE_FIELD_ERR_CLAMP, TONE_FIELD_ERR_CLAMP);
        err[2] = (b - bg[2]).clamp(-TONE_FIELD_ERR_CLAMP, TONE_FIELD_ERR_CLAMP);
    }

    Ok(unpack_words(&words, field.bits_per_pixel, byte_length))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_encode_fixture(
        bytes: &[u8],
        field: &ToneField,
        coords: &[(usize, usize)],
        width: usize,
        height: usize,
    ) -> Vec<u8> {
        let (span_r, span_g, span_b) = tone_field_spans(field.bits_per_pixel).unwrap();
        let feedback = i32::from(field.feedback_q8);
        let bpp = field.bits_per_pixel;
        let mask = (1u64 << bpp) - 1;
        let mut words = Vec::new();
        let mut acc = 0u64;
        let mut acc_bits = 0u32;
        for &byte in bytes {
            acc = (acc << 8) | u64::from(byte);
            acc_bits += 8;
            while acc_bits >= bpp {
                words.push(((acc >> (acc_bits - bpp)) & mask) as i32);
                acc_bits -= bpp;
                acc &= (1u64 << acc_bits) - 1;
            }
        }
        if acc_bits > 0 {
            words.push(((acc << (bpp - acc_bits)) & mask) as i32);
        }
        let mut rgba = vec![0u8; coords.len() * 4];
        let mut err = [0i32; 3];
        for (pixel_index, (&(x, y), &w)) in coords.iter().zip(&words).enumerate() {
            let bg = field.effective_bg(pixel_index, x, y, width, height);
            let target_r = (bg[0] - ((err[0] * feedback) >> 8)).clamp(0, 255);
            let target_g = (bg[1] - ((err[1] * feedback) >> 8)).clamp(0, 255);
            let target_b = (bg[2] - ((err[2] * feedback) >> 8)).clamp(0, 255);
            let dg = w % span_g;
            let rem = w / span_g;
            let dr = rem % span_r;
            let db = rem / span_r;
            let r = window_low(target_r, span_r) + dr;
            let g = window_low(target_g, span_g) + dg;
            let b = window_low(target_b, span_b) + db;
            err[0] = (r - bg[0]).clamp(-TONE_FIELD_ERR_CLAMP, TONE_FIELD_ERR_CLAMP);
            err[1] = (g - bg[1]).clamp(-TONE_FIELD_ERR_CLAMP, TONE_FIELD_ERR_CLAMP);
            err[2] = (b - bg[2]).clamp(-TONE_FIELD_ERR_CLAMP, TONE_FIELD_ERR_CLAMP);
            let at = pixel_index * 4;
            rgba[at] = r as u8;
            rgba[at + 1] = g as u8;
            rgba[at + 2] = b as u8;
            rgba[at + 3] = 255;
        }
        rgba
    }

    #[test]
    fn spans_are_equal_within_one_and_cover_every_bpp() {
        for bpp in 1..=24 {
            let (r, g, b) = tone_field_spans(bpp).unwrap();
            assert!(r >= g && g >= b && b >= 1);
            assert!(r - b <= 1, "bpp {bpp}: ({r}, {g}, {b})");
            assert!((r as u64) * (g as u64) * (b as u64) >= (1u64 << bpp));
        }
        assert_eq!(tone_field_spans(16).unwrap(), (41, 40, 40));
        assert_eq!(tone_field_spans(18).unwrap(), (64, 64, 64));
        assert_eq!(tone_field_spans(20).unwrap(), (102, 102, 101));
        assert_eq!(tone_field_spans(21).unwrap(), (128, 128, 128));
        assert_eq!(tone_field_spans(24).unwrap(), (256, 256, 256));
    }

    #[test]
    fn decodes_continuous_field_across_bpps_and_gaps() {
        let (w, h) = (64, 64);
        let cells: Vec<[u8; 3]> = (0..16 * 16)
            .map(|i| {
                let gx = i % 16;
                let gy = i / 16;
                [
                    dequantize_5bit(quantize_5bit((gx * 16) as u8)),
                    dequantize_5bit(quantize_5bit((gy * 16) as u8)),
                    dequantize_5bit(quantize_5bit(if gx < 4 { 0 } else if gx > 12 { 255 } else { 180 })),
                ]
            })
            .collect();
        let payload: Vec<u8> = (0..1027).map(|i| ((i * 73 + 19) & 0xFF) as u8).collect();
        for bpp in [12u32, 16, 17, 18, 19, 20, 21, 24] {
            let field = ToneField {
                grid_size: 16,
                bits_per_pixel: bpp,
                feedback_q8: TONE_FIELD_DEFAULT_FEEDBACK_Q8,
                gap_lightness_q8: 32,
                raw_8bit_cells: false,
                cells: cells.clone(),
                gap_switch_offsets: vec![200, 350, 700, 820],
            };
            let count = field.pixel_count(payload.len());
            let coords: Vec<(usize, usize)> = (0..count)
                .map(|i| (i % w, (i / w) % h))
                .collect();
            let rgba = test_encode_fixture(&payload, &field, &coords, w, h);
            let decoded =
                decode_toned_field(&rgba, &field, &coords, w, h, Some(payload.len())).unwrap();
            assert_eq!(decoded, payload, "mismatch at {bpp} bpp");
        }
    }

    #[test]
    fn decodes_solid_field_on_pure_black_and_pure_white() {
        let payload: Vec<u8> = (0..513).map(|i| ((i * 131 + 7) & 0xFF) as u8).collect();
        for base in [[0, 0, 0], [255, 255, 255], [255, 37, 130]] {
            let field = ToneField {
                grid_size: 1,
                bits_per_pixel: 16,
                feedback_q8: TONE_FIELD_DEFAULT_FEEDBACK_Q8,
                gap_lightness_q8: 0,
                raw_8bit_cells: true,
                cells: vec![base],
                gap_switch_offsets: vec![],
            };
            let count = field.pixel_count(payload.len());
            let coords = vec![(0, 0); count];
            let rgba = test_encode_fixture(&payload, &field, &coords, 576, 576);
            let decoded =
                decode_toned_field(&rgba, &field, &coords, 576, 576, Some(payload.len())).unwrap();
            assert_eq!(decoded, payload);
        }
    }
}
