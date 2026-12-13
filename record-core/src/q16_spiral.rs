// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Cross-platform deterministic integer spiral tracer (`Q16.16` coordinates +
//! `Q1.24` 257-entry quarter-wave cosine lookup table).
//!
//! Every intermediate product stays strictly below `3.5e14 << 2^53`, so native
//! Rust (`x86_64`, `aarch64`), `wasm32`, and plain IEEE-754 JavaScript `Number`
//! arithmetic produce identical pixel chains bit-for-bit.

use crate::{SpiralFamily, VariPitchPlacement};
use std::f64::consts::PI;

/// `1.0` in `Q16.16` fixed-point (`65,536`).
pub const Q16_ONE: i64 = 1 << 16;
/// `0.5` in `Q16.16` fixed-point (`32,768`).
pub const Q16_HALF: i64 = 1 << 15;
/// `1.0` full revolution in `Q24` turn units (`16,777,216`).
pub const TURN_Q24_ONE: i64 = 1 << 24;
/// `0.5` in `Q24` (`8,388,608`).
pub const TURN_Q24_HALF: i64 = 1 << 23;
/// Canonical 12 o'clock start angle (`90° = 1/4 turn`) in `Q24` turn units.
pub const DEFAULT_START_TURN_Q24: i64 = 1 << 22;
/// `2 * pi` in `Q16.16` (`round(2 * pi * 65536) = 411,775`).
pub const TWO_PI_Q16: i64 = 411_775;
/// Maximum vari-pitch modulation depth in `Q0.16` (`round(0.45 * 65536) = 29,491`).
pub const VARI_PITCH_MAX_DEPTH_Q16: i64 = 29_491;
/// Maximum vari-pitch rational waveshaper gain in `Q16.16` (`3.5 * 65536 = 229,376`).
const VARI_PITCH_MAX_SHAPE_Q16: i64 = 229_376;

/// Frozen 257-entry quarter-wave cosine table in `Q1.24` (`round(cos(k * pi / 512) * 2^24)`
/// for `k = 0..=256`).
pub const COS_Q24: [i32; 257] = [
    16777216, 16776900, 16775953, 16774374, 16772163, 16769321, 16765847, 16761743,
    16757007, 16751640, 16745643, 16739015, 16731757, 16723869, 16715352, 16706205,
    16696429, 16686025, 16674992, 16663331, 16651044, 16638129, 16624588, 16610420,
    16595628, 16580211, 16564169, 16547504, 16530216, 16512305, 16493773, 16474620,
    16454846, 16434454, 16413442, 16391812, 16369565, 16346702, 16323224, 16299131,
    16274424, 16249104, 16223173, 16196631, 16169479, 16141719, 16113350, 16084375,
    16054795, 16024610, 15993821, 15962431, 15930439, 15897848, 15864658, 15830871,
    15796488, 15761510, 15725939, 15689776, 15653022, 15615678, 15577747, 15539229,
    15500126, 15460440, 15420172, 15379323, 15337895, 15295889, 15253308, 15210152,
    15166424, 15122124, 15077256, 15031819, 14985817, 14939251, 14892122, 14844432,
    14796184, 14747378, 14698017, 14648103, 14597637, 14546622, 14495059, 14442951,
    14390298, 14337104, 14283370, 14229098, 14174291, 14118950, 14063077, 14006675,
    13949745, 13892291, 13834313, 13775814, 13716797, 13657263, 13597215, 13536656,
    13475586, 13414009, 13351928, 13289343, 13226258, 13162675, 13098597, 13034026,
    12968963, 12903413, 12837376, 12770857, 12703856, 12636378, 12568423, 12499995,
    12431097, 12361731, 12291899, 12221604, 12150850, 12079638, 12007971, 11935852,
    11863283, 11790268, 11716809, 11642909, 11568571, 11493797, 11418590, 11342953,
    11266890, 11190402, 11113493, 11036165, 10958422, 10880266, 10801701, 10722729,
    10643353, 10563577, 10483403, 10402834, 10321873, 10240524, 10158790, 10076672,
    9994176, 9911303, 9828057, 9744441, 9660458, 9576112, 9491405, 9406340,
    9320922, 9235152, 9149035, 9062573, 8975771, 8888630, 8801154, 8713348,
    8625213, 8536753, 8447972, 8358873, 8269459, 8179734, 8089701, 7999364,
    7908725, 7817788, 7726557, 7635036, 7543226, 7451133, 7358759, 7266109,
    7173184, 7079990, 6986529, 6892805, 6798821, 6704582, 6610090, 6515349,
    6420363, 6325135, 6229669, 6133968, 6038037, 5941878, 5845495, 5748893,
    5652074, 5555042, 5457801, 5360355, 5262706, 5164860, 5066819, 4968587,
    4870169, 4771567, 4672785, 4573827, 4474698, 4375399, 4275936, 4176312,
    4076531, 3976596, 3876512, 3776281, 3675909, 3575398, 3474752, 3373976,
    3273072, 3172046, 3070900, 2969638, 2868265, 2766783, 2665197, 2563511,
    2461729, 2359854, 2257890, 2155841, 2053710, 1951503, 1849222, 1746871,
    1644455, 1541976, 1439440, 1336849, 1234209, 1131521, 1028791, 926023,
    823219, 720384, 617523, 514638, 411733, 308814, 205882, 102943,
    0,
];

/// Exact integer square root `floor(sqrt(n))` using bit-by-bit shift arithmetic.
#[inline]
pub const fn isqrt_u64(mut n: u64) -> u64 {
    let mut res = 0u64;
    let mut bit = 1u64 << 62;
    while bit > n {
        bit >>= 2;
    }
    while bit != 0 {
        if n >= res + bit {
            n -= res + bit;
            res = (res >> 1) + bit;
        } else {
            res >>= 1;
        }
        bit >>= 2;
    }
    res
}

#[inline]
fn interp_quarter_cos_q24(v: u32) -> i32 {
    if v >= 16_384 {
        return 0;
    }
    let idx = (v >> 6) as usize;
    let frac = (v & 63) as i64;
    let c0 = COS_Q24[idx] as i64;
    let c1 = COS_Q24[idx + 1] as i64;
    (((c0 * (64 - frac)) + (c1 * frac) + 32) >> 6) as i32
}

/// Evaluates `cos(2 * pi * turn_q16 / 65536)` in `Q1.24` (`-16_777_216..=16_777_216`).
#[inline]
pub fn cos_turn_q16_to_q24(turn_q16: i64) -> i32 {
    let u = (turn_q16.rem_euclid(65_536)) as u32;
    match u >> 14 {
        0 => interp_quarter_cos_q24(u),
        1 => -interp_quarter_cos_q24(32_768 - u),
        2 => -interp_quarter_cos_q24(u - 32_768),
        _ => interp_quarter_cos_q24(65_536 - u),
    }
}

/// Evaluates `sin(2 * pi * turn_q16 / 65536)` in `Q1.24` (`-16_777_216..=16_777_216`).
#[inline]
pub fn sin_turn_q16_to_q24(turn_q16: i64) -> i32 {
    cos_turn_q16_to_q24(turn_q16 - 16_384)
}

/// Evaluates `(cos, sin)` at `angle_turn_q24` (`16_777_216 = 1 full revolution`).
#[inline]
pub fn cos_sin_turn_q24(angle_turn_q24: i64) -> (i32, i32) {
    let turn_q16 = (angle_turn_q24 + 128) >> 8;
    (
        cos_turn_q16_to_q24(turn_q16),
        sin_turn_q16_to_q24(turn_q16),
    )
}

/// Converts a spiral `b_value` (pixels per radian) into `Q16.16` radial descent
/// per full revolution (`turn_separation_px * 65536`).
#[inline]
pub fn b_value_to_pitch_per_turn_q16(b_value: f64) -> u32 {
    if !b_value.is_finite() || b_value <= 0.0 {
        return 1;
    }
    let scaled = (b_value * (2.0 * PI) * (Q16_ONE as f64)).round();
    scaled.clamp(1.0, u32::MAX as f64) as u32
}

/// Converts a `Q16.16` radial descent per full revolution back into `b_value`
/// (pixels per radian). Round-tripping through [`b_value_to_pitch_per_turn_q16`]
/// is bit-exact for every `u32`.
#[inline]
pub fn pitch_per_turn_q16_to_b_value(pitch_per_turn_q16: u32) -> f64 {
    (f64::from(pitch_per_turn_q16.max(1)) / (Q16_ONE as f64)) / (2.0 * PI)
}

/// Converts an angle in radians to `Q24` turn units (`16_777_216 = 2 * pi`),
/// mapping `PI / 2` (`DEFAULT_START_ANGLE`) to exact `4_194_304`.
#[inline]
pub fn radians_to_turn_q24(angle_rad: f64) -> i64 {
    if (angle_rad - (PI / 2.0)).abs() < 1e-12 {
        DEFAULT_START_TURN_Q24
    } else {
        ((angle_rad / (2.0 * PI)) * (TURN_Q24_ONE as f64)).round() as i64
    }
}

/// Converts `Q24` turn units back to radians.
#[inline]
pub fn turn_q24_to_radians(angle_turn_q24: i64) -> f64 {
    (angle_turn_q24 as f64 / (TURN_Q24_ONE as f64)) * (2.0 * PI)
}

/// Converts a floating-point pixel radius to `Q16.16` pixels.
#[inline]
pub fn px_to_q16(px: f64) -> i64 {
    (px * (Q16_ONE as f64)).round() as i64
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
fn draw_u16(state: &mut u64) -> i64 {
    (splitmix64(state) >> 48) as i64
}

/// Normalized rational soft-clip waveshaper in `Q16.16`:
/// `f(x) = x * (1 + shape) / (1 + shape * |x|)`.
/// Maps `[-65536, 65536]` -> `[-65536, 65536]` monotonically using integer arithmetic.
#[inline]
pub fn rational_waveshape_q16(wave_q16: i64, shape_q16: i64) -> i64 {
    if shape_q16 <= 0 {
        return wave_q16.clamp(-Q16_ONE, Q16_ONE);
    }
    let x = wave_q16.clamp(-Q16_ONE, Q16_ONE);
    let num = x * (Q16_ONE + shape_q16);
    let den = Q16_ONE + ((shape_q16 * x.abs()) >> 16);
    (num / den.max(1)).clamp(-Q16_ONE, Q16_ONE)
}

/// Pure-integer vari-pitch modulator parameters derived from a seed and fixed-point fields.
#[derive(Debug, Clone)]
pub struct IntegerVariPitch {
    pub depth_q16: i64,
    pub period_1_turns_q16: i64,
    pub period_2_turns_q16: i64,
    pub phase_1_q16: i64,
    pub phase_2_q16: i64,
    pub weight_1_q16: i64,
    pub weight_2_q16: i64,
    pub shape_q16: i64,
    pub placement: VariPitchPlacement,
    pub fire_q16: i64,
    pub fire_period_turns_q16: i64,
    pub fire_phase_q16: i64,
    pub aura_width_q16: i64,
    pub sweep_turns_q16: i64,
}

impl IntegerVariPitch {
    pub fn from_family(
        family: &SpiralFamily,
        outer_q16: i64,
        inner_q16: i64,
        base_pitch_per_turn_q16: i64,
    ) -> Option<Self> {
        let SpiralFamily::VariPitch {
            depth,
            seed,
            definition,
            sheen: _,
            placement,
            fire,
            tuning,
        } = family
        else {
            return None;
        };

        let depth_q16 = ((*depth * (Q16_ONE as f64)).round() as i64).clamp(0, VARI_PITCH_MAX_DEPTH_Q16);
        let fire_q16 = ((*fire * (Q16_ONE as f64)).round() as i64)
            .clamp(0, (VARI_PITCH_MAX_DEPTH_Q16 - depth_q16).max(0));
        let def_q16 = ((*definition * (Q16_ONE as f64)).round() as i64).clamp(0, Q16_ONE);
        let shape_q16 = (VARI_PITCH_MAX_SHAPE_Q16 * def_q16 + Q16_HALF) >> 16;

        let span_q16 = (outer_q16 - inner_q16).max(0);
        let sweep_turns_q16 = ((span_q16 * Q16_ONE) / base_pitch_per_turn_q16.max(1)).max(Q16_ONE);

        // Quantize tuning to wire Q8.8 / Q0.16 integers so memory and wire match bit-for-bit.
        let wave1_q8 = ((tuning.wave_one_cycles * 256.0).round() as i64).clamp(26, 15_360);
        let wave2_q8 = ((tuning.wave_two_cycles * 256.0).round() as i64).clamp(26, 15_360);
        let balance_q16 = ((tuning.wave_balance * (Q16_ONE as f64)).round() as i64).clamp(0, Q16_ONE);
        let aura_width_q16 =
            ((tuning.aura_width * (Q16_ONE as f64)).round() as i64).clamp(3_277, 58_982);
        let fire_cycles_q8 = ((tuning.fire_cycles * 256.0).round() as i64).clamp(128, 30_720);

        let mut character = *seed >> 32;
        let p1_base = draw_u16(&mut character);
        let p2_base = draw_u16(&mut character);
        // 0.92 + 0.16 * u in Q16: 60293 + ((10486 * u) >> 16)
        let c1_bend_q16 = 60_293 + ((10_486 * draw_u16(&mut character)) >> 16);
        let c2_bend_q16 = 60_293 + ((10_486 * draw_u16(&mut character)) >> 16);
        let cycles_1_q16 = ((wave1_q8 << 8) * c1_bend_q16) >> 16;
        let cycles_2_q16 = ((wave2_q8 << 8) * c2_bend_q16) >> 16;

        let mut micro = (*seed & 0xFFFF_FFFF) | 0x5EED_0000_0000_0000;
        // 1.0 ± 0.02 in Q16: 65536 + (((u - 32768) * 2621) >> 16)
        let j1_q16 = Q16_ONE + (((draw_u16(&mut micro) - Q16_HALF) * 2_621) >> 16);
        let j2_q16 = Q16_ONE + (((draw_u16(&mut micro) - Q16_HALF) * 2_621) >> 16);
        // ±0.05 rad (~±0.008 turn = ±522 Q16 turn units)
        let d1_q16 = ((draw_u16(&mut micro) - Q16_HALF) * 1_044) >> 16;
        let d2_q16 = ((draw_u16(&mut micro) - Q16_HALF) * 1_044) >> 16;

        // Consume dither_phase slot from character PRNG to preserve seed stream positions.
        let _unused_dither_phase = draw_u16(&mut character);
        let fire_jitter_q16 = Q16_ONE + (((draw_u16(&mut character) - Q16_HALF) * 2_621) >> 16);
        let fire_phase_q16 = draw_u16(&mut character);

        // Floors: 2.3 turns = 150,733 Q16; 3.7 turns = 242,483 Q16.
        let raw_p1 = (((sweep_turns_q16 * Q16_ONE) / cycles_1_q16.max(1)) * j1_q16) >> 16;
        let raw_p2 = (((sweep_turns_q16 * Q16_ONE) / cycles_2_q16.max(1)) * j2_q16) >> 16;
        let fire_base = ((sweep_turns_q16 * 256) / fire_cycles_q8.max(1)).max(150_733);
        let fire_period_turns_q16 = ((fire_base * fire_jitter_q16) >> 16).max(150_733);

        Some(Self {
            depth_q16,
            period_1_turns_q16: raw_p1.max(150_733),
            period_2_turns_q16: raw_p2.max(242_483),
            phase_1_q16: (p1_base + d1_q16).rem_euclid(Q16_ONE),
            phase_2_q16: (p2_base + d2_q16).rem_euclid(Q16_ONE),
            weight_1_q16: balance_q16,
            weight_2_q16: Q16_ONE - balance_q16,
            shape_q16,
            placement: *placement,
            fire_q16,
            fire_period_turns_q16,
            fire_phase_q16,
            aura_width_q16,
            sweep_turns_q16,
        })
    }

    /// Evaluates local pitch factor in `Q16.16` (`65,536 = 1.0x`) at `swept_turn_q24`.
    #[inline]
    pub fn pitch_factor_q16(&self, swept_turn_q24: i64) -> i64 {
        let swept_turn_q16 = swept_turn_q24 >> 8;
        let arg1_q16 = ((swept_turn_q16 * Q16_ONE) / self.period_1_turns_q16) + self.phase_1_q16;
        let arg2_q16 = ((swept_turn_q16 * Q16_ONE) / self.period_2_turns_q16) + self.phase_2_q16;
        let s1_q16 = (sin_turn_q16_to_q24(arg1_q16) as i64) >> 8;
        let s2_q16 = (sin_turn_q16_to_q24(arg2_q16) as i64) >> 8;
        let combined_q16 = ((self.weight_1_q16 * s1_q16) + (self.weight_2_q16 * s2_q16)) >> 16;
        let wave_q16 = rational_waveshape_q16(combined_q16, self.shape_q16);

        let mut fire_term_q16 = 0i64;
        if self.fire_q16 > 0 && self.placement != VariPitchPlacement::Even {
            let toward_q16 = ((swept_turn_q16 * Q16_ONE) / self.sweep_turns_q16).clamp(0, Q16_ONE);
            let w_q16 = self.aura_width_q16.max(1);
            let w_1_5_q16 = (w_q16 * 3) >> 1;
            let rise_q16 = match self.placement {
                VariPitchPlacement::Even => 0,
                VariPitchPlacement::Inner => {
                    (((toward_q16 - (Q16_ONE - w_1_5_q16)) * Q16_ONE) / w_q16).clamp(0, Q16_ONE)
                }
                VariPitchPlacement::Outer => {
                    (((w_1_5_q16 - toward_q16) * Q16_ONE) / w_q16).clamp(0, Q16_ONE)
                }
            };
            let rise2_q16 = (rise_q16 * rise_q16) >> 16;
            let smooth_q16 = (rise2_q16 * (3 * Q16_ONE - 2 * rise_q16)) >> 16;
            let f_arg_q16 =
                ((swept_turn_q16 * Q16_ONE) / self.fire_period_turns_q16) + self.fire_phase_q16;
            let f_sin_q16 = (sin_turn_q16_to_q24(f_arg_q16) as i64) >> 8;
            let f_wave_q16 = rational_waveshape_q16(f_sin_q16, self.shape_q16);
            let aura_fire_q16 = (self.fire_q16 * smooth_q16) >> 16;
            fire_term_q16 = (aura_fire_q16 * f_wave_q16) >> 16;
        }

        (Q16_ONE + ((self.depth_q16 * wave_q16) >> 16) + fire_term_q16).max(4_096)
    }
}

/// Pure-integer audio-loudness vari-pitch modulator with automatic headroom clamping.
#[derive(Debug, Clone)]
pub struct IntegerLoudnessVariPitch {
    pub eff_depth_q16: i64,
    pub mean_c_q12: i64,
    pub contour: Vec<u8>,
}

impl IntegerLoudnessVariPitch {
    pub fn from_family(
        family: &SpiralFamily,
        base_pitch_per_turn_q16: i64,
    ) -> Option<Self> {
        let SpiralFamily::LoudnessVariPitch { depth, contour } = family else {
            return None;
        };
        if contour.is_empty() {
            return Some(Self {
                eff_depth_q16: 0,
                mean_c_q12: 0,
                contour: Vec::new(),
            });
        }
        let req_depth_q16 =
            ((*depth * (Q16_ONE as f64)).round() as i64).clamp(0, VARI_PITCH_MAX_DEPTH_Q16);
        // Minimum centre-to-centre turn separation is 1.0 px (65,536 Q16).
        // When a max-duration side fills down to 1.0 px/turn, max_safe_q16 == 0,
        // preserving 100% of maximum audio capacity.
        let headroom_q16 = (base_pitch_per_turn_q16 - Q16_ONE).max(0);
        let max_safe_q16 = ((headroom_q16 * Q16_ONE) / base_pitch_per_turn_q16.max(1))
            .min(VARI_PITCH_MAX_DEPTH_Q16);
        let eff_depth_q16 = req_depth_q16.min(max_safe_q16);

        let sum_q12: i64 = contour.iter().map(|&v| (i64::from(v.min(15))) << 12).sum();
        let mean_c_q12 = sum_q12 / (contour.len() as i64);

        Some(Self {
            eff_depth_q16,
            mean_c_q12,
            contour: contour.iter().map(|&v| v.min(15)).collect(),
        })
    }

    #[inline]
    pub fn pitch_factor_q16(&self, swept_turn_q24: i64) -> i64 {
        if self.eff_depth_q16 <= 0 || self.contour.is_empty() {
            return Q16_ONE;
        }
        let last = self.contour.len() - 1;
        let turn_idx = ((swept_turn_q24.max(0)) >> 24) as usize;
        let frac_q12 = (swept_turn_q24.max(0) >> 12) & 0xFFF;
        let i0 = turn_idx.min(last);
        let i1 = (turn_idx + 1).min(last);
        let c0_q12 = i64::from(self.contour[i0]) << 12;
        let c1_q12 = i64::from(self.contour[i1]) << 12;
        let c_q12 = ((c0_q12 * (4_096 - frac_q12)) + (c1_q12 * frac_q12)) >> 12;
        // 7.5 in Q12 = 30,720 maps full [0, 15] span around midpoint into [-1, +1] Q16.
        let dev_q16 = (((c_q12 - self.mean_c_q12) * Q16_ONE) / 30_720).clamp(-Q16_ONE, Q16_ONE);
        (Q16_ONE + ((self.eff_depth_q16 * dev_q16) >> 16)).max(Q16_HALF)
    }
}

#[derive(Debug, Clone)]
pub enum IntegerModulator {
    Archimedean,
    VariPitch(IntegerVariPitch),
    Loudness(IntegerLoudnessVariPitch),
}

impl IntegerModulator {
    pub fn from_family(
        family: &SpiralFamily,
        outer_q16: i64,
        inner_q16: i64,
        base_pitch_per_turn_q16: i64,
    ) -> Self {
        match family {
            SpiralFamily::Archimedean => Self::Archimedean,
            SpiralFamily::VariPitch { .. } => IntegerVariPitch::from_family(
                family,
                outer_q16,
                inner_q16,
                base_pitch_per_turn_q16,
            )
            .map_or(Self::Archimedean, Self::VariPitch),
            SpiralFamily::LoudnessVariPitch { .. } => {
                IntegerLoudnessVariPitch::from_family(family, base_pitch_per_turn_q16)
                    .map_or(Self::Archimedean, Self::Loudness)
            }
        }
    }

    #[inline]
    pub fn pitch_factor_q16(&self, swept_turn_q24: i64) -> i64 {
        match self {
            Self::Archimedean => Q16_ONE,
            Self::VariPitch(v) => v.pitch_factor_q16(swept_turn_q24),
            Self::Loudness(l) => l.pitch_factor_q16(swept_turn_q24),
        }
    }
}

/// Emits one pixel at `(radius_q16, angle_turn_q24)` using `round_half_up`
/// integer fixed-point coordinates, first occurrence winning.
#[inline]
pub fn emit_groove_pixel_q16(
    occupied: &mut [u8],
    ordered: &mut Vec<usize>,
    width: usize,
    height: usize,
    radius_q16: i64,
    angle_turn_q24: i64,
) {
    let center_x_q16 = (width as i64) << 15;
    let center_y_q16 = (height as i64) << 15;
    let (cos_q24, sin_q24) = cos_sin_turn_q24(angle_turn_q24);
    let dx_q16 = ((radius_q16 * (cos_q24 as i64)) + TURN_Q24_HALF) >> 24;
    let dy_q16 = ((radius_q16 * (sin_q24 as i64)) + TURN_Q24_HALF) >> 24;
    let x = (center_x_q16 + dx_q16 + Q16_HALF) >> 16;
    let y = (center_y_q16 - dy_q16 + Q16_HALF) >> 16;

    if x >= 0 && x < width as i64 && y >= 0 && y < height as i64 {
        let index = (y as usize) * width + (x as usize);
        if occupied[index] == 0 {
            occupied[index] = 1;
            ordered.push(index);
        }
    }
}

/// Removes redundant 4-connected corner pixels where diagonal neighbours in
/// `ordered[start..]` already touch (`|dx| <= 1 && |dy| <= 1`).
pub fn join_groove_chain(ordered: &mut Vec<usize>, width: usize, start: usize) {
    #[inline]
    fn adjacent(left: usize, right: usize, width: usize) -> bool {
        let lx = (left % width) as i64;
        let ly = (left / width) as i64;
        let rx = (right % width) as i64;
        let ry = (right / width) as i64;
        (lx - rx).abs() <= 1 && (ly - ry).abs() <= 1
    }

    if start >= ordered.len() {
        return;
    }

    let mut kept: Vec<usize> = Vec::with_capacity(ordered.len() - start + 1);
    let protect = if start > 0 {
        kept.push(ordered[start - 1]);
        1
    } else {
        0
    };

    for &pixel in &ordered[start..] {
        kept.push(pixel);
        loop {
            let count = kept.len();
            if count < 3 {
                break;
            }
            let middle = count - 2;
            if middle < protect {
                break;
            }
            if adjacent(kept[count - 3], kept[count - 1], width) {
                kept.remove(middle);
            } else {
                break;
            }
        }
    }

    ordered.truncate(start - protect);
    ordered.extend_from_slice(&kept);
}

/// Computes the deterministic `Q24` turn step for one arc-length step
/// `pixel_gap_q12` (`4,096 = 1.0 px`) at `radius_q16` and `local_pitch_per_turn_q16`.
#[inline]
pub fn arc_step_turn_q24(
    radius_q16: i64,
    local_pitch_per_turn_q16: i64,
    pixel_gap_q12: i64,
) -> i64 {
    let circ_q12 = ((radius_q16.max(0) * TWO_PI_Q16) + Q16_HALF) >> 20;
    let pitch_q12 = (local_pitch_per_turn_q16.max(1) + 8) >> 4;
    let hyp_sq = (circ_q12 * circ_q12 + pitch_q12 * pitch_q12) as u64;
    let arc_q12 = (isqrt_u64(hyp_sq) as i64).max(1);
    ((pixel_gap_q12.max(1) << 24) / arc_q12).max(1)
}

/// Pure-integer groove walk from `start_radius_q16` down to `stop_radius_q16`.
/// Returns `(end_angle_turn_q24, end_radius_q16)`.
#[allow(clippy::too_many_arguments)]
pub fn trace_groove_into_q16<P>(
    occupied: &mut [u8],
    ordered: &mut Vec<usize>,
    width: usize,
    height: usize,
    start_turn_q24: i64,
    clockwise: bool,
    start_radius_q16: i64,
    stop_radius_q16: i64,
    pixel_gap_q12: i64,
    base_pitch_per_turn_q16: i64,
    mut factor_fn: P,
) -> (i64, i64)
where
    P: FnMut(i64, i64) -> i64,
{
    let base_pitch = base_pitch_per_turn_q16.max(1);
    let mut swept_turn_q24 = 0i64;
    let mut eff_turn_q24 = 0i64;
    let mut radius_q16 = start_radius_q16;
    let mut angle_turn_q24 = start_turn_q24;
    let chain_start = ordered.len();

    while radius_q16 >= stop_radius_q16 {
        let factor_q16 = factor_fn(swept_turn_q24, radius_q16).max(1);
        let local_pitch_q16 = ((base_pitch * factor_q16) + Q16_HALF) >> 16;

        emit_groove_pixel_q16(
            occupied,
            ordered,
            width,
            height,
            radius_q16,
            angle_turn_q24,
        );

        let d_turn_q24 = arc_step_turn_q24(radius_q16, local_pitch_q16.max(1), pixel_gap_q12);
        swept_turn_q24 += d_turn_q24;
        eff_turn_q24 += ((d_turn_q24 * factor_q16) + Q16_HALF) >> 16;
        angle_turn_q24 = if clockwise {
            start_turn_q24 - swept_turn_q24
        } else {
            start_turn_q24 + swept_turn_q24
        };

        let turns_whole = eff_turn_q24 >> 24;
        let turns_frac = eff_turn_q24 & 0xFF_FFFF;
        let descent_q16 =
            base_pitch * turns_whole + (((base_pitch * turns_frac) + TURN_Q24_HALF) >> 24);
        radius_q16 = start_radius_q16 - descent_q16;
    }

    join_groove_chain(ordered, width, chain_start);
    (angle_turn_q24, radius_q16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cos_sin_cardinals_are_exact() {
        assert_eq!(cos_sin_turn_q24(0), (16_777_216, 0));
        assert_eq!(cos_sin_turn_q24(DEFAULT_START_TURN_Q24), (0, 16_777_216));
        assert_eq!(cos_sin_turn_q24(DEFAULT_START_TURN_Q24 * 2), (-16_777_216, 0));
        assert_eq!(cos_sin_turn_q24(DEFAULT_START_TURN_Q24 * 3), (0, -16_777_216));
        assert_eq!(cos_sin_turn_q24(TURN_Q24_ONE), (16_777_216, 0));
    }

    #[test]
    fn pitch_per_turn_q16_round_trips_through_b_value_losslessly() {
        for q16 in [1u32, 65_536, 131_072, 176_947, 524_288, 1_048_576] {
            let b = pitch_per_turn_q16_to_b_value(q16);
            assert_eq!(b_value_to_pitch_per_turn_q16(b), q16);
        }
    }

    #[test]
    fn integer_loudness_vari_pitch_preserves_full_side_capacity_at_one_pixel_pitch() {
        let family = SpiralFamily::LoudnessVariPitch {
            depth: 0.40,
            contour: vec![0, 2, 15, 15, 1, 14, 0, 15],
        };
        let mod_tight = IntegerLoudnessVariPitch::from_family(&family, Q16_ONE).unwrap();
        assert_eq!(mod_tight.eff_depth_q16, 0);
        assert_eq!(mod_tight.pitch_factor_q16(TURN_Q24_ONE * 2), Q16_ONE);

        let mod_wide = IntegerLoudnessVariPitch::from_family(&family, Q16_ONE * 2).unwrap();
        assert!(mod_wide.eff_depth_q16 > 0);
        assert!(mod_wide.pitch_factor_q16(0) < Q16_ONE);
        assert!(mod_wide.pitch_factor_q16(TURN_Q24_ONE * 2) > Q16_ONE);
    }
}
