# bytes2rgb

Color, integer luma, and continuous tone-field (`toned-v3`) pixel coding for Bitneedle 1.0 picture records.

This crate packs and recovers byte streams in `576 x 576` RGBA buffers:

* Direct 24-bit RGB (`3` bytes/pixel) and 8-bit grayscale (`1` byte/pixel) packing.
* Continuous `N x N` (`1..=64`) `ToneField` (`toned-v3`) groove modulation using integer `Q8` bilinear interpolation, equal-span mixed-radix RGB cubes, and lossless causal blue-noise error feedback.
* Zero-dependency planar Clamped-Gradient and prefix-tree `5`-bit cell compression (`pack_q5_cells_delta` and `unpack_q5_cells_delta`).
* Pure-integer Rec. 709 `Q8` luma (`54*R + 183*G + 19*B`) for cross-platform steganographic pair scoring.

(`2-2-2` RGB-LSB metadata pixel coding lives in `record-descriptor`.)

## Licence

This crate is source-available under the **Wavey Artist Source Licence** (`LICENSE`). Individual artists and artist-controlled entities may use it free of charge to create and sell records containing their own work. Record labels, platforms, hosted services, technology providers, and other commercial users require a separate licence from Wavey Inc.

Patent pending. All patent rights are reserved except as expressly granted by the licence. Commercial licensing: `label@yl.vin`. This crate is not open-source software.
