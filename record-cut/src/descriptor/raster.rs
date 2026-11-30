// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: licence@yl.vin

//! Canonical BRD1 metadata & groove-carrier raster encoding helpers.
//!
//! All non-programme groove bands (lead-in, silent groove, and run-out trailer)
//! carry 6 bits per pixel via self-bootstrapping 2-2-2 RGB-LSB coding: the
//! bottom two bits of each RGB channel store the 6-bit symbol while the upper
//! six bits carry the band's visual colour (continuous tone field, subtle vinyl
//! prominence accent, dither, or neutral grey for untoned records).

use record_descriptor::{
    metadata_byte_capacity_for_pixel_count, metadata_pixel_count_for_byte_length,
    METADATA_BITS_PER_PIXEL,
};

/// Default visual fallback colour when painting metadata bytes in place over
/// a transparent pixel.
pub const DEFAULT_METADATA_BASE_RGB: [u8; 3] = [128, 128, 128];

/// Snaps an 8-bit channel `target` to the nearest value in `0..=255` whose
/// lowest two bits equal `q & 3`.
///
/// Shifts `target` by at most 2 away from the `0`/`255` walls (and at most 3
/// at the extreme endpoints `target == 0, q == 3` or `target == 255, q == 0`).
#[inline]
pub fn snap_channel_2bit(target: u8, q: u8) -> u8 {
    let t = i32::from(target);
    let base = (t & !3) | i32::from(q & 3);
    let mut best = base;
    let mut best_dist = (base - t).abs();
    for cand in [base - 4, base + 4] {
        if (0..=255).contains(&cand) {
            let dist = (cand - t).abs();
            if dist < best_dist {
                best = cand;
                best_dist = dist;
            }
        }
    }
    best as u8
}

/// Encodes a 6-bit metadata symbol `level` (`0..64`) into the bottom two bits
/// of each RGB channel around visual colour `target`:
/// `(R & 3) = (level >> 4) & 3`, `(G & 3) = (level >> 2) & 3`, `(B & 3) = level & 3`.
#[inline]
pub fn metadata_rgb_for_level(target: [u8; 3], level: u32) -> [u8; 3] {
    [
        snap_channel_2bit(target[0], ((level >> 4) & 3) as u8),
        snap_channel_2bit(target[1], ((level >> 2) & 3) as u8),
        snap_channel_2bit(target[2], (level & 3) as u8),
    ]
}

/// Paints `bytes` along `indices` using 6-bit 2-2-2 RGB-LSB coding, packing
/// [`METADATA_BITS_PER_PIXEL`] bits MSB-first into every pixel to match
/// [`record_descriptor::metadata_bytes_from_rgba`].
///
/// For each written pixel, `target_rgb(seq_index, pixel_index, current_rgba)`
/// returns the desired visual `[r, g, b]` colour; each channel is snapped by at
/// most ±2 (up to 3 at 0/255 endpoints) to carry its 2 data bits.
///
/// Returns the number of pixels written.
pub fn paint_metadata_bytes_with<F>(
    data: &mut [u8],
    indices: &[usize],
    bytes: &[u8],
    mut target_rgb: F,
) -> usize
where
    F: FnMut(usize, usize, [u8; 4]) -> [u8; 3],
{
    let byte_count = bytes
        .len()
        .min(metadata_byte_capacity_for_pixel_count(indices.len()));
    let pixel_count = metadata_pixel_count_for_byte_length(byte_count);
    let bits = METADATA_BITS_PER_PIXEL;
    let mask = (1u32 << bits) - 1;

    let mut written = 0usize;
    let mut acc = 0u32;
    let mut acc_bits = 0u32;

    let mut put = |level: u32, written: &mut usize| {
        if *written >= pixel_count {
            return;
        }
        let seq_index = *written;
        let pixel_index = indices[seq_index];
        *written += 1;
        let Some(rgba_index) = pixel_index.checked_mul(4) else {
            return;
        };
        if rgba_index + 3 >= data.len() {
            return;
        }
        let current = [
            data[rgba_index],
            data[rgba_index + 1],
            data[rgba_index + 2],
            data[rgba_index + 3],
        ];
        let target = target_rgb(seq_index, pixel_index, current);
        let encoded = metadata_rgb_for_level(target, level);
        data[rgba_index] = encoded[0];
        data[rgba_index + 1] = encoded[1];
        data[rgba_index + 2] = encoded[2];
        data[rgba_index + 3] = 255;
    };

    for &byte in bytes.iter().take(byte_count) {
        acc = (acc << 8) | byte as u32;
        acc_bits += 8;
        while acc_bits >= bits {
            put((acc >> (acc_bits - bits)) & mask, &mut written);
            acc_bits -= bits;
            acc &= (1 << acc_bits) - 1;
        }
    }

    // The tail byte rarely lands on a pixel boundary; pad the last pixel out
    // with zero bits so the reader's accumulator sees the same bits back.
    if acc_bits > 0 {
        put((acc << (bits - acc_bits)) & mask, &mut written);
    }

    written
}

/// Paints `bytes` in place along `indices` using 6-bit 2-2-2 RGB-LSB coding,
/// preserving each already-painted pixel's visual colour (shifting each RGB
/// channel by at most ±2). Transparent pixels fall back to neutral mid-grey.
///
/// This allows descriptor rewrites and sidecar embeds on lead-in, silent
/// groove, and run-out bands to keep the record's exact continuous artwork
/// toning, vinyl prominence, and dither intact without needing the original
/// artwork.
pub fn paint_metadata_bytes_in_place(data: &mut [u8], indices: &[usize], bytes: &[u8]) -> usize {
    paint_metadata_bytes_with(data, indices, bytes, |_seq, _pixel, current| {
        if current[3] != 0 {
            [current[0], current[1], current[2]]
        } else {
            DEFAULT_METADATA_BASE_RGB
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use record_descriptor::{metadata_level_from_rgb, METADATA_LEVELS};

    #[test]
    fn every_level_round_trips_through_2bit_rgb_lsb_across_the_gamut() {
        let targets = [
            [0, 0, 0],
            [1, 2, 3],
            [64, 128, 192],
            [128, 128, 128],
            [255, 37, 130],
            [252, 253, 254],
            [255, 255, 255],
        ];
        for target in targets {
            for level in 0..METADATA_LEVELS {
                let rgb = metadata_rgb_for_level(target, level);
                assert_eq!(
                    metadata_level_from_rgb(rgb[0], rgb[1], rgb[2]),
                    level,
                    "target={target:?} level={level} painted as {rgb:?} did not read back"
                );
                for ch in 0..3 {
                    let delta = (i32::from(rgb[ch]) - i32::from(target[ch])).abs();
                    let max_delta = if target[ch] <= 1 || target[ch] >= 254 { 3 } else { 2 };
                    assert!(
                        delta <= max_delta,
                        "channel {ch} shifted by {delta} > {max_delta} for target={target:?} level={level}"
                    );
                }
            }
        }
    }
}
