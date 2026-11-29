// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: licence@yl.vin

//! Continuous background tone fields (`toned-v3`).
//!
//! A **tone field** replaces the discrete radial/angular pockets and large
//! iso-luma lookup tables of `toned-v2` with:
//!
//! 1. A compact `N × N` (`1..=64`) RGB background grid evaluated at every
//!    groove pixel by exact deterministic integer bilinear interpolation.
//! 2. An O(1) bijective equal-span RGB cube around each pixel's target colour,
//!    requiring zero lookup tables and introducing zero colour cast even on
//!    pure black or pure white backgrounds.
//! 3. 100% lossless causal blue-noise error feedback along the groove: both
//!    encoder and decoder track `err = clamp(actual[i-1] - bg[i-1])` and shift
//!    pixel `i`'s window centre by `-feedback * err`, cancelling low-frequency
//!    speckle while remaining strictly reversible.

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
    /// Builds a flat single-colour tone field (`1 × 1` exact 8-bit RGB).
    pub fn solid(
        base: [u8; 3],
        bits_per_pixel: u32,
        feedback_q8: u8,
        gap_lightness_q8: u8,
        gap_switch_offsets: Vec<usize>,
    ) -> Result<Self> {
        let field = Self {
            grid_size: 1,
            bits_per_pixel,
            feedback_q8,
            gap_lightness_q8,
            raw_8bit_cells: true,
            cells: vec![base],
            gap_switch_offsets,
        };
        field.validate()?;
        Ok(field)
    }

    /// Samples an RGBA canvas into an `N × N` continuous tone field (quantized
    /// to 5 bits per channel so encode and wire-decoded decode match bit-for-bit).
    pub fn from_rgba(
        rgba: &[u8],
        width: usize,
        height: usize,
        grid_size: u8,
        bits_per_pixel: u32,
        feedback_q8: u8,
        gap_lightness_q8: u8,
        gap_switch_offsets: Vec<usize>,
    ) -> Result<Self> {
        if width == 0 || height == 0 {
            bail!("tone field source dimensions must be non-zero");
        }
        if rgba.len() != width.saturating_mul(height).saturating_mul(4) {
            bail!(
                "tone field source RGBA length {} does not match {}x{}",
                rgba.len(),
                width,
                height
            );
        }
        let n = usize::from(grid_size);
        if !(usize::from(TONE_FIELD_MIN_GRID)..=usize::from(TONE_FIELD_MAX_GRID)).contains(&n) {
            bail!(
                "tone field grid_size must be between {TONE_FIELD_MIN_GRID} and {TONE_FIELD_MAX_GRID}, got {grid_size}"
            );
        }

        let mut cells = vec![[0u8; 3]; n * n];
        for gy in 0..n {
            let y0 = gy * height / n;
            let y1 = ((gy + 1) * height / n).max(y0 + 1).min(height);
            for gx in 0..n {
                let x0 = gx * width / n;
                let x1 = ((gx + 1) * width / n).max(x0 + 1).min(width);
                let mut sum = [0u64; 3];
                let mut weight = 0u64;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let at = (y * width + x) * 4;
                        let alpha = u64::from(rgba[at + 3]);
                        if alpha == 0 {
                            continue;
                        }
                        sum[0] += u64::from(rgba[at]) * alpha;
                        sum[1] += u64::from(rgba[at + 1]) * alpha;
                        sum[2] += u64::from(rgba[at + 2]) * alpha;
                        weight += alpha;
                    }
                }
                let rgb = if weight > 0 {
                    [
                        ((sum[0] + weight / 2) / weight).min(255) as u8,
                        ((sum[1] + weight / 2) / weight).min(255) as u8,
                        ((sum[2] + weight / 2) / weight).min(255) as u8,
                    ]
                } else {
                    [128, 128, 128]
                };
                cells[gy * n + gx] = if grid_size == 1 {
                    rgb
                } else {
                    [
                        dequantize_5bit(quantize_5bit(rgb[0])),
                        dequantize_5bit(quantize_5bit(rgb[1])),
                        dequantize_5bit(quantize_5bit(rgb[2])),
                    ]
                };
            }
        }

        let field = Self {
            grid_size,
            bits_per_pixel,
            feedback_q8,
            gap_lightness_q8,
            raw_8bit_cells: grid_size == 1,
            cells,
            gap_switch_offsets,
        };
        field.validate()?;
        Ok(field)
    }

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

fn pack_words(bytes: &[u8], bits_per_pixel: u32) -> Vec<u32> {
    let mask = (1u64 << bits_per_pixel) - 1;
    let mut words = Vec::with_capacity(bytes.len().saturating_mul(8).div_ceil(bits_per_pixel as usize));
    let mut acc = 0u64;
    let mut acc_bits = 0u32;
    for &byte in bytes {
        acc = (acc << 8) | u64::from(byte);
        acc_bits += 8;
        while acc_bits >= bits_per_pixel {
            words.push(((acc >> (acc_bits - bits_per_pixel)) & mask) as u32);
            acc_bits -= bits_per_pixel;
            acc &= (1u64 << acc_bits) - 1;
        }
    }
    if acc_bits > 0 {
        words.push(((acc << (bits_per_pixel - acc_bits)) & mask) as u32);
    }
    words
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

/// Encodes `bytes` into `toned-v3` RGBA pixels using `field` over raster pixel
/// coordinates `coords[i] = (x, y)` on a `width × height` canvas.
///
/// Supports truncated `coords` (fewer placed pixels than the payload needs) for
/// overflow diagnostics, matching [`crate::clock::encode_toned_clock`].
pub fn encode_toned_field(
    bytes: &[u8],
    field: &ToneField,
    coords: &[(usize, usize)],
    width: usize,
    height: usize,
) -> Result<Vec<u8>> {
    field.validate()?;
    let needed = field.pixel_count(bytes.len());
    if coords.len() > needed {
        bail!(
            "{} pixel coordinates given for a payload of {needed} pixels",
            coords.len()
        );
    }
    let (span_r, span_g, span_b) = tone_field_spans(field.bits_per_pixel)?;
    let feedback = i32::from(field.feedback_q8);
    let words = pack_words(bytes, field.bits_per_pixel);
    let mut rgba = vec![0u8; coords.len() * 4];
    let mut err = [0i32; 3];

    for (pixel_index, (&(x, y), &word)) in coords.iter().zip(&words).enumerate() {
        let bg = field.effective_bg(pixel_index, x, y, width, height);
        let target_r = (bg[0] - ((err[0] * feedback) >> 8)).clamp(0, 255);
        let target_g = (bg[1] - ((err[1] * feedback) >> 8)).clamp(0, 255);
        let target_b = (bg[2] - ((err[2] * feedback) >> 8)).clamp(0, 255);

        let w = word as i32;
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

    Ok(rgba)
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
    fn round_trips_continuous_field_across_bpps_and_gaps() {
        // Synthetic 576x576 gradient with pure black, pure white, and vivid colour
        let (w, h) = (64, 64);
        let mut art = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let at = (y * w + x) * 4;
                art[at] = (x * 4) as u8;
                art[at + 1] = (y * 4) as u8;
                art[at + 2] = if x < 16 { 0 } else if x > 48 { 255 } else { 180 };
                art[at + 3] = 255;
            }
        }
        let payload: Vec<u8> = (0..1027).map(|i| ((i * 73 + 19) & 0xFF) as u8).collect();
        for bpp in [12u32, 16, 17, 18, 19, 20, 21, 24] {
            let field = ToneField::from_rgba(
                &art,
                w,
                h,
                16,
                bpp,
                TONE_FIELD_DEFAULT_FEEDBACK_Q8,
                32,
                vec![200, 350, 700, 820],
            )
            .unwrap();
            let count = field.pixel_count(payload.len());
            let coords: Vec<(usize, usize)> = (0..count)
                .map(|i| (i % w, (i / w) % h))
                .collect();
            let rgba = encode_toned_field(&payload, &field, &coords, w, h).unwrap();
            let decoded =
                decode_toned_field(&rgba, &field, &coords, w, h, Some(payload.len())).unwrap();
            assert_eq!(decoded, payload, "mismatch at {bpp} bpp");
        }
    }

    #[test]
    fn solid_field_round_trips_on_pure_black_and_pure_white() {
        let payload: Vec<u8> = (0..513).map(|i| ((i * 131 + 7) & 0xFF) as u8).collect();
        for base in [[0, 0, 0], [255, 255, 255], [255, 37, 130]] {
            let field = ToneField::solid(base, 16, TONE_FIELD_DEFAULT_FEEDBACK_Q8, 0, vec![]).unwrap();
            let count = field.pixel_count(payload.len());
            let coords = vec![(0, 0); count];
            let rgba = encode_toned_field(&payload, &field, &coords, 576, 576).unwrap();
            let decoded =
                decode_toned_field(&rgba, &field, &coords, 576, 576, Some(payload.len())).unwrap();
            assert_eq!(decoded, payload);
        }
    }
}
