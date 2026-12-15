# record-package (`WVP1`)

`WVP1` (`.wvp`) is the binary transport container for Bitneedle 1.0 picture-record components.

A package holds one `WVR1` rim descriptor and one `WVA1` groove audio stream. It may also hold a `WVS1` sidecar and a lossless `ArtworkBase` `576 x 576` PNG section whose active program groove pixels are zeroed out for high-ratio PNG compression.

```text
WVP1 (.wvp)
├── 1: WVR1 (rim descriptor + RS parity)
├── 2: WVA1 (FrameHeaderV2 groove audio stream)
├── 3: WVS1 (optional DeflateRaw sidecar)
└── 4: ARTWORK (optional lossless 576 x 576 ArtworkBase PNG)
```

`encode_package_from_png_with_artwork` packs a rendered record PNG into a `.wvp` file, and `reconstruct_png_from_package` rebuilds the `576 x 576` RGBA record image pixel-for-pixel.

See [`../bitneedle-format/bitneedle-picture-record-format-1.0.txt`](../bitneedle-format/bitneedle-picture-record-format-1.0.txt) (Section 15) for the normative wire layout.

## Licence

This crate is source-available under the **Wavey Artist Source Licence** (`LICENSE`). Patent pending. All patent rights are reserved except as expressly granted by the licence. Commercial licensing: `label@yl.vin`. This crate is not open-source software.
