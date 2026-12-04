# Tone field (`toned-v3`)

> **Licence & Patent Notice:** All `toned-v3` and `2-2-2` RGB-LSB code, tooling, and documentation across this workspace are **patent pending** and licensed under the **Wavey Artist Source Licence** (`LICENSE` / `LICENSE-ARTIST`). They are **not** open-source software and carry **no** Apache-2.0 or other open-source patent licence. Commercial licensing: `licence@yl.vin`.

A **tone field** (`toned-v3`, payload encoding code `3`, BRD1 segment `42`) replaces the discrete radial/angular pockets and multi-megabyte iso-luma lookup tables of `toned-v2` with a continuous `N × N` (`1..=64`) RGB background map evaluated at every groove pixel by pure integer bilinear interpolation, O(1) equal-span RGB cube coding, and 100% lossless causal blue-noise error feedback.

`toned-v1` remains supported for single-colour records. `toned-v2` (payload encoding code `2`, BRD1 segment `32`) has been retired from runtime authoring and decoding code and is retained only in git history and [`tone-clock.md`](./tone-clock.md).

## Why we replaced the 43-pocket tone wheel (`toned-v2`)

1. **Eliminates pocket seams, colour bleed, and halos:**
   A `[11, 14, 18]` wheel divides the disc into ~40 × 45 px pockets, each represented by a single colour. Whenever album artwork has a sharp silhouette, face, or typography crossing a pocket, the pocket average sprays speckles across the boundary (e.g., magenta bleeding into white or a bright halo behind dark hair). A `32 × 32` bilinear field tracks the actual underlying artwork smoothly at every groove pixel `(x, y)` in ~540–650 bytes (Brotli-compressed 5-bit delta grid).
2. **~750–1,900× faster encode & decode, zero palette RAM:**
   `toned-v2` builds up to 86 one-million-colour lookup tables (`2^20` entries, 3–11 MB each) taking **1.0–2.4 s** natively and **3–10 s** in single-threaded WASM, forcing editors to draw fake flat `grooveTonePreview` pixels while editing. `toned-v3` uses pure O(1) integer arithmetic per pixel — **1–4 ms** encode and **1–4 ms** decode with zero palette RAM — enabling exact lossless grooves live in the editor and instant round-trip proof verification.
3. **100% cross-platform determinism (zero `atan2` / `libm` ULP hazard):**
   `toned-v2` classifies pixels via floating-point `atan2` and `hypot`, where a 1-ULP difference across `libm` implementations on a pocket boundary can misclassify a pixel. `toned-v3` uses strictly integer fixed-point bilinear interpolation (`>> 16`) and integer arithmetic throughout, so x86, ARM, and WASM agree bit-for-bit on every pixel.
4. **Zero colour cast on pure black and pure white:**
   For any `bits_per_pixel` in `1..=24`, channel spans `(span_r, span_g, span_b)` are the tightest equal-within-one triple satisfying `span_r * span_g * span_b >= 2^bpp` (e.g., `41×40×40` at 16 bpp, `64×64×64` at 18 bpp, `102×102×101` at 20 bpp, `128×128×128` at 21 bpp). Because all three channels share the same width (±1), clamping against `0` or `255` never shifts hue into magenta, red, or green casts.
5. **100% lossless causal blue-noise error feedback:**
   Because the spiral is traced in deterministic order `0, 1, …, i`, the decoder already knows `actual[i - 1]` (read from the PNG) and `bg[i - 1]` (from the field). Shifting pixel `i`'s window centre by `-feedback * clamp(actual[i - 1] - bg[i - 1], -96, 96)` is strictly reversible while converting low-frequency white-noise speckle into fine blue noise that integrates cleanly to the target tone at viewing distance.
6. **Adaptive `bits_per_pixel` (`16..=20`) with 0.0% maximum capacity loss:**
   `record-render` automatically selects the lowest `bpp` in `16..=20` that still keeps clean turn spacing (~1.75 px/turn daylight between adjacent turns):
   - Short and medium sides cut at **16–18 bpp** (4×–16× smaller colour volume around the artwork, cutting viewing-distance ΔE by 40–69%).
   - Full sides automatically step up to **20 bpp** (exact same physical capacity as `toned-v2`: ~330 KB on 7", ~412 KB on 10", ~457 KB on 12", with optional 21 bpp headroom if needed).

## Preserving the physical spiral groove look (avoiding flat "dither")

A groove reads as a physical vinyl spiral — rather than flat halftone dither — because of **two visual cues**:
1. **Daylight between turns:** Our adaptive `bpp` rule only steps down from `20 → 18 → 16` bpp while the spiral still maintains ≥ ~1.75 px/turn spacing, preserving a clean 1-px gap of untouched artwork between turns.
2. **Finish-appropriate contrast against the background:**
   - **MATTE** sets the field directly to the artwork (`bg = art`), intentionally hiding the groove into the picture.
   - **LIGHT / REFLECT** lifts the field's lightness (or applies a subtle twin-highlight diagonal vinyl sheen across the `32 × 32` grid) so every turn gleams cleanly against the untouched artwork in the intergroove gap — giving unmistakable, crisp spiral grooves with far less confetti noise than `toned-v2`.
   - **FIXED** uses a `1 × 1` raw 8-bit grid (`grid_size = 1`, 3 bytes) for a classic solid-colour groove.

## Benchmark summary (225 KB real ECDC on 576 × 576 Rev-4 LP)

Every variant below passed exact bit-for-bit lossless round-trip verification (`decoded == payload`).

| Artwork | Method | BPP | Encode | Decode | Wire | Viewing ΔE (5×5 blur) |
|---|---|---:|---:|---:|---:|---:|
| `poster` (sharp magenta/white/LCD) | `toned-v2` 43-pocket | 20 | 1,068 ms | 2,447 ms | 365 B | 16.84 |
| `poster` | `toned-v3` continuous field | 20 | **2 ms** | **1 ms** | 572 B | **15.04** |
| `poster` | `toned-v3` adaptive | 16 | **1 ms** | **1 ms** | 572 B | **11.45** |
| `venue` (dark portrait + sharp face) | `toned-v2` 43-pocket | 20 | 1,542 ms | 1,678 ms | 365 B | 8.67 |
| `venue` | `toned-v3` continuous field | 20 | **4 ms** | **2 ms** | 541 B | **7.21** |
| `venue` | `toned-v3` adaptive | 16 | **3 ms** | **4 ms** | 541 B | **2.72** |
| `neon-pink` (vivid gradient) | `toned-v2` 43-pocket | 20 | 1,955 ms | 1,833 ms | 365 B | 3.86 |
| `neon-pink` | `toned-v3` adaptive | 16 | **1 ms** | **1 ms** | 581 B | **1.77** |
| `overlay` (dark crowd + highlights) | `toned-v2` 43-pocket | 20 | 1,633 ms | 1,956 ms | 365 B | 4.36 |
| `overlay` | `toned-v3` adaptive | 16 | **2 ms** | **2 ms** | 651 B | **1.60** |

## Toned Lead-In, Silent Groove, and Run-Out (`2-2-2` RGB-LSB)

All non-programme groove bands — **lead-in**, **silent groove**, and **run-out / locked groove** — share a unified, self-bootstrapping **6-bit `2-2-2` RGB-LSB** pixel coding (`R & 3`, `G & 3`, `B & 3`):

- **Zero bootstrap penalty, zero palettes:** A cold decoder reads `level = ((r & 3) << 4) | ((g & 3) << 2) | (b & 3)` directly without needing the tone field or a lookup-table palette, keeping the exact 6 bpp capacity of the former greyscale ladder.
- **Continuous toning + subtle vinyl prominence:** Lead-in and run-out sample the `32 × 32` tone field continuously around the rim and label with a gentle vinyl contrast accent (subtle +14% lift on dark/mid artwork, -14% dip on bright/white artwork, 12% desaturation) so they read slightly more clearly than the play groove like a real pressed record without clashing as a harsh mid-grey stripe.
- **Causal blue-noise dither across written and empty pixels:** Written BRD1 descriptor pixels and empty unused carrier pixels (including the silent groove) run through one continuous causal blue-noise pass, eliminating seams at the end of the descriptor and matching the natural grain of the programme groove.
- **Invisible sidecar writes:** Sidecars writing into `leadIn`, `silentGroove`, or `trailer` snap only the bottom 2 bits of each already-painted pixel (`±2/255`), preserving the artwork toning and dither in place.

## Wire format & code map

See Sections 7.1 and 8.4 of [draft-bitneedle-picture-record-format-07.txt](../../bitneedle-format/draft-bitneedle-picture-record-format-07.txt) for the normative specification.

- `record-groove/src/field.rs` (Wavey Artist Source Licence): full `toned-v3` encoder & decoder (`ToneField`, `tone_field_spans`, `quantize_5bit`, `dequantize_5bit`, `encode_toned_field`, `decode_toned_field`).
- `bytes2rgb/src/field.rs` (Wavey Artist Source Licence): blind decoder counterpart (`ToneField`, `tone_field_spans`, `quantize_5bit`, `dequantize_5bit`, `decode_toned_field`).
- `record-descriptor/src/lib.rs` (Wavey Artist Source Licence): `PAYLOAD_ENCODING_TONED_V3` (`"toned-v3"`, code `3`), `SEGMENT_TONE_FIELD_MAP` (`42`), `ToneFieldDescriptor`, `encode_tone_field_map`, `decode_tone_field_map`, Descriptor Identity Tag `18`, and `2-2-2` RGB-LSB decoder (`metadata_level_from_rgb`, `metadata_bytes_from_rgba`).
- `record-cut/src/descriptor/` (Wavey Artist Source Licence): encodes segment `42`, validates mutual exclusion with segment `22`, and provides `2-2-2` RGB-LSB raster encoding (`snap_channel_2bit`, `metadata_rgb_for_level`, `paint_metadata_bytes_with`, `paint_metadata_bytes_in_place`).
- `record-render/src/metadata_groove.rs` & `lib.rs` (Wavey Artist Source Licence): `RenderOptions::groove_tone_field` (`ToneFieldRenderInput`), `adaptive_tone_field_bpp`, continuous vinyl-accented + blue-noise-dithered lead-in, silent groove, and run-out/locked groove painting.
- `record-decode/src/lib.rs` (Wavey Artist Source Licence): decodes `2-2-2` lead-in/trailer descriptors and `toned-v3` records seamlessly back to exact BRS1 bytes.
- `record-sidecar/src/lib.rs` & `regions.rs` (Wavey Artist Source Licence): preserves `tone_field` across descriptor rewrites, embeds sidecar groove runs in place via `2-2-2` RGB-LSB, and calculates live groove pixel counts for carrier masks.
