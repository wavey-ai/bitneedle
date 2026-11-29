use anyhow::{bail, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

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
/// spans. A clock carries one palette per pocket — thirty for a 12 + 18
/// wheel, sixty with track gaps — so eight meant every decode evicted its
/// own palettes as it built them and the next one rebuilt all of them.
/// Sized to a wheel now.
///
/// A palette holds `2^bits_per_pixel` colours, so a twenty-bit palette takes
/// megabytes. This constant is a ceiling on a cache that holds the palettes of
/// the current cut, and that cut uses each of them.
const PALETTE_CACHE_CAPACITY: usize = 64;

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
#[cfg(test)]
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

/// The `needed` colours of the window nearest the base tone in chroma, in
/// key order. These are the colours a walk of the whole window picks.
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

    let selection = SelectionBase::new(base, ordering);
    let histogram = fold_iso_luma_colors(
        base,
        luma_tolerance,
        || vec![0u32; PALETTE_SELECTION_BUCKETS],
        |histogram, color, luma| {
            histogram[selection.bucket(selection.key(color, luma))] += 1;
        },
        |histogram, piece| {
            for (total, part) in histogram.iter_mut().zip(piece) {
                *total += part;
            }
        },
    );
    let mut cumulative = 0usize;
    let cutoff_bucket = histogram
        .iter()
        .position(|&count| {
            cumulative += count as usize;
            cumulative >= needed
        })
        .expect("available palette colours must occupy a selection bucket");

    let candidates = fold_iso_luma_colors(
        base,
        luma_tolerance,
        Vec::new,
        |selected, color, luma| {
            let key = selection.key(color, luma);
            if selection.bucket(key) <= cutoff_bucket {
                selected.push(KeyedColor { key, color });
            }
        },
        |selected, piece| selected.extend(piece),
    );

    // The bucket is monotone in the key, so bucket order then key order is
    // the full key order: place each candidate in its bucket's run and sort
    // the runs separately (and in parallel), then cut at `needed`. The same
    // palette one big sort would give, in a fraction of the time.
    let mut starts = Vec::with_capacity(cutoff_bucket + 2);
    let mut offset = 0usize;
    for &count in &histogram[..=cutoff_bucket] {
        starts.push(offset);
        offset += count as usize;
    }
    starts.push(offset);
    let mut cursors = starts[..=cutoff_bucket].to_vec();
    let mut placed = vec![
        KeyedColor {
            key: 0.0,
            color: [0; 3]
        };
        cumulative
    ];
    for entry in candidates {
        let cursor = &mut cursors[selection.bucket(entry.key)];
        placed[*cursor] = entry;
        *cursor += 1;
    }
    let mut runs = Vec::with_capacity(cutoff_bucket + 1);
    let mut rest = placed.as_mut_slice();
    for bucket in 0..=cutoff_bucket {
        let (run, tail) = rest.split_at_mut(starts[bucket + 1] - starts[bucket]);
        rest = tail;
        if run.len() > 1 {
            runs.push(run);
        }
    }
    sort_slices_by(runs, compare_keyed_colors);
    placed.truncate(needed);
    Ok(placed.into_iter().map(|entry| entry.color).collect())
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
pub use span::{decode_toned_spans, ToneSpan};

pub mod clock;
pub use clock::{
    decode_toned_clock, decode_toned_clock_raster, encode_toned_clock, pixel_angle, pixel_radius,
    ClockSlot, ToneClock, TONE_CLOCK_MAX_SLOTS, TONE_CLOCK_MIN_SLOTS,
    TONE_CLOCK_ROTATION_UNITS_PER_TURN,
};

pub mod field;
pub use field::{
    decode_toned_field, dequantize_5bit, encode_toned_field, quantize_5bit, tone_field_spans,
    ToneField, TONE_FIELD_DEFAULT_FEEDBACK_Q8, TONE_FIELD_DEFAULT_GAP_LIGHTNESS_Q8,
    TONE_FIELD_DEFAULT_GRID, TONE_FIELD_MAX_FEEDBACK_Q8, TONE_FIELD_MAX_GRID,
    TONE_FIELD_MIN_GRID,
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
    #[cfg(test)]
    fn enumerate_iso_luma(base: [u8; 3], luma_tolerance: u8) -> Vec<[u8; 3]> {
        let mut colors = Vec::new();
        visit_iso_luma_colors(base, luma_tolerance, |color, _| colors.push(color));
        colors
    }

    /// Process-wide cached palette for `config`. Palettes are deterministic
    /// and immutable, so encode, decode and metadata layers share one build
    /// per config instead of recomputing it.
    pub fn shared(config: TonedConfig) -> Result<Arc<Self>> {
        let cache = PALETTE_CACHE
            .get_or_init(|| Mutex::new(BoundedCache::with_capacity(PALETTE_CACHE_CAPACITY)));
        // A poisoned cache is still a cache: a panic elsewhere must not take
        // every later encode down with it, least of all across the FFI
        // boundary this is called over.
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

        let colors = select_palette_colors(base, luma_tolerance, bits_per_pixel, ordering)?;

        Ok(Self {
            config,
            colors,
            index_of: OnceLock::new(),
        })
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

    /// The configuration this palette was built from. Rebuilding from it is
    /// deterministic, so it is all a decoder needs.
    pub fn config(&self) -> TonedConfig {
        self.config
    }

    /// Number of colours in the palette (`2^bits_per_pixel`).
    pub fn len(&self) -> usize {
        self.colors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.colors.is_empty()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_palette(config: TonedConfig) -> Vec<[u8; 3]> {
        let selection = SelectionBase::new(config.base, config.ordering);
        let mut keyed = TonedPalette::enumerate_iso_luma(config.base, config.luma_tolerance)
            .into_iter()
            .map(|color| KeyedColor {
                key: selection.key(color, rec709_luma_of(color)),
                color,
            })
            .collect::<Vec<_>>();
        let needed = 1usize << config.bits_per_pixel;
        if keyed.len() > needed {
            keyed.select_nth_unstable_by(needed - 1, compare_keyed_colors);
            keyed.truncate(needed);
        }
        keyed.sort_unstable_by(compare_keyed_colors);
        keyed.into_iter().map(|entry| entry.color).collect()
    }

    #[test]
    fn streamed_palette_matches_materialized_selection() {
        for ordering in [ToneOrdering::BaseProximity, ToneOrdering::ChromaProximity] {
            let config = TonedConfig {
                base: [214, 89, 143],
                luma_tolerance: 4,
                bits_per_pixel: 12,
                ordering,
            };
            let streamed = TonedPalette::from_config(config).unwrap();
            assert_eq!(streamed.colors, reference_palette(config));
        }
    }

    #[test]
    fn class_palettes_match_materialized_selection() {
        let bases = [
            [0, 0, 0],
            [255, 255, 255],
            [128, 128, 128],
            [255, 0, 0],
            [0, 0, 255],
            [0xFF, 0x25, 0x82],
            [0x1E, 0x0B, 0x2E],
            [0xF2, 0xEE, 0xE5],
            [37, 201, 90],
        ];
        for base in bases {
            for (luma_tolerance, bits_per_pixel) in [(1u8, 8u32), (8, 12), (32, 14), (255, 10)] {
                assert_eq!(
                    iso_luma_count(base, luma_tolerance),
                    TonedPalette::enumerate_iso_luma(base, luma_tolerance).len(),
                    "{base:?} ±{luma_tolerance}"
                );
                let config = TonedConfig {
                    base,
                    luma_tolerance,
                    bits_per_pixel,
                    ordering: ToneOrdering::ChromaProximity,
                };
                let Ok(palette) = TonedPalette::from_config(config) else {
                    continue;
                };
                assert!(
                    palette.colors == reference_palette(config),
                    "{base:?} ±{luma_tolerance} at {bits_per_pixel} bits"
                );
            }
        }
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

/// Decodes an 8-bit RGBA PNG into its raw RGBA buffer.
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
