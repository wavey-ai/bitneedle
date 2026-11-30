// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: licence@yl.vin

//! Visual toning, vinyl-prominence shaping, and causal blue-noise dithering
//! for non-programme groove bands (lead-in, silent groove, and run-out/lock).
//!
//! Because all non-programme groove bands carry data via self-bootstrapping
//! 6-bit 2-2-2 RGB-LSB coding (`record_cut::descriptor::paint_metadata_bytes_with`),
//! written descriptor pixels and empty carrier pixels share one continuous
//! colour + blue-noise dither pipeline with zero transition seam.

use record_cut::descriptor::paint_metadata_bytes_with;

/// Visual colour source for a non-programme groove band.
#[derive(Clone, Copy)]
pub enum GrooveBandTone<'a> {
    /// Continuous 2D background tone field (`toned-v3`), evaluated at `(x, y)`.
    Field(&'a record_groove::ToneField),
    /// Single uniform RGB tone (`toned-v1` or explicit `runOutToneColor`).
    Solid([u8; 3]),
    /// Untoned (`rgb`) record: neutral mid-grey vinyl groove.
    Untoned,
}

/// Visual role of a non-programme groove band.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GrooveBandStyle {
    /// Outer lead-in spiral: subtly accented above the play groove so the rim
    /// reads like a physical vinyl lead-in catching light.
    LeadIn,
    /// Inner run-out spiral and locked groove: subtly accented like real dead
    /// wax while still following the artwork tone.
    RunOut,
    /// Silent groove continuing directly out of the programme: unaccented so
    /// it transitions seamlessly from the play groove, with matching grain.
    SilentGroove,
}

const UNTONED_MID_GREY: [u8; 3] = [128, 128, 128];
const DEFAULT_BLUE_NOISE_FEEDBACK_Q8: i32 = 168;
const ACCENT_DITHER_AMP: i32 = 16;
const SILENT_DITHER_AMP_MIN: i32 = 14;
const SILENT_DITHER_AMP_MAX: i32 = 22;
const BLUE_NOISE_ERR_CLAMP: i32 = 64;

/// Applies a subtle physical-vinyl contrast accent for framing bands (lead-in
/// and run-out) so they read slightly more clearly than the play groove without
/// turning into a harsh grey stripe:
///
/// - Gently desaturates by 12% for a subtle cut-vinyl sheen while staying true
///   to the artwork's hue.
/// - Lifts dark/mid artwork by up to +14% toward white, and smoothly crosses
///   over around luma ~0.68 to dip very bright/white artwork by up to -14%
///   toward dark so the groove stays legible on bright covers too.
pub fn accent_vinyl_groove(bg: [u8; 3]) -> [u8; 3] {
    let r = f64::from(bg[0]);
    let g = f64::from(bg[1]);
    let b = f64::from(bg[2]);
    let luma = (0.299 * r + 0.587 * g + 0.114 * b) / 255.0;
    let gray = luma * 255.0;

    let desat = 0.12;
    let sr = r + (gray - r) * desat;
    let sg = g + (gray - g) * desat;
    let sb = b + (gray - b) * desat;

    let bright = ((luma - 0.58) / 0.24).clamp(0.0, 1.0);
    let smooth = bright * bright * (3.0 - 2.0 * bright);
    let lift = 0.14 * (1.0 - smooth);
    let dip = 0.14 * smooth;

    let shape = |c: f64| -> u8 {
        (c * (1.0 - dip) + (255.0 - c) * lift)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [shape(sr), shape(sg), shape(sb)]
}

fn sample_band_base(
    tone: GrooveBandTone<'_>,
    style: GrooveBandStyle,
    pixel_index: usize,
    width: usize,
    height: usize,
) -> [u8; 3] {
    match tone {
        GrooveBandTone::Untoned => UNTONED_MID_GREY,
        GrooveBandTone::Solid(rgb) => match style {
            GrooveBandStyle::LeadIn | GrooveBandStyle::RunOut => accent_vinyl_groove(rgb),
            GrooveBandStyle::SilentGroove => rgb,
        },
        GrooveBandTone::Field(field) => {
            let bg = field.sample_bg(pixel_index % width, pixel_index / width, width, height);
            let rgb = [bg[0] as u8, bg[1] as u8, bg[2] as u8];
            match style {
                GrooveBandStyle::LeadIn | GrooveBandStyle::RunOut => accent_vinyl_groove(rgb),
                GrooveBandStyle::SilentGroove => rgb,
            }
        }
    }
}

fn dither_params(tone: GrooveBandTone<'_>, style: GrooveBandStyle) -> (i32, i32, bool) {
    let monochrome = matches!(tone, GrooveBandTone::Untoned);
    let feedback_q8 = match tone {
        GrooveBandTone::Field(field) => i32::from(field.feedback_q8),
        GrooveBandTone::Solid(_) | GrooveBandTone::Untoned => DEFAULT_BLUE_NOISE_FEEDBACK_Q8,
    };
    let amp = match style {
        GrooveBandStyle::LeadIn | GrooveBandStyle::RunOut => ACCENT_DITHER_AMP,
        GrooveBandStyle::SilentGroove => match tone {
            GrooveBandTone::Field(field) => {
                // Scale gently with the programme groove's bpp so the silent
                // groove matches the play groove's grain density without
                // becoming noisy.
                let extra = field.bits_per_pixel.saturating_sub(16) as i32 * 2;
                (SILENT_DITHER_AMP_MIN + extra).min(SILENT_DITHER_AMP_MAX)
            }
            GrooveBandTone::Solid(_) | GrooveBandTone::Untoned => SILENT_DITHER_AMP_MIN,
        },
    };
    (amp, feedback_q8, monochrome)
}

/// Deterministic causal blue-noise dither generator along a traced spiral.
struct GrooveBlueNoise {
    salt: u64,
    amp: i32,
    feedback_q8: i32,
    monochrome: bool,
    err: [i32; 3],
}

impl GrooveBlueNoise {
    fn new(salt: usize, tone: GrooveBandTone<'_>, style: GrooveBandStyle) -> Self {
        let (amp, feedback_q8, monochrome) = dither_params(tone, style);
        Self {
            salt: salt as u64,
            amp,
            feedback_q8,
            monochrome,
            err: [0; 3],
        }
    }

    fn next_rgb(&mut self, pixel_index: usize, seq: usize, base: [u8; 3]) -> [u8; 3] {
        if self.amp <= 0 {
            return base;
        }
        let span = 2 * self.amp + 1;
        let h = splitmix64(pixel_index as u64, seq as u64, self.salt);
        let j0 = ((h & 0xffff) as i32 % span) - self.amp;
        let jitter = if self.monochrome {
            [j0, j0, j0]
        } else {
            let j1 = (((h >> 16) & 0xffff) as i32 % span) - self.amp;
            let j2 = (((h >> 32) & 0xffff) as i32 % span) - self.amp;
            [j0, j1, j2]
        };

        let mut out = [0u8; 3];
        for ch in 0..3 {
            let b = i32::from(base[ch]);
            let shifted = (b - ((self.err[ch] * self.feedback_q8) >> 8)).clamp(0, 255);
            let value = (shifted + jitter[ch]).clamp(0, 255);
            out[ch] = value as u8;
            self.err[ch] = (value - b).clamp(-BLUE_NOISE_ERR_CLAMP, BLUE_NOISE_ERR_CLAMP);
        }
        out
    }
}

/// Paints an entire non-programme groove band: `bytes` at the front using
/// 6-bit 2-2-2 RGB-LSB coding, followed by empty carrier pixels continuing the
/// exact same continuous tone, vinyl prominence, and causal blue-noise dither
/// with zero seam.
///
/// Returns the number of data-carrying pixels written.
#[allow(clippy::too_many_arguments)]
pub fn paint_groove_band_with_bytes(
    data: &mut [u8],
    width: usize,
    height: usize,
    indices: &[usize],
    bytes: &[u8],
    tone: GrooveBandTone<'_>,
    style: GrooveBandStyle,
    salt: usize,
) -> usize {
    let mut dither = GrooveBlueNoise::new(salt, tone, style);

    let written = if bytes.is_empty() {
        0
    } else {
        paint_metadata_bytes_with(data, indices, bytes, |seq, pixel_index, _current| {
            let base = sample_band_base(tone, style, pixel_index, width, height);
            dither.next_rgb(pixel_index, seq, base)
        })
    };

    for (seq, &pixel_index) in indices.iter().enumerate().skip(written) {
        let Some(rgba_index) = pixel_index.checked_mul(4) else {
            continue;
        };
        if rgba_index + 3 >= data.len() {
            continue;
        }
        let base = sample_band_base(tone, style, pixel_index, width, height);
        let rgb = dither.next_rgb(pixel_index, seq, base);
        data[rgba_index] = rgb[0];
        data[rgba_index + 1] = rgb[1];
        data[rgba_index + 2] = rgb[2];
        data[rgba_index + 3] = 255;
    }

    written
}

/// Paints an empty groove carrier band (silent groove, unused run-out/lock, or
/// groove bridge) using continuous toning and causal blue-noise dither.
#[allow(clippy::too_many_arguments)]
pub fn paint_empty_groove_band(
    data: &mut [u8],
    width: usize,
    height: usize,
    indices: &[usize],
    tone: GrooveBandTone<'_>,
    style: GrooveBandStyle,
    salt: usize,
) {
    let _ = paint_groove_band_with_bytes(data, width, height, indices, &[], tone, style, salt);
}

#[inline]
fn splitmix64(pixel_index: u64, seq: u64, salt: u64) -> u64 {
    let mut value = pixel_index;
    value ^= seq.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    value ^= salt.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^= value >> 31;
    value
}
