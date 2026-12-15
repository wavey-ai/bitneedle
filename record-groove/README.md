# record-groove

Groove pixel encoding, continuous `toned-v3` color-field modulation, and OKLCH lightness utilities for Bitneedle 1.0 picture records.

This crate converts byte streams to and from RGBA pixels without coupling to disc profiles or spiral geometry.

## Pixel encodings

| Mode | Wire code | Density | Pixels for `N` bytes | Visual appearance |
| --- | ---: | --- | --- | --- |
| **RGB (`rgb`)** | `0` | `3` bytes/pixel (`24 bpp`) | `ceil(N / 3)` | Raw RGB data pixels |
| **Tone field (`toned-v3`)** | `1` | `bits_per_pixel / 8` bytes/pixel (`1..=24 bpp`, standard `16..=20 bpp`) | `ceil(N * 8 / bpp)` | Continuous `N x N` artwork or solid vinyl color with causal blue-noise feedback |
| **Grayscale helper** | n/a | `1` byte/pixel (`8 bpp`) | `N` | Neutral `R = G = B` pixels |

### Direct RGB (`groove_mode = 0`)

```rust,ignore
let rgba = record_groove::bytes_to_rgba(&bytes);
let recovered = record_groove::rgba_to_bytes(&rgba, Some(bytes.len()))?;
```

### Continuous tone field (`groove_mode = 1`, `toned-v3`)

`ToneField` evaluates an `N x N` (`1..=64`) RGB background grid (`1 x 1` for solid colored vinyl, `32 x 32` standard for full-bleed photography) using integer `Q8` bilinear interpolation, an equal-span RGB modulation cube (`span_r * span_g * span_b >= 2^bpp`), and causal blue-noise error feedback (`feedback_q8`, default `168`).

Grid cells compress without external libraries using planar Clamped-Gradient prediction and a complete prefix tree over 5-bit quantized residuals (`pack_q5_cells_delta` / `unpack_q5_cells_delta`).

```rust,ignore
use record_groove::{
    decode_toned_field, encode_toned_field, ToneField, TONE_FIELD_DEFAULT_FEEDBACK_Q8,
};

let field = ToneField::from_rgba(
    &artwork_rgba,
    576,
    576,
    32,
    18,
    TONE_FIELD_DEFAULT_FEEDBACK_Q8,
    0,
    vec![],
)?;
let groove_rgba = encode_toned_field(&bytes, &field, &coords, 576, 576)?;
let recovered = decode_toned_field(&groove_rgba, &field, &coords, 576, 576, Some(bytes.len()))?;
```

See [`../bitneedle-format/bitneedle-picture-record-format-1.0.txt`](../bitneedle-format/bitneedle-picture-record-format-1.0.txt) (Section 9) for the normative `toned-v3` specification.

## Licence

This crate is source-available under the **Wavey Artist Source Licence** (`LICENSE`). Individual artists and artist-controlled entities may use it free of charge to create and sell records containing their own work. Record labels, platforms, hosted services, technology providers, and other commercial users require a separate licence from Wavey Inc.

Patent pending. All patent rights are reserved except as expressly granted by the licence. Commercial licensing: `label@yl.vin`. This crate is not open-source software.
