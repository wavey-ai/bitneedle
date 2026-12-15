# record-proof (`WVPF`)

Print-calibration target generator for `576 x 576` Bitneedle 1.0 picture records.

`record-proof` reads a rendered `576 x 576` record PNG and writes a proof PNG that preserves the central disc byte-for-byte while adding mini-record color-calibration targets in the four corners:

```sh
cargo run -p record-proof -- path/to/name.record.png
cargo run -p record-proof -- in.png out.png --json
```

* **Top-left corner (`WVPF` QR target):** Binary QR code (error-correction level M) carrying the `WVPF` proof configuration (`single45`, `lp`, or `ten` profile code, layout geometry, and sampled `ProofToneField` reference swatches for `toned-v3` grooves).
* **Remaining three corners:** Mirrored annular swatch rings with registration markers, black/white/gray/RGBCMY structural references, and expected groove modulation swatches so a print scanner can fit color-correction matrices before decoding a printed disc.

## Licence

This crate is source-available under the **Wavey Artist Source Licence** (`LICENSE`). Patent pending. All patent rights are reserved except as expressly granted by the licence. Commercial licensing: `label@yl.vin`. This crate is not open-source software.
