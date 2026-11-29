// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: licence@yl.vin

#![doc = include_str!("../README.md")]

use anyhow::{bail, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

static BALANCED_CACHE: OnceLock<Mutex<BoundedCache<([u8; 3], u64), TonedConfig>>> =
    OnceLock::new();
static PALETTE_CACHE: OnceLock<Mutex<BoundedCache<TonedConfig, Arc<TonedPalette>>>> =
    OnceLock::new();

/// A process-wide cache with a ceiling on it.
///
/// Palettes are deterministic and immutable, so caching them is free as far
/// as correctness goes — but a palette at 16 bits per pixel is 65,536
/// colours in a `Vec` plus the same again in a lookup map, and a record with
/// several tone spans builds one per base tone. Left unbounded that is
/// megabytes of resident memory that never comes back, on a device that has
/// none to spare. Least-recently-used, capped: the working set of a single
/// record is a handful of palettes, and anything past that is a record
/// nobody is looking at any more.
struct BoundedCache<K, V> {
    entries: HashMap<K, (V, u64)>,
    capacity: usize,
    clock: u64,
}

impl<K: std::hash::Hash + Eq + Copy, V: Clone> BoundedCache<K, V> {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            capacity: capacity.max(1),
            clock: 0,
        }
    }

    fn get(&mut self, key: &K) -> Option<V> {
        self.clock = self.clock.wrapping_add(1);
        let clock = self.clock;
        let (value, used) = self.entries.get_mut(key)?;
        *used = clock;
        Some(value.clone())
    }

    fn insert(&mut self, key: K, value: V) {
        self.clock = self.clock.wrapping_add(1);
        if self.entries.len() >= self.capacity && !self.entries.contains_key(&key) {
            if let Some(stalest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| *key)
            {
                self.entries.remove(&stalest);
            }
        }
        self.entries.insert(key, (value, self.clock));
    }
}

/// The cache's lock, recovered rather than propagated.
fn lock<T>(cache: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// How many palettes stay resident.
///
/// Eight was a whole record's worth when a record carried a handful of tone
/// spans. The cache was then sized to a tone clock, which carries a track
/// palette and a gap palette for each pocket. The clock's encoder and decoder
/// now build each pocket's palette for its own pixels and drop it, because a
/// wheel's palettes held together took the browser tab past what an iPhone
/// allows. The spans and the single-tone paths use this cache.
///
/// A palette holds `2^bits_per_pixel` colours at three bytes each, so a
/// twenty-bit palette takes three megabytes, and its reverse index takes eight
/// more once a decoder has used it.
const PALETTE_CACHE_CAPACITY: usize = 64;
/// A balanced configuration takes a few dozen bytes, so this capacity is
/// large. It bounds the growth of the cache.
const BALANCED_CACHE_CAPACITY: usize = 256;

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

/// Rec. 709 luma of a pixel in an RGBA buffer, in the 0.0–255.0 range.
pub fn luma_rec709(data: &[u8], pixel_index: usize) -> f64 {
    let offset = pixel_index * 4;
    0.2126 * data[offset] as f64
        + 0.7152 * data[offset + 1] as f64
        + 0.0722 * data[offset + 2] as f64
}

fn rec709_luma_of(color: [u8; 3]) -> f64 {
    0.2126 * color[0] as f64 + 0.7152 * color[1] as f64 + 0.0722 * color[2] as f64
}

/// Rec. 709 chroma (Cb, Cr) of a colour, signed and centred on 0.
pub fn chroma_rec709(color: [u8; 3]) -> (f64, f64) {
    chroma_rec709_with_luma(color, rec709_luma_of(color))
}

/// [`chroma_rec709`] for a colour whose luma the caller already has. The
/// enumerations below compute luma to decide whether a colour is in the
/// window at all, so recomputing it here was a third of their work.
#[inline]
fn chroma_rec709_with_luma(color: [u8; 3], luma: f64) -> (f64, f64) {
    let cb = (color[2] as f64 - luma) / 1.8556;
    let cr = (color[0] as f64 - luma) / 1.5748;
    (cb, cr)
}

fn chroma_distance(a: [u8; 3], b: [u8; 3]) -> f64 {
    chroma_distance_from(a, rec709_luma_of(a), chroma_rec709(b))
}

/// Chroma distance from `color` to a tone whose chroma is already known —
/// the base tone is fixed for a whole enumeration, so its half of the
/// arithmetic is hoisted out. Same operations in the same order as
/// [`chroma_distance`], so the two agree bit for bit.
#[inline]
fn chroma_distance_from(color: [u8; 3], luma: f64, base_chroma: (f64, f64)) -> f64 {
    let (a_cb, a_cr) = chroma_rec709_with_luma(color, luma);
    let (b_cb, b_cr) = base_chroma;
    ((a_cb - b_cb).powi(2) + (a_cr - b_cr).powi(2)).sqrt()
}

/// How palette colours are ordered (and therefore which `2^bits_per_pixel`
/// subset of the iso-luma candidates carries the data). Both orderings are
/// deterministic, so the same config always rebuilds the same palette and the
/// byte stream decodes exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToneOrdering {
    /// Closest RGB distance to the base tone first.
    #[default]
    BaseProximity,
    /// Closest Rec. 709 chroma (Cb/Cr) distance to the base tone first. This
    /// pulls the palette's average colour toward the base tone's hue instead
    /// of the iso-luma set's centroid (which skews green at high luma).
    ChromaProximity,
}

pub mod span;
pub use span::{decode_toned_spans, encode_toned_spans, ToneRequest, ToneSpan, TonedRender};

pub mod clock;
pub use clock::{
    decode_toned_clock, encode_toned_clock, pixel_angle, pixel_radius, ClockSlot, ToneClock,
    TONE_CLOCK_MAX_CELLS, TONE_CLOCK_MAX_RINGS, TONE_CLOCK_MAX_SLOTS, TONE_CLOCK_MIN_SLOTS,
    TONE_CLOCK_ROTATION_UNITS_PER_TURN, TONE_CLOCK_SPAN_UNITS,
};

pub mod field;
pub use field::{
    decode_toned_field, dequantize_5bit, encode_toned_field, quantize_5bit, tone_field_spans,
    ToneField, TONE_FIELD_DEFAULT_FEEDBACK_Q8, TONE_FIELD_DEFAULT_GAP_LIGHTNESS_Q8,
    TONE_FIELD_DEFAULT_GRID, TONE_FIELD_MAX_FEEDBACK_Q8, TONE_FIELD_MAX_GRID,
    TONE_FIELD_MIN_GRID,
};

pub mod oklch;
pub use oklch::{
    adaptive_gap_tone_lightness, lighten_base_oklch, oklch_lightness, validate_gap_tone_lightness,
};

/// Configuration for a [`TonedPalette`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TonedConfig {
    /// Base tone whose luma every pixel preserves (within `luma_tolerance`).
    pub base: [u8; 3],
    /// Allowed deviation, in rounded Rec. 709 luma steps, around the base
    /// tone's luma. `0` keeps brightness exactly flat; larger values unlock
    /// more colours (capacity) at the cost of brightness drift.
    pub luma_tolerance: u8,
    /// Bits encoded per pixel. The palette must contain at least
    /// `2^bits_per_pixel` iso-luma colours, so this is bounded by
    /// `luma_tolerance`. Higher means smaller output (fewer pixels).
    pub bits_per_pixel: u32,
    /// Which candidate colours make up the palette; see [`ToneOrdering`].
    pub ordering: ToneOrdering,
}

impl TonedConfig {
    /// Configuration from a CSS-style hex base tone (`#RRGGBB`, `#RGB`, or the
    /// same without `#`).
    pub fn from_hex(base: &str, luma_tolerance: u8, bits_per_pixel: u32) -> Self {
        let hex = normalized_hex_color(Some(base));
        let parse =
            |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).unwrap_or(0);
        Self {
            base: [parse(1..3), parse(3..5), parse(5..7)],
            luma_tolerance,
            bits_per_pixel,
            ordering: ToneOrdering::default(),
        }
    }

    /// Picks the luma tolerance that best balances brightness drift against
    /// colour cast for `base`, given a size budget.
    ///
    /// `max_size_factor` caps output size relative to raw 24-bit RGB packing
    /// (e.g. `1.25` allows 25% more pixels) and fixes `bits_per_pixel` to the
    /// smallest count that fits the budget. Within that budget, widening the
    /// luma window adds candidate colours, letting [`ToneOrdering::ChromaProximity`]
    /// keep only colours whose hue is near the base tone — less colour cast,
    /// more brightness drift. This searches a tolerance ladder and minimises
    ///
    /// `cost = chroma error of the palette's mean colour + luma tolerance / 8`
    ///
    /// (both in 0–255-ish perceptual units; colour cast is much more visible
    /// than brightness grain, hence the down-weighted luma term — it also
    /// lets dark and very light base tones, whose luma windows clip against
    /// the gamut edge, widen far enough to find same-hue colours). The result
    /// is an ordinary
    /// [`TonedConfig`]: rebuilding a palette from it is deterministic, so
    /// encode and decode sides agree exactly.
    pub fn balanced(base: [u8; 3], max_size_factor: f64) -> Result<Self> {
        if !(max_size_factor.is_finite() && max_size_factor >= 1.0) {
            bail!("max size factor must be finite and at least 1.0");
        }

        let cache_key = (base, max_size_factor.to_bits());
        let cache = BALANCED_CACHE
            .get_or_init(|| Mutex::new(BoundedCache::with_capacity(BALANCED_CACHE_CAPACITY)));
        // A poisoned cache is still a cache: a panic elsewhere must not take
        // every later render down with it, least of all across the FFI
        // boundary this is called over.
        if let Some(config) = lock(cache).get(&cache_key) {
            return Ok(config);
        }

        let bits_per_pixel = ((24.0 / max_size_factor).ceil() as u32).clamp(1, 24);
        let needed = 1usize << bits_per_pixel;

        // Enumerate once at the widest tolerance under consideration, which
        // is the first ladder rung with about 8 times the needed colours, or 3
        // extra bits of selection headroom. A wider tolerance gives little
        // further tint accuracy.
        const LADDER: [u8; 12] = [0, 1, 2, 4, 8, 16, 32, 48, 64, 96, 128, 255];
        let max_tolerance = LADDER
            .into_iter()
            .zip(iso_luma_counts(base, &LADDER))
            .find(|&(_, count)| count >= needed.saturating_mul(8))
            .map_or(255, |(tol, _)| tol);

        let mut best: Option<(f64, u8)> = None;
        for (tol, mean) in balanced_candidate_means(base, max_tolerance, needed, &LADDER) {
            let cost = chroma_distance(mean, base) + tol as f64 / 8.0;
            if best.is_none_or(|(best_cost, _)| cost < best_cost) {
                best = Some((cost, tol));
            }
        }

        let Some((_, luma_tolerance)) = best else {
            bail!(
                "no luma tolerance up to ±{max_tolerance} yields the {needed} colours \
                 needed for {bits_per_pixel} bits per pixel"
            );
        };

        let config = Self {
            base,
            luma_tolerance,
            bits_per_pixel,
            ordering: ToneOrdering::ChromaProximity,
        };
        lock(cache).insert(cache_key, config);
        Ok(config)
    }
}

/// Number of 8-bit RGB colours whose rounded Rec. 709 luma is within
/// `luma_tolerance` of the base tone's, without materialising them.
fn iso_luma_count(base: [u8; 3], luma_tolerance: u8) -> usize {
    iso_luma_counts(base, &[luma_tolerance])[0]
}

/// [`iso_luma_count`] for each of `tolerances`, from one walk of the chroma
/// classes (see [`ChromaClass`]).
///
/// Along a class, luma rises by one step for each step of `g`. Each window
/// edge is a half step from the base tone's rounded luma, so one test of the
/// class's luma offset tells whether the estimate decides every edge. When it
/// does, the colours of the class in the window of `tolerance` are the `g`
/// within `tolerance` of one centre. The walk of the red-green rows bisected
/// each row, with a library call for each rounding on wasm.
fn iso_luma_counts(base: [u8; 3], tolerances: &[u8]) -> Vec<usize> {
    let target = rec709_luma_of(base).round();
    let mut counts = vec![0usize; tolerances.len()];
    for red_less_green in -255..=255i32 {
        for blue_less_green in -255..=255i32 {
            let low = 0.max(-red_less_green).max(-blue_less_green);
            let high = 255.min(255 - red_less_green).min(255 - blue_less_green);
            if low > high {
                continue;
            }
            let offset = class_luma_offset(red_less_green, blue_less_green);
            let estimate = target - 0.5 - offset;
            if !near_whole(estimate) {
                let centre = estimate.ceil() as i32;
                for (count, &tolerance) in counts.iter_mut().zip(tolerances) {
                    let first = low.max(centre - i32::from(tolerance));
                    let last = high.min(centre + i32::from(tolerance));
                    *count += (last - first + 1).max(0) as usize;
                }
                continue;
            }
            let class = ChromaClass {
                key: 0.0,
                red_less_green: red_less_green as i16,
                blue_less_green: blue_less_green as i16,
                low: 0,
                high: 0,
            };
            for (count, &tolerance) in counts.iter_mut().zip(tolerances) {
                let (min, max) = (target - tolerance as f64, target + tolerance as f64);
                let first = first_holding(low, high, min - 0.5 - offset, |g| {
                    class.luma(g).round() >= min
                });
                let last = last_holding(first, high, max + 0.5 - offset, |g| {
                    class.luma(g).round() <= max
                });
                *count += (last - first + 1).max(0) as usize;
            }
        }
    }
    counts
}

/// The rounded-luma window `[min, max]` a tolerance opens around a base.
fn iso_luma_window(base: [u8; 3], luma_tolerance: u8) -> (f64, f64) {
    let target = rec709_luma_of(base).round();
    (
        target - luma_tolerance as f64,
        target + luma_tolerance as f64,
    )
}

/// The red and green share of a colour's luma. Blue is added on top in
/// [`blue_luma`], in the order [`rec709_luma_of`] evaluates it, so a luma
/// built in two steps here is the same `f64` as one built in one step there.
#[inline]
fn red_green_luma(r: u16, g: u16) -> f64 {
    0.2126 * r as f64 + 0.7152 * g as f64
}

#[inline]
fn blue_luma(rg: f64, b: u16) -> f64 {
    rg + 0.0722 * b as f64
}

/// The blue values `low..=high` at which a colour with red/green luma `rg`
/// has a rounded luma inside `[min, max]`, or `None` when there are none.
///
/// The estimate brackets the answer as before; within it, rounded luma is
/// monotone in blue (each step is a monotone floating-point operation), so
/// each end is found by bisection on exactly the test that used to be run
/// on every blue value. Same colours, eight probes instead of up to 256.
fn iso_luma_blue_range(rg: f64, min: f64, max: f64) -> Option<(u16, u16)> {
    let b_low = ((min - 0.5 - rg) / 0.0722).floor().max(0.0) as u16;
    let b_high = (((max + 0.5 - rg) / 0.0722).ceil().min(255.0) as u16).min(255);
    if b_low > b_high {
        return None;
    }
    let luma = |b: u16| blue_luma(rg, b).round();
    if luma(b_high) < min || luma(b_low) > max {
        return None;
    }

    // Smallest blue whose luma reaches `min`.
    let (mut lo, mut hi) = (b_low, b_high);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if luma(mid) >= min {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let first = lo;
    if luma(first) > max {
        return None;
    }

    // Largest blue whose luma still fits under `max`.
    let (mut lo, mut hi) = (first, b_high);
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if luma(mid) <= max {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Some((first, lo))
}

const PALETTE_SELECTION_BUCKETS: usize = 16_384;

#[derive(Clone, Copy)]
struct KeyedColor {
    key: f64,
    color: [u8; 3],
}

/// The per-colour state an enumeration needs to key candidates against the
/// base tone: the tone itself and its chroma, worked out once.
#[derive(Clone, Copy)]
struct SelectionBase {
    base: [u8; 3],
    chroma: (f64, f64),
    ordering: ToneOrdering,
}

impl SelectionBase {
    fn new(base: [u8; 3], ordering: ToneOrdering) -> Self {
        Self {
            base,
            chroma: chroma_rec709(base),
            ordering,
        }
    }

    #[inline]
    fn key(&self, color: [u8; 3], luma: f64) -> f64 {
        palette_selection_key(color, luma, self)
    }

    #[inline]
    fn bucket(&self, key: f64) -> usize {
        palette_selection_bucket(key, self.ordering)
    }
}

#[inline]
fn palette_selection_key(color: [u8; 3], luma: f64, selection: &SelectionBase) -> f64 {
    let base = selection.base;
    match selection.ordering {
        ToneOrdering::ChromaProximity => chroma_distance_from(color, luma, selection.chroma),
        ToneOrdering::BaseProximity => color
            .iter()
            .zip(base.iter())
            .map(|(&a, &b)| ((a as i32 - b as i32).pow(2)) as f64)
            .sum(),
    }
}

fn palette_selection_bucket(key: f64, ordering: ToneOrdering) -> usize {
    let maximum = match ordering {
        // Cb and Cr are each confined to roughly ±127.5, so the distance
        // between any two chroma pairs is safely below 512.
        ToneOrdering::ChromaProximity => 512.0,
        // Three squared 8-bit channel deltas.
        ToneOrdering::BaseProximity => 3.0 * 255.0 * 255.0,
    };
    ((key.clamp(0.0, maximum) / maximum) * (PALETTE_SELECTION_BUCKETS - 1) as f64)
        .floor() as usize
}

fn compare_keyed_colors(a: &KeyedColor, b: &KeyedColor) -> std::cmp::Ordering {
    a.key.total_cmp(&b.key).then(a.color.cmp(&b.color))
}

/// Calls `visit` with every colour in the window and its (unrounded) luma,
/// in enumeration order, on the calling thread.
fn visit_iso_luma_colors(
    base: [u8; 3],
    luma_tolerance: u8,
    mut visit: impl FnMut([u8; 3], f64),
) {
    let (min, max) = iso_luma_window(base, luma_tolerance);
    for r in 0..=255u16 {
        visit_iso_luma_row(r, min, max, &mut visit);
    }
}

/// One red row of the enumeration: every green, and for each the blue
/// range that lands in the window.
#[inline]
fn visit_iso_luma_row(r: u16, min: f64, max: f64, visit: &mut impl FnMut([u8; 3], f64)) {
    for g in 0..=255u16 {
        let rg = red_green_luma(r, g);
        let Some((low, high)) = iso_luma_blue_range(rg, min, max) else {
            continue;
        };
        for b in low..=high {
            visit([r as u8, g as u8, b as u8], blue_luma(rg, b));
        }
    }
}

/// How many threads share an enumeration. wasm32 has no threads to offer,
/// so there it is the caller's alone.
fn enumeration_workers() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1)
            .min(16)
    }
}

/// Folds the 256 red rows of an enumeration into worker-local state and
/// merges the pieces. Rows are handed out one at a time across the
/// available threads (a row's work varies with how much of the blue range
/// lands in the window, so a static split would leave cores idle). None of
/// this crate's folds care what order rows arrive in — they either add
/// integers or collect colours that are sorted by a total order afterwards
/// — so the answer is the one a single thread would give.
fn fold_iso_luma_rows<S: Send>(
    init: impl Fn() -> S + Sync,
    row: impl Fn(&mut S, u16) + Sync,
    mut merge: impl FnMut(&mut S, S),
) -> S {
    let workers = enumeration_workers();
    if workers <= 1 {
        let mut state = init();
        for r in 0..=255u16 {
            row(&mut state, r);
        }
        return state;
    }

    let next_row = std::sync::atomic::AtomicUsize::new(0);
    let mut pieces = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut state = init();
                    loop {
                        let r = next_row.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if r > 255 {
                            break state;
                        }
                        row(&mut state, r as u16);
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect::<Vec<_>>()
    });
    let mut state = pieces.remove(0);
    for piece in pieces {
        merge(&mut state, piece);
    }
    state
}

/// [`fold_iso_luma_rows`] over every colour in the window, with its luma.
fn fold_iso_luma_colors<S: Send>(
    base: [u8; 3],
    luma_tolerance: u8,
    init: impl Fn() -> S + Sync,
    visit: impl Fn(&mut S, [u8; 3], f64) + Sync,
    merge: impl FnMut(&mut S, S),
) -> S {
    let (min, max) = iso_luma_window(base, luma_tolerance);
    fold_iso_luma_rows(
        init,
        |state, r| visit_iso_luma_row(r, min, max, &mut |color, luma| visit(state, color, luma)),
        merge,
    )
}

/// Sorts `slices` independently, sharing them out across the available
/// threads. Each slice ends up as `sort_unstable_by` would leave it.
fn sort_slices_by<T: Send>(
    slices: Vec<&mut [T]>,
    compare: impl Fn(&T, &T) -> std::cmp::Ordering + Sync,
) {
    let workers = enumeration_workers();
    if workers <= 1 {
        for slice in slices {
            slice.sort_unstable_by(&compare);
        }
        return;
    }
    let slices = std::sync::Mutex::new(slices.into_iter());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let Some(slice) = lock(&slices).next() else {
                    break;
                };
                slice.sort_unstable_by(&compare);
            });
        }
    });
}

fn select_palette_colors(
    base: [u8; 3],
    luma_tolerance: u8,
    bits_per_pixel: u32,
    ordering: ToneOrdering,
) -> Result<Vec<[u8; 3]>> {
    let needed = 1usize << bits_per_pixel;
    let available = iso_luma_count(base, luma_tolerance);
    if available < needed {
        bail!(
            "only {} colours share the base tone's luma (±{}); {} bits per pixel needs {}",
            available,
            luma_tolerance,
            bits_per_pixel,
            needed
        );
    }

    if ordering == ToneOrdering::ChromaProximity {
        return Ok(select_nearest_chroma(base, luma_tolerance, needed));
    }
    Ok(select_by_full_walk(base, luma_tolerance, needed, available, ordering))
}

/// The `needed` colours of the window that come first by
/// [`compare_keyed_colors`], from a walk of every colour in the window.
fn select_by_full_walk(
    base: [u8; 3],
    luma_tolerance: u8,
    needed: usize,
    available: usize,
    ordering: ToneOrdering,
) -> Vec<[u8; 3]> {
    let selection = SelectionBase::new(base, ordering);

    // One pass over the shell, keeping only the best `needed` seen so far.
    //
    // It used to take two: a histogram to find which selection bucket the
    // cutoff falls in, then a second enumeration collecting everything up to
    // it. The shell is a quarter of the sRGB cube for a mid tone — four and a
    // half million colours — so the second walk of it was the single largest
    // thing in a cut, and on wasm, where there are no threads to share the
    // rows out across, it was most of the wall clock.
    //
    // A bounded top-`needed` does it in one. The buffer is allowed to grow
    // to twice what is wanted and is then partitioned down, which is linear
    // and amortises to one partition per `needed` colours admitted; the
    // threshold that admits them is the worst colour currently kept, so once
    // the buffer is full most of the shell is rejected on a single compare.
    //
    // The palette that comes out is the same one, colour for colour.
    // `compare_keyed_colors` is a total order — the key, then the colour
    // itself — so "the `needed` smallest" names exactly one set with no ties
    // to break differently, and every record already cut still decodes
    // against it.
    let room = (needed.saturating_mul(2)).min(available).max(needed) + 1;
    let (mut kept, _) = fold_iso_luma_colors(
        base,
        luma_tolerance,
        || (Vec::<KeyedColor>::with_capacity(room), None::<f64>),
        |top, color, luma| {
            let key = selection.key(color, luma);
            // Once the buffer is full the common case is one compare and out.
            if top.1.is_some_and(|limit| key > limit) {
                return;
            }
            top.0.push(KeyedColor { key, color });
            if top.0.len() >= room {
                prune_to_best(top, needed);
            }
        },
        |total, piece| {
            total.0.extend(piece.0);
            prune_to_best(total, needed);
        },
    );
    if kept.len() > needed {
        kept.select_nth_unstable_by(needed - 1, compare_keyed_colors);
        kept.truncate(needed);
    }
    kept.sort_unstable_by(compare_keyed_colors);
    kept.into_iter().map(|entry| entry.color).collect()
}

/// Cuts a top-`needed` buffer back to its best `needed`, and remembers the
/// worst of them so the next colours can be turned away on one compare.
fn prune_to_best(top: &mut (Vec<KeyedColor>, Option<f64>), needed: usize) {
    if top.0.len() <= needed {
        return;
    }
    top.0.select_nth_unstable_by(needed - 1, compare_keyed_colors);
    top.0.truncate(needed);
    top.1 = Some(top.0[needed - 1].key);
}

/// The colours `(g + red_less_green, g, g + blue_less_green)` whose rounded
/// luma is in a window, for `g` in `low..=high`.
///
/// Adding the same amount to all three channels adds the same amount to luma
/// (the Rec. 709 weights sum to one) and leaves Cb and Cr as they were. The
/// colours of a class therefore share one chroma, and their chroma keys agree
/// to within the rounding of the arithmetic, which is far below
/// [`CLASS_KEY_NOISE`]. A window `2 × tolerance + 1` luma steps deep holds up
/// to that many colours of each class. The palette code walks the 261,121
/// classes, where the full walk keyed each colour of the window.
#[derive(Clone, Copy)]
struct ChromaClass {
    /// The class's chroma key, from its exact chroma. Each colour's own key,
    /// as [`chroma_distance_from`] computes it, is within
    /// [`CLASS_KEY_NOISE`] of this.
    key: f64,
    red_less_green: i16,
    blue_less_green: i16,
    low: u8,
    high: u8,
}

/// A bound on how far a colour's computed chroma key is from its class's key.
/// The two differ by the rounding of a few operations on numbers below 256,
/// which is about 1e-13.
const CLASS_KEY_NOISE: f64 = 1e-9;

/// The distance by which a class's luma estimate must clear a boundary for the
/// estimate to decide the side. A colour's computed luma is within about 1e-13
/// of `g` plus the class's luma offset. Closer to a boundary than this, the
/// colour's own luma decides.
const CLASS_LUMA_MARGIN: f64 = 1e-6;

impl ChromaClass {
    fn color(&self, g: i32) -> [u8; 3] {
        [
            (g + i32::from(self.red_less_green)) as u8,
            g as u8,
            (g + i32::from(self.blue_less_green)) as u8,
        ]
    }

    /// A colour's luma, as the enumerations compute it.
    fn luma(&self, g: i32) -> f64 {
        let [r, g, b] = self.color(g);
        blue_luma(red_green_luma(u16::from(r), u16::from(g)), u16::from(b))
    }

    fn len(&self) -> usize {
        usize::from(self.high - self.low) + 1
    }
}

/// The luma of `(g + d1, g, g + d2)` less `g`.
fn class_luma_offset(red_less_green: i32, blue_less_green: i32) -> f64 {
    0.2126 * red_less_green as f64 + 0.0722 * blue_less_green as f64
}

/// Whether `value` is within [`CLASS_LUMA_MARGIN`] of a whole number. Ties
/// to even are the wasm rounding instruction, where `round` is a library
/// call, and either gives the same distance.
#[inline]
fn near_whole(value: f64) -> bool {
    (value - value.round_ties_even()).abs() < CLASS_LUMA_MARGIN
}

/// The first `g` in `low..=high` at which `holds` is true, or `high + 1`.
/// `holds` is false and then true along `g`, and turns true near
/// `estimate`. `estimate` is real, and when it is clear of a whole number by
/// [`CLASS_LUMA_MARGIN`] its ceiling is the answer.
fn first_holding(low: i32, high: i32, estimate: f64, holds: impl Fn(i32) -> bool) -> i32 {
    let mut g = (estimate.ceil() as i32).clamp(low, high + 1);
    if near_whole(estimate) {
        while g > low && holds(g - 1) {
            g -= 1;
        }
        while g <= high && !holds(g) {
            g += 1;
        }
    }
    g
}

/// The last `g` in `low..=high` at which `holds` is true, or `low - 1`.
/// `holds` is true and then false along `g`, and turns false near
/// `estimate`. When `estimate` is clear of a whole number its floor is the
/// answer.
fn last_holding(low: i32, high: i32, estimate: f64, holds: impl Fn(i32) -> bool) -> i32 {
    let mut g = (estimate.floor() as i32).clamp(low - 1, high);
    if near_whole(estimate) {
        while g < high && holds(g + 1) {
            g += 1;
        }
        while g >= low && !holds(g) {
            g -= 1;
        }
    }
    g
}

/// Calls `visit` with each chroma class that has a colour whose rounded luma
/// is in `[min, max]`, and the class's luma offset.
fn for_each_window_class(
    min: f64,
    max: f64,
    chroma: (f64, f64),
    mut visit: impl FnMut(&ChromaClass, f64),
) {
    for red_less_green in -255..=255i32 {
        for blue_less_green in -255..=255i32 {
            let low = 0.max(-red_less_green).max(-blue_less_green);
            let high = 255.min(255 - red_less_green).min(255 - blue_less_green);
            if low > high {
                continue;
            }
            let offset = class_luma_offset(red_less_green, blue_less_green);
            // Rounded luma is at least `min` from `min - 0.5`, and at most
            // `max` below `max + 0.5`. Luma rises with `g`.
            if high as f64 + offset < min - 1.0 || low as f64 + offset > max + 1.0 {
                continue;
            }
            let mut class = ChromaClass {
                key: 0.0,
                red_less_green: red_less_green as i16,
                blue_less_green: blue_less_green as i16,
                low: 0,
                high: 0,
            };
            let first = first_holding(low, high, min - 0.5 - offset, |g| {
                class.luma(g).round() >= min
            });
            let last = last_holding(first, high, max + 0.5 - offset, |g| {
                class.luma(g).round() <= max
            });
            if first > last {
                continue;
            }
            let cb = (blue_less_green as f64 - offset) / 1.8556;
            let cr = (red_less_green as f64 - offset) / 1.5748;
            let (cb, cr) = (cb - chroma.0, cr - chroma.1);
            class.key = (cb * cb + cr * cr).sqrt();
            class.low = first as u8;
            class.high = last as u8;
            visit(&class, offset);
        }
    }
}

/// The selection bucket of every colour in a class, or `None` when the class's
/// key is so close to a bucket edge that its colours could fall either side.
fn class_bucket(selection: &SelectionBase, key: f64) -> Option<usize> {
    let bucket = selection.bucket(key - CLASS_KEY_NOISE);
    (selection.bucket(key + CLASS_KEY_NOISE) == bucket).then_some(bucket)
}

/// The `needed` colours of the window nearest the base tone in chroma, in
/// key order. These are the colours [`select_by_full_walk`] picks.
///
/// A first pass over the chroma classes counts the colours under each bucket
/// of class key, which gives a key that `needed` colours lie below. A second
/// pass keeps the classes up to that key, and sorts them by key. Classes whose
/// keys are further apart than twice [`CLASS_KEY_NOISE`] are in key order as
/// they stand, so each run of closer classes is keyed colour by colour and
/// sorted by [`compare_keyed_colors`], and the palette is the first `needed`
/// colours of the runs in order.
fn select_nearest_chroma(base: [u8; 3], luma_tolerance: u8, needed: usize) -> Vec<[u8; 3]> {
    let (min, max) = iso_luma_window(base, luma_tolerance);
    let selection = SelectionBase::new(base, ToneOrdering::ChromaProximity);
    let mut counts = vec![0usize; PALETTE_SELECTION_BUCKETS];
    for_each_window_class(min, max, selection.chroma, |class, _| {
        counts[selection.bucket(class.key)] += class.len();
    });
    let mut cumulative = 0usize;
    let cutoff = counts
        .iter()
        .position(|&count| {
            cumulative += count;
            cumulative >= needed
        })
        .unwrap_or(PALETTE_SELECTION_BUCKETS - 1);
    drop(counts);
    // Every class in a bucket up to `cutoff` has a key below this, with room
    // for rounding. Those classes hold at least `needed` colours.
    let reach = (cutoff + 1) as f64 * 512.0 / (PALETTE_SELECTION_BUCKETS - 1) as f64 + 1e-8;

    let mut classes = Vec::new();
    for_each_window_class(min, max, selection.chroma, |class, _| {
        if class.key <= reach {
            classes.push(*class);
        }
    });
    classes.sort_unstable_by(|a, b| a.key.total_cmp(&b.key));

    let mut colors = Vec::with_capacity(needed);
    let mut run: Vec<KeyedColor> = Vec::new();
    let mut start = 0;
    while colors.len() < needed && start < classes.len() {
        let mut end = start + 1;
        while end < classes.len() && classes[end].key - classes[end - 1].key <= 2.0 * CLASS_KEY_NOISE
        {
            end += 1;
        }
        run.clear();
        for class in &classes[start..end] {
            for g in i32::from(class.low)..=i32::from(class.high) {
                let color = class.color(g);
                run.push(KeyedColor {
                    key: selection.key(color, class.luma(g)),
                    color,
                });
            }
        }
        run.sort_unstable_by(compare_keyed_colors);
        colors.extend(run.iter().take(needed - colors.len()).map(|entry| entry.color));
        start = end;
    }
    colors
}

/// The mean colour of the palette that each ladder rung up to
/// `max_tolerance` would select, for each rung that holds `needed` colours,
/// in ladder order. These are the means the full walk found.
///
/// A rung's colours are the colours of the widest window whose luma is within
/// the rung's tolerance and a half step of the base tone's rounded luma. Each
/// colour is counted under the narrowest rung that admits it, and a rung's
/// histogram is the sum of its own and the narrower rungs' histograms.
///
/// The colours of a chroma class share a selection bucket, except in the rare
/// class whose key is at a bucket edge. Along a class, luma rises with `g`, so
/// each rung's colours of the class are one run of `g` and the colours counted
/// under a rung are at most two runs. The count and the channel sums of a run
/// are arithmetic series. Only the classes in the cutoff buckets are keyed
/// colour by colour.
fn balanced_candidate_means(
    base: [u8; 3],
    max_tolerance: u8,
    needed: usize,
    ladder: &[u8],
) -> Vec<(u8, [u8; 3])> {
    let tolerances: Vec<u8> = ladder
        .iter()
        .copied()
        .filter(|&tolerance| tolerance <= max_tolerance)
        .collect();
    let selection = SelectionBase::new(base, ToneOrdering::ChromaProximity);
    let base_luma = rec709_luma_of(base).round();
    let (min, max) = iso_luma_window(base, max_tolerance);
    let rung_of = |luma: f64| {
        let luma_delta = (luma - base_luma).abs();
        tolerances
            .iter()
            .position(|&tolerance| luma_delta <= tolerance as f64 + 0.5)
    };

    // count, R sum, G sum, B sum. A complete 24-bit cube still fits each
    // channel sum in u32: 16_777_216 * 255 < u32::MAX.
    let mut histograms = vec![vec![[0u32; 4]; PALETTE_SELECTION_BUCKETS]; tolerances.len()];
    for_each_window_class(min, max, selection.chroma, |class, offset| {
        let Some(bucket) = class_bucket(&selection, class.key) else {
            for g in i32::from(class.low)..=i32::from(class.high) {
                let color = class.color(g);
                let luma = class.luma(g);
                let Some(rung) = rung_of(luma) else {
                    continue;
                };
                let totals = &mut histograms[rung][selection.bucket(selection.key(color, luma))];
                totals[0] += 1;
                totals[1] += color[0] as u32;
                totals[2] += color[1] as u32;
                totals[3] += color[2] as u32;
            }
            return;
        };
        let (low, high) = (i32::from(class.low), i32::from(class.high));
        // Every rung's edges are half steps from the base tone's luma, so one
        // test tells whether the estimate decides all of them. When it does,
        // the colours within `tolerance` of the base luma are the `g` within
        // `tolerance` of `centre`.
        let estimate = base_luma - 0.5 - offset;
        let centre = (!near_whole(estimate)).then(|| estimate.ceil() as i32);
        let mut narrower: Option<(i32, i32)> = None;
        for (rung, &tolerance) in tolerances.iter().enumerate() {
            let (first, last) = match centre {
                Some(centre) => (
                    low.max(centre - i32::from(tolerance)),
                    high.min(centre + i32::from(tolerance)),
                ),
                None => {
                    let reach = tolerance as f64 + 0.5;
                    let first = first_holding(low, high, base_luma - reach - offset, |g| {
                        class.luma(g) - base_luma >= -reach
                    });
                    let last = last_holding(first, high, base_luma + reach - offset, |g| {
                        class.luma(g) - base_luma <= reach
                    });
                    (first, last)
                }
            };
            if first > last {
                continue;
            }
            let totals = &mut histograms[rung][bucket];
            let mut add = |from: i32, to: i32| {
                if from > to {
                    return;
                }
                let count = (to - from + 1) as u32;
                let green = ((from + to) as u32 * count) / 2;
                totals[0] += count;
                totals[1] += (i32::from(class.red_less_green) * count as i32 + green as i32) as u32;
                totals[2] += green;
                totals[3] += (i32::from(class.blue_less_green) * count as i32 + green as i32) as u32;
            };
            match narrower {
                None => add(first, last),
                Some((inner_first, inner_last)) => {
                    add(first, inner_first - 1);
                    add(inner_last + 1, last);
                }
            }
            if (first, last) == (low, high) {
                // The wider rungs hold no colour of this class that a
                // narrower one does not.
                break;
            }
            narrower = Some((first, last));
        }
    });
    for rung in 1..histograms.len() {
        let (narrower, wider) = histograms.split_at_mut(rung);
        for (totals, below) in wider[0].iter_mut().zip(&narrower[rung - 1]) {
            for (total, &part) in totals.iter_mut().zip(below) {
                *total += part;
            }
        }
    }

    struct Selection {
        tolerance: u8,
        cutoff_bucket: usize,
        remaining: usize,
        sums: [u64; 3],
    }

    let mut selections = Vec::new();
    for (index, &tolerance) in tolerances.iter().enumerate() {
        let available: usize = histograms[index]
            .iter()
            .map(|totals| totals[0] as usize)
            .sum();
        if available < needed {
            continue;
        }
        let mut count = 0usize;
        let mut sums = [0u64; 3];
        for (bucket, totals) in histograms[index].iter().enumerate() {
            let bucket_count = totals[0] as usize;
            if count + bucket_count >= needed {
                selections.push(Selection {
                    tolerance,
                    cutoff_bucket: bucket,
                    remaining: needed - count,
                    sums,
                });
                break;
            }
            count += bucket_count;
            for channel in 0..3 {
                sums[channel] += totals[channel + 1] as u64;
            }
        }
    }
    drop(histograms);

    // The colours sitting in each selection's cutoff bucket, from which the
    // last `remaining` are taken in key order.
    let mut boundaries: Vec<Vec<KeyedColor>> = selections.iter().map(|_| Vec::new()).collect();
    for_each_window_class(min, max, selection.chroma, |class, _| {
        let lowest = selection.bucket(class.key - CLASS_KEY_NOISE);
        let highest = selection.bucket(class.key + CLASS_KEY_NOISE);
        if !selections
            .iter()
            .any(|candidate| (lowest..=highest).contains(&candidate.cutoff_bucket))
        {
            return;
        }
        for g in i32::from(class.low)..=i32::from(class.high) {
            let color = class.color(g);
            let luma = class.luma(g);
            let key = selection.key(color, luma);
            let bucket = selection.bucket(key);
            let luma_delta = (luma - base_luma).abs();
            for (candidate, boundary) in selections.iter().zip(boundaries.iter_mut()) {
                if bucket == candidate.cutoff_bucket
                    && luma_delta <= candidate.tolerance as f64 + 0.5
                {
                    boundary.push(KeyedColor { key, color });
                }
            }
        }
    });

    selections
        .into_iter()
        .zip(boundaries)
        .map(|(mut selection, mut boundary)| {
            boundary.sort_unstable_by(compare_keyed_colors);
            for entry in boundary.iter().take(selection.remaining) {
                for channel in 0..3 {
                    selection.sums[channel] += entry.color[channel] as u64;
                }
            }
            let count = needed as f64;
            let mean = [
                (selection.sums[0] as f64 / count).round() as u8,
                (selection.sums[1] as f64 / count).round() as u8,
                (selection.sums[2] as f64 / count).round() as u8,
            ];
            (selection.tolerance, mean)
        })
        .collect()
}

/// A palette of colours sharing (within `luma_tolerance` integer steps) the
/// Rec. 709 luma of a base tone, ordered by closeness to that tone. Data is
/// carried as chroma drift: each pixel encodes `bits_per_pixel` bits as an
/// index into the palette, so brightness stays flat while hue/saturation
/// wander only as far as the requested capacity demands.
pub struct TonedPalette {
    config: TonedConfig,
    colors: Vec<[u8; 3]>,
    /// Reverse lookup, built on first use: each colour packed into the high
    /// bits of a `u64` with its palette index in the low bits, sorted, so a
    /// colour is found by bisection. At a million colours this sorts in a
    /// few milliseconds and takes 8 MB, where a hash map took several times
    /// as long to build and more room to hold.
    index_of: OnceLock<Vec<u64>>,
}

/// One reverse-index entry: the colour in the high 24 bits, the palette
/// index below.
#[inline]
fn reverse_index_entry(color: [u8; 3], index: u32) -> u64 {
    (u64::from(color[0]) << 56 | u64::from(color[1]) << 48 | u64::from(color[2]) << 40)
        | u64::from(index)
}

impl TonedPalette {
    /// Every 8-bit RGB colour whose rounded luma is within `luma_tolerance`
    /// of the base tone's, in enumeration order (unsorted).
    fn enumerate_iso_luma(base: [u8; 3], luma_tolerance: u8) -> Vec<[u8; 3]> {
        let mut colors = Vec::new();
        visit_iso_luma_colors(base, luma_tolerance, |color, _| colors.push(color));
        colors
    }

    /// Every 8-bit RGB colour whose rounded luma is within `luma_tolerance`
    /// of the base tone's, sorted by RGB distance to the base tone.
    pub fn candidates(base: [u8; 3], luma_tolerance: u8) -> Vec<[u8; 3]> {
        let mut colors = Self::enumerate_iso_luma(base, luma_tolerance);
        let distance = |c: &[u8; 3]| -> u32 {
            c.iter()
                .zip(base.iter())
                .map(|(&a, &b)| (a as i32 - b as i32).pow(2) as u32)
                .sum()
        };
        colors.sort_by_key(|c| (distance(c), c[0], c[1], c[2]));
        colors
    }

    pub fn new(base: [u8; 3], luma_tolerance: u8, bits_per_pixel: u32) -> Result<Self> {
        Self::from_config(TonedConfig {
            base,
            luma_tolerance,
            bits_per_pixel,
            ordering: ToneOrdering::default(),
        })
    }

    /// Palette tuned by [`TonedConfig::balanced`]: the best chroma/luminance
    /// balance for `base` within the given size budget.
    pub fn balanced(base: [u8; 3], max_size_factor: f64) -> Result<Self> {
        Self::from_config(TonedConfig::balanced(base, max_size_factor)?)
    }

    /// Process-wide cached palette for `config`. Palettes are deterministic
    /// and immutable, so encode, decode and metadata layers share one build
    /// per config instead of recomputing it.
    pub fn shared(config: TonedConfig) -> Result<Arc<Self>> {
        let cache = PALETTE_CACHE
            .get_or_init(|| Mutex::new(BoundedCache::with_capacity(PALETTE_CACHE_CAPACITY)));
        if let Some(palette) = lock(cache).get(&config) {
            return Ok(palette);
        }
        let palette = Arc::new(Self::from_config(config)?);
        lock(cache).insert(config, palette.clone());
        Ok(palette)
    }

    pub fn from_config(config: TonedConfig) -> Result<Self> {
        let TonedConfig {
            base,
            luma_tolerance,
            bits_per_pixel,
            ordering,
        } = config;

        if !(1..=24).contains(&bits_per_pixel) {
            bail!("bits per pixel must be between 1 and 24");
        }

        let colors = Self::select_colors(base, luma_tolerance, bits_per_pixel, ordering)?;

        Ok(Self {
            config,
            colors,
            index_of: OnceLock::new(),
        })
    }

    fn select_colors(
        base: [u8; 3],
        luma_tolerance: u8,
        bits_per_pixel: u32,
        ordering: ToneOrdering,
    ) -> Result<Vec<[u8; 3]>> {
        select_palette_colors(base, luma_tolerance, bits_per_pixel, ordering)
    }

    /// The configuration this palette was built from. Rebuilding from it is
    /// deterministic, so it is all a decoder needs.
    pub fn config(&self) -> TonedConfig {
        self.config
    }

    pub fn base(&self) -> [u8; 3] {
        self.config.base
    }

    pub fn bits_per_pixel(&self) -> u32 {
        self.config.bits_per_pixel
    }

    /// Mean colour of the palette — with uniform (compressed/encrypted) data
    /// this is the tint the rendered image averages to.
    pub fn mean_color(&self) -> [u8; 3] {
        let n = self.colors.len().max(1) as f64;
        let mut sum = [0f64; 3];
        for color in &self.colors {
            for (s, &ch) in sum.iter_mut().zip(color.iter()) {
                *s += ch as f64;
            }
        }
        [
            (sum[0] / n).round() as u8,
            (sum[1] / n).round() as u8,
            (sum[2] / n).round() as u8,
        ]
    }

    /// Palette colour at `index`.
    pub fn color(&self, index: usize) -> [u8; 3] {
        self.colors[index]
    }

    /// Palette index of an exact colour, if present.
    pub fn index_of(&self, color: [u8; 3]) -> Option<u32> {
        Self::lookup(self.reverse_index(), color)
    }

    fn reverse_index(&self) -> &[u64] {
        self.index_of.get_or_init(|| {
            let mut table: Vec<u64> = self
                .colors
                .iter()
                .enumerate()
                .map(|(index, &color)| reverse_index_entry(color, index as u32))
                .collect();
            table.sort_unstable();
            table
        })
    }

    #[inline]
    fn lookup(table: &[u64], color: [u8; 3]) -> Option<u32> {
        let probe = reverse_index_entry(color, 0);
        let entry = *table.get(table.partition_point(|&entry| entry < probe))?;
        (entry & !0xFF_FFFF_FFFF == probe).then_some(entry as u32)
    }

    /// Number of colours in the palette (`2^bits_per_pixel`).
    pub fn len(&self) -> usize {
        self.colors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.colors.is_empty()
    }

    /// RGB distance from the base tone to the farthest palette entry — how
    /// far the chroma is allowed to drift.
    pub fn max_drift(&self) -> f64 {
        self.colors
            .iter()
            .map(|c| {
                c.iter()
                    .zip(self.config.base.iter())
                    .map(|(&a, &b)| (a as f64 - b as f64).powi(2))
                    .sum::<f64>()
                    .sqrt()
            })
            .fold(0.0, f64::max)
    }

    /// Packs a byte stream into opaque toned pixels, `bits_per_pixel` bits
    /// per pixel. Trailing bits of the final pixel are zero-padded.
    pub fn bytes_to_rgba(&self, bytes: &[u8]) -> Vec<u8> {
        let bpp = self.config.bits_per_pixel;
        let mask = (1u32 << bpp) - 1;
        let pixel_count = (bytes.len() * 8).div_ceil(bpp as usize);
        let mut rgba = Vec::with_capacity(pixel_count * 4);

        let mut acc = 0u32;
        let mut acc_bits = 0u32;
        let emit = |index: u32, rgba: &mut Vec<u8>| {
            let color = self.colors[index as usize];
            rgba.extend_from_slice(&[color[0], color[1], color[2], 255]);
        };

        for &byte in bytes {
            acc = (acc << 8) | byte as u32;
            acc_bits += 8;
            while acc_bits >= bpp {
                emit((acc >> (acc_bits - bpp)) & mask, &mut rgba);
                acc_bits -= bpp;
                acc &= (1 << acc_bits) - 1;
            }
        }

        if acc_bits > 0 {
            emit((acc << (bpp - acc_bits)) & mask, &mut rgba);
        }

        rgba
    }

    /// Recovers the byte stream from toned pixels, skipping fully transparent
    /// pixels. When `byte_length` is given the result is truncated to that
    /// length.
    pub fn rgba_to_bytes(&self, rgba: &[u8], byte_length: Option<usize>) -> Result<Vec<u8>> {
        if rgba.len() % 4 != 0 {
            bail!("RGBA length must be divisible by 4");
        }

        let bpp = self.config.bits_per_pixel;
        let mut bytes = Vec::with_capacity(rgba.len() / 4 * bpp as usize / 8 + 1);
        let mut acc = 0u32;
        let mut acc_bits = 0u32;
        let index_of = self.reverse_index();

        for chunk in rgba.chunks_exact(4) {
            if chunk[3] == 0 {
                continue;
            }

            let Some(index) = Self::lookup(index_of, [chunk[0], chunk[1], chunk[2]]) else {
                bail!(
                    "pixel #{:02X}{:02X}{:02X} is not in the toned palette",
                    chunk[0],
                    chunk[1],
                    chunk[2]
                );
            };

            acc = (acc << bpp) | index;
            acc_bits += bpp;
            while acc_bits >= 8 {
                bytes.push((acc >> (acc_bits - 8)) as u8);
                acc_bits -= 8;
                acc &= (1 << acc_bits) - 1;
            }
        }

        if let Some(byte_length) = byte_length {
            if byte_length > bytes.len() {
                bail!("requested byte length exceeds decoded toned payload");
            }
            bytes.truncate(byte_length);
        }

        Ok(bytes)
    }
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
/// padding the remainder of the square with fully transparent pixels (which
/// the byte decoders skip).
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

/// Decodes a PNG produced by [`rgba_to_square_png`] back into its RGBA buffer
/// (including any transparent padding pixels).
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

/// Normalizes a CSS-style hex colour (with or without `#`, 3 or 6 digits) to
/// uppercase `#RRGGBB`, falling back to white on invalid input.
pub fn normalized_hex_color(value: Option<&str>) -> String {
    let raw = value.unwrap_or("").trim().trim_start_matches('#');
    let expanded = if raw.len() == 3 {
        raw.chars().flat_map(|ch| [ch, ch]).collect::<String>()
    } else {
        raw.to_string()
    };
    let parsed = u32::from_str_radix(&expanded, 16).unwrap_or(0xff_ffff);
    format!(
        "#{:02X}{:02X}{:02X}",
        (parsed >> 16) & 0xff,
        (parsed >> 8) & 0xff,
        parsed & 0xff
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rung means as the full walk found them, before the ring walk.
    fn full_walk_means(
        base: [u8; 3],
        max_tolerance: u8,
        needed: usize,
        ladder: &[u8],
    ) -> Vec<(u8, [u8; 3])> {
        let tolerances: Vec<u8> = ladder
            .iter()
            .copied()
            .filter(|&tolerance| tolerance <= max_tolerance)
            .collect();
        let selection = SelectionBase::new(base, ToneOrdering::ChromaProximity);
        let base_luma = rec709_luma_of(base).round();

        // count, R sum, G sum, B sum. A complete 24-bit cube still fits each
        // channel sum in u32: 16_777_216 * 255 < u32::MAX.
        //
        // Each colour is tallied once, under the narrowest rung that admits it;
        // the rungs are nested, so a running sum up the ladder afterwards gives
        // every rung its full histogram without touching each colour once per
        // rung.
        let mut histograms = fold_iso_luma_colors(
            base,
            max_tolerance,
            || {
                tolerances
                    .iter()
                    .map(|_| vec![[0u32; 4]; PALETTE_SELECTION_BUCKETS])
                    .collect::<Vec<_>>()
            },
            |histograms, color, luma| {
                let bucket = selection.bucket(selection.key(color, luma));
                let luma_delta = (luma - base_luma).abs();
                let Some(rung) = tolerances
                    .iter()
                    .position(|&tolerance| luma_delta <= tolerance as f64 + 0.5)
                else {
                    return;
                };
                let totals = &mut histograms[rung][bucket];
                totals[0] += 1;
                totals[1] += color[0] as u32;
                totals[2] += color[1] as u32;
                totals[3] += color[2] as u32;
            },
            |histograms, pieces| {
                for (histogram, piece) in histograms.iter_mut().zip(pieces) {
                    for (totals, parts) in histogram.iter_mut().zip(piece) {
                        for (total, part) in totals.iter_mut().zip(parts) {
                            *total += part;
                        }
                    }
                }
            },
        );
        for rung in 1..histograms.len() {
            let (narrower, wider) = histograms.split_at_mut(rung);
            for (totals, below) in wider[0].iter_mut().zip(&narrower[rung - 1]) {
                for (total, &part) in totals.iter_mut().zip(below) {
                    *total += part;
                }
            }
        }

        struct Selection {
            tolerance: u8,
            cutoff_bucket: usize,
            remaining: usize,
            sums: [u64; 3],
        }

        let mut selections = Vec::new();
        for (index, &tolerance) in tolerances.iter().enumerate() {
            let available: usize = histograms[index]
                .iter()
                .map(|totals| totals[0] as usize)
                .sum();
            if available < needed {
                continue;
            }
            let mut count = 0usize;
            let mut sums = [0u64; 3];
            for (bucket, totals) in histograms[index].iter().enumerate() {
                let bucket_count = totals[0] as usize;
                if count + bucket_count >= needed {
                    selections.push(Selection {
                        tolerance,
                        cutoff_bucket: bucket,
                        remaining: needed - count,
                        sums,
                    });
                    break;
                }
                count += bucket_count;
                for channel in 0..3 {
                    sums[channel] += totals[channel + 1] as u64;
                }
            }
        }

        // The colours sitting in each selection's cutoff bucket, from which the
        // last `remaining` are taken in key order.
        let boundaries = fold_iso_luma_colors(
            base,
            max_tolerance,
            || selections.iter().map(|_| Vec::new()).collect::<Vec<_>>(),
            |boundaries, color, luma| {
                let key = selection.key(color, luma);
                let bucket = selection.bucket(key);
                let luma_delta = (luma - base_luma).abs();
                for (candidate, boundary) in selections.iter().zip(boundaries.iter_mut()) {
                    if bucket == candidate.cutoff_bucket
                        && luma_delta <= candidate.tolerance as f64 + 0.5
                    {
                        boundary.push(KeyedColor { key, color });
                    }
                }
            },
            |boundaries, pieces| {
                for (boundary, piece) in boundaries.iter_mut().zip(pieces) {
                    boundary.extend(piece);
                }
            },
        );

        selections
            .into_iter()
            .zip(boundaries)
            .map(|(mut selection, mut boundary)| {
                boundary.sort_unstable_by(compare_keyed_colors);
                for entry in boundary.iter().take(selection.remaining) {
                    for channel in 0..3 {
                        selection.sums[channel] += entry.color[channel] as u64;
                    }
                }
                let count = needed as f64;
                let mean = [
                    (selection.sums[0] as f64 / count).round() as u8,
                    (selection.sums[1] as f64 / count).round() as u8,
                    (selection.sums[2] as f64 / count).round() as u8,
                ];
                (selection.tolerance, mean)
            })
            .collect()
    }

    #[test]
    fn bytes_round_trip_through_rgba() {
        let bytes = [1u8, 2, 3, 4, 5];
        let rgba = bytes_to_rgba(&bytes);
        assert_eq!(rgba.len(), 8);
        assert_eq!(rgba_to_bytes(&rgba, Some(bytes.len())).unwrap(), bytes);
    }

    #[test]
    fn rgba_to_bytes_skips_transparent_pixels() {
        let rgba = [1, 2, 3, 255, 9, 9, 9, 0, 4, 5, 6, 255];
        assert_eq!(rgba_to_bytes(&rgba, None).unwrap(), vec![1, 2, 3, 4, 5, 6]);
        assert!(rgba_to_bytes(&rgba, Some(7)).is_err());
    }

    #[test]
    fn bytes_round_trip_through_grayscale_rgba() {
        let bytes = [0u8, 0x5a, 0xff, 0x12];
        let rgba = bytes_to_grayscale_rgba(&bytes);
        assert_eq!(rgba.len(), bytes.len() * 4);
        assert_eq!(grayscale_rgba_to_bytes(&rgba, None).unwrap(), bytes);
    }

    #[test]
    fn grayscale_rgba_to_bytes_rejects_color_and_skips_transparent() {
        let rgba = [7, 7, 7, 255, 9, 9, 9, 0, 3, 3, 3, 255];
        assert_eq!(grayscale_rgba_to_bytes(&rgba, None).unwrap(), vec![7, 3]);
        assert_eq!(grayscale_rgba_to_bytes(&rgba, Some(1)).unwrap(), vec![7]);
        assert!(grayscale_rgba_to_bytes(&rgba, Some(3)).is_err());
        assert!(grayscale_rgba_to_bytes(&[1, 2, 3, 255], None).is_err());
    }

    #[test]
    fn westside_ecdc_rgb_vs_grayscale_sizes() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../goldenfiles/records/lori-asha-westside-single45-hq/lori-asha-westside-single45-hq.ecdc"
        ))
        .unwrap();

        let rgb = bytes_to_rgba(&bytes);
        let grayscale = bytes_to_grayscale_rgba(&bytes);

        println!("ecdc payload: {} bytes", bytes.len());
        println!(
            "rgb colour:   {} pixels, {} bytes RGBA",
            rgb.len() / 4,
            rgb.len()
        );
        println!(
            "grayscale:    {} pixels, {} bytes RGBA",
            grayscale.len() / 4,
            grayscale.len()
        );

        assert_eq!(rgb.len() / 4, pixel_count_for_byte_length(bytes.len()));
        assert_eq!(grayscale.len() / 4, bytes.len());
        assert_eq!(rgba_to_bytes(&rgb, Some(bytes.len())).unwrap(), bytes);
        assert_eq!(grayscale_rgba_to_bytes(&grayscale, None).unwrap(), bytes);

        let out_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/fixtures");
        std::fs::create_dir_all(&out_dir).unwrap();

        for (name, rgba) in [("rgb", &rgb), ("grayscale", &grayscale)] {
            let side = square_side_for_pixel_count(rgba.len() / 4);
            let png_bytes = rgba_to_square_png(rgba).unwrap();
            let path = out_dir.join(format!("lori-asha-westside-single45-hq.{name}.png"));
            std::fs::write(&path, &png_bytes).unwrap();
            println!(
                "{name} png:    {side}x{side}, {} bytes -> {}",
                png_bytes.len(),
                path.display()
            );

            let decoded = square_png_to_rgba(&png_bytes).unwrap();
            assert_eq!(
                &decoded[..rgba.len()],
                &rgba[..],
                "{name} png did not round-trip"
            );
            assert!(decoded[rgba.len()..].iter().all(|&b| b == 0));
        }
    }

    const PINK: [u8; 3] = [0xff, 0xc0, 0xcb];

    #[test]
    fn toned_palette_round_trips() {
        let palette = TonedPalette::new(PINK, 0, 8).unwrap();
        let bytes = [0u8, 0x5a, 0xff, 0x12, 0x34];
        let rgba = palette.bytes_to_rgba(&bytes);
        assert_eq!(rgba.len() / 4, 5); // 40 bits at 8 bits/pixel

        for chunk in rgba.chunks_exact(4) {
            let luma = rec709_luma_of([chunk[0], chunk[1], chunk[2]]).round();
            assert_eq!(luma, rec709_luma_of(PINK).round());
        }

        assert_eq!(
            palette.rgba_to_bytes(&rgba, Some(bytes.len())).unwrap(),
            bytes
        );
    }

    #[test]
    #[ignore] // slow: builds large iso-luma palettes; run with --ignored
    fn westside_ecdc_pink_toned_size() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../goldenfiles/records/lori-asha-westside-single45-hq/lori-asha-westside-single45-hq.ecdc"
        ))
        .unwrap();

        // ±16 luma yields ~2.2M iso-tone colours -> 21 bits/pixel (1.14x RGB).
        let tolerance = 16u8;
        let target_bits = 21;
        let palette = TonedPalette::new(PINK, tolerance, target_bits).unwrap();

        println!(
            "selected: ±{tolerance} luma, {} bits/pixel, max chroma drift {:.1} RGB units",
            palette.bits_per_pixel(),
            palette.max_drift()
        );

        let rgba = palette.bytes_to_rgba(&bytes);
        let rgb_pixels = pixel_count_for_byte_length(bytes.len());
        let toned_pixels = rgba.len() / 4;
        println!(
            "rgb colour: {rgb_pixels} pixels, pink toned: {toned_pixels} pixels ({:.2}x)",
            toned_pixels as f64 / rgb_pixels as f64
        );
        assert!(
            toned_pixels * 3 <= rgb_pixels * 4,
            "more than 1/3 larger than RGB"
        );

        let png_bytes = rgba_to_square_png(&rgba).unwrap();
        let side = square_side_for_pixel_count(toned_pixels);
        let out_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/fixtures");
        std::fs::create_dir_all(&out_dir).unwrap();
        let path = out_dir.join("lori-asha-westside-single45-hq.pink-toned.png");
        std::fs::write(&path, &png_bytes).unwrap();
        println!(
            "pink png:   {side}x{side}, {} bytes -> {}",
            png_bytes.len(),
            path.display()
        );

        let decoded = square_png_to_rgba(&png_bytes).unwrap();
        assert_eq!(
            palette.rgba_to_bytes(&decoded, Some(bytes.len())).unwrap(),
            bytes,
            "pink toned png did not round-trip"
        );
    }

    #[test]
    // Sweeps the full luma-tolerance range building palettes up to ~16M
    // colours; runs for well over a minute, so it is excluded from the
    // default suite. Run explicitly with `--ignored` when needed.
    #[ignore]
    fn pink_iso_luma_capacity_ceiling() {
        for tol in [0u8, 2, 4, 8, 16, 32, 64, 128, 255] {
            let n = TonedPalette::candidates(PINK, tol).len();
            println!(
                "±{tol:>3} luma: {n:>8} colours, max {:.1} bits/pixel, size {:.2}x RGB",
                (n as f64).log2().floor(),
                24.0 / (n as f64).log2().floor()
            );
        }
    }

    /// Deterministic pseudo-random payload, uniform like compressed/encrypted data.
    fn test_payload(len: usize) -> Vec<u8> {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (state >> 56) as u8
            })
            .collect()
    }

    #[test]
    #[ignore] // slow: builds large iso-luma palettes; run with --ignored
    fn balanced_config_trades_luma_for_chroma() {
        let config = TonedConfig::balanced(PINK, 1.25).unwrap();
        assert_eq!(config.ordering, ToneOrdering::ChromaProximity);
        assert_eq!(config.bits_per_pixel, 20); // ceil(24 / 1.25)
        assert!(
            config.luma_tolerance > 0,
            "flat luma cannot fit 2^20 colours"
        );

        let balanced = TonedPalette::from_config(config).unwrap();
        let unbalanced = TonedPalette::new(PINK, config.luma_tolerance, 21).unwrap();
        let err = |p: &TonedPalette| chroma_distance(p.mean_color(), PINK);
        println!(
            "balanced: ±{} luma, mean {:?} (chroma err {:.1}); 21-bit base-proximity mean {:?} (chroma err {:.1})",
            config.luma_tolerance,
            balanced.mean_color(),
            err(&balanced),
            unbalanced.mean_color(),
            err(&unbalanced)
        );
        assert!(
            err(&balanced) < err(&unbalanced),
            "balanced palette should sit closer to the base tone's chroma"
        );
    }

    #[test]
    #[ignore] // slow: builds large iso-luma palettes; run with --ignored
    fn chroma_ordered_palette_round_trips_exactly() {
        let config = TonedConfig {
            base: PINK,
            luma_tolerance: 16,
            bits_per_pixel: 21,
            ordering: ToneOrdering::ChromaProximity,
        };
        let palette = TonedPalette::from_config(config).unwrap();
        let bytes = test_payload(4093); // prime length -> partial final pixel

        let rgba = palette.bytes_to_rgba(&bytes);
        assert_eq!(
            palette.rgba_to_bytes(&rgba, Some(bytes.len())).unwrap(),
            bytes
        );
    }

    #[test]
    #[ignore] // slow: builds large iso-luma palettes; run with --ignored
    fn balanced_palette_rebuilt_from_config_decodes_exactly() {
        let bytes = test_payload(10_007);
        let encoder = TonedPalette::balanced(PINK, 1.25).unwrap();
        let rgba = encoder.bytes_to_rgba(&bytes);

        // The decode side only knows the config; rebuilding must yield the
        // identical palette and recover the byte stream exactly.
        let decoder = TonedPalette::from_config(encoder.config()).unwrap();
        assert_eq!(
            decoder.rgba_to_bytes(&rgba, Some(bytes.len())).unwrap(),
            bytes
        );

        // And through PNG encode/decode, including transparent padding.
        let png_bytes = rgba_to_square_png(&rgba).unwrap();
        let decoded_rgba = square_png_to_rgba(&png_bytes).unwrap();
        assert_eq!(
            decoder
                .rgba_to_bytes(&decoded_rgba, Some(bytes.len()))
                .unwrap(),
            bytes
        );
    }

    #[test]
    #[ignore] // slow: builds large iso-luma palettes; run with --ignored
    fn balanced_palettes_round_trip_across_bases_and_budgets() {
        for base in [
            PINK,
            [0x20, 0x60, 0xc0],
            [0x10, 0x10, 0x10],
            [0xf0, 0xf0, 0xf0],
        ] {
            for max_size_factor in [1.2, 1.5, 3.0] {
                let palette = TonedPalette::balanced(base, max_size_factor).unwrap();
                assert!(24.0 / palette.bits_per_pixel() as f64 <= max_size_factor + 1e-9);

                let bytes = test_payload(257);
                let rgba = palette.bytes_to_rgba(&bytes);
                assert_eq!(
                    palette.rgba_to_bytes(&rgba, Some(bytes.len())).unwrap(),
                    bytes,
                    "round trip failed for base {base:?} at {max_size_factor}x"
                );
            }
        }
    }

    #[test]
    #[ignore] // slow: builds large iso-luma palettes; run with --ignored
    fn westside_ecdc_balanced_pink() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../goldenfiles/records/lori-asha-westside-single45-hq/lori-asha-westside-single45-hq.ecdc"
        ))
        .unwrap();

        let palette = TonedPalette::balanced(PINK, 1.25).unwrap();
        let config = palette.config();
        println!(
            "balanced: ±{} luma, {} bits/pixel, mean colour {:?}, max drift {:.1}",
            config.luma_tolerance,
            config.bits_per_pixel,
            palette.mean_color(),
            palette.max_drift()
        );

        let rgba = palette.bytes_to_rgba(&bytes);
        let png_bytes = rgba_to_square_png(&rgba).unwrap();
        let out_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/fixtures");
        std::fs::create_dir_all(&out_dir).unwrap();
        let path = out_dir.join("lori-asha-westside-single45-hq.pink-balanced.png");
        std::fs::write(&path, &png_bytes).unwrap();
        let side = square_side_for_pixel_count(rgba.len() / 4);
        println!(
            "balanced png: {side}x{side}, {} bytes -> {}",
            png_bytes.len(),
            path.display()
        );

        let decoded = square_png_to_rgba(&png_bytes).unwrap();
        let decoder = TonedPalette::from_config(config).unwrap();
        assert_eq!(
            decoder.rgba_to_bytes(&decoded, Some(bytes.len())).unwrap(),
            bytes,
            "balanced pink png did not round-trip"
        );
    }

    /// The iso-luma count as the walk of the red-green rows found it.
    fn full_walk_count(base: [u8; 3], luma_tolerance: u8) -> usize {
        let (min, max) = iso_luma_window(base, luma_tolerance);
        let mut count = 0usize;
        for r in 0..=255u16 {
            for g in 0..=255u16 {
                if let Some((low, high)) = iso_luma_blue_range(red_green_luma(r, g), min, max) {
                    count += usize::from(high - low + 1);
                }
            }
        }
        count
    }

    const TOLERANCE_LADDER: [u8; 12] = [0, 1, 2, 4, 8, 16, 32, 48, 64, 96, 128, 255];

    /// Gamut corners, greys, the house tones and a spread of other colours.
    fn class_test_bases(spread: usize) -> Vec<[u8; 3]> {
        let mut bases = vec![
            [0, 0, 0],
            [255, 255, 255],
            [1, 1, 1],
            [254, 254, 254],
            [128, 128, 128],
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [255, 255, 0],
            [0, 255, 255],
            [255, 0, 255],
            PINK,
            [0x1E, 0x0B, 0x2E],
            [0xF2, 0xEE, 0xE5],
            [0xFF, 0x25, 0x82],
        ];
        let mut state = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..spread {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            bases.push([state as u8, (state >> 8) as u8, (state >> 16) as u8]);
        }
        bases
    }

    #[test]
    fn class_counts_match_the_row_walk() {
        for base in class_test_bases(8) {
            let counts = iso_luma_counts(base, &TOLERANCE_LADDER);
            for (&tolerance, &count) in TOLERANCE_LADDER.iter().zip(&counts) {
                assert_eq!(
                    count,
                    full_walk_count(base, tolerance),
                    "{base:?} ±{tolerance}"
                );
            }
        }
    }

    #[test]
    fn class_selection_matches_the_full_walk() {
        for base in class_test_bases(4) {
            for (tolerance, bits_per_pixel) in [(1u8, 8u32), (4, 12), (16, 14), (64, 12), (255, 10)] {
                let needed = 1usize << bits_per_pixel;
                let available = iso_luma_count(base, tolerance);
                if available < needed {
                    continue;
                }
                assert!(
                    select_nearest_chroma(base, tolerance, needed)
                        == select_by_full_walk(
                            base,
                            tolerance,
                            needed,
                            available,
                            ToneOrdering::ChromaProximity
                        ),
                    "{base:?} ±{tolerance} at {bits_per_pixel} bits"
                );
            }
        }
    }

    #[test]
    fn class_means_match_the_full_walk() {
        for base in class_test_bases(4) {
            for bits_per_pixel in [12u32, 16] {
                let needed = 1usize << bits_per_pixel;
                for max_tolerance in [16u8, 64] {
                    assert_eq!(
                        balanced_candidate_means(base, max_tolerance, needed, &TOLERANCE_LADDER),
                        full_walk_means(base, max_tolerance, needed, &TOLERANCE_LADDER),
                        "{base:?} up to ±{max_tolerance} at {bits_per_pixel} bits"
                    );
                }
            }
        }
    }

    /// The groove's own size: twenty bits per pixel, from the balanced
    /// configuration of each base.
    #[test]
    #[ignore] // slow: full walks of 20-bit palettes; run with --release --ignored
    fn class_palettes_match_the_full_walk_at_twenty_bits() {
        let needed = 1usize << 20;
        for base in class_test_bases(48) {
            let config = TonedConfig::balanced(base, 1.2).unwrap();
            let max_tolerance = TOLERANCE_LADDER
                .into_iter()
                .find(|&tol| full_walk_count(base, tol) >= needed * 8)
                .unwrap_or(255);
            assert_eq!(
                balanced_candidate_means(base, max_tolerance, needed, &TOLERANCE_LADDER),
                full_walk_means(base, max_tolerance, needed, &TOLERANCE_LADDER),
                "{base:?} means"
            );
            let available = full_walk_count(base, config.luma_tolerance);
            assert!(
                TonedPalette::from_config(config).unwrap().colors
                    == select_by_full_walk(
                        base,
                        config.luma_tolerance,
                        needed,
                        available,
                        ToneOrdering::ChromaProximity
                    ),
                "{base:?} palette at ±{}",
                config.luma_tolerance
            );
        }
    }

    #[test]
    fn hex_colors_normalize() {
        assert_eq!(normalized_hex_color(Some("#abc")), "#AABBCC");
        assert_eq!(normalized_hex_color(Some("112233")), "#112233");
        assert_eq!(normalized_hex_color(None), "#FFFFFF");
        assert_eq!(normalized_hex_color(Some("nope")), "#FFFFFF");
    }
}

