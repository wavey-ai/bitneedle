# record-render

Reference `576 x 576` RGBA picture-record press and lossless multi-format exporter for Bitneedle 1.0 (`WVR1` + `WVA1`).

`record-render` fits `WVA1` audio streams onto the three physical vinyl profiles (`single45`, `ten`, and `lp`), traces integer `Q16.16` spirals (`Archimedean`, `VariPitch`, and `LoudnessVariPitch`), modulates `rgb` or `toned-v3` program grooves, and paints self-healing `2-2-2` RGB-LSB `WVR1` rim descriptors across the lead-in and IEC 60098 run-out bands.

## Lossless export formats

Every groove and carrier pixel stores exact bit patterns, and transparent alpha (`0`) marks the outer disc boundary and center spindle or dink cutout. Only lossless 8-bit RGBA formats preserve decodability.

`export::write_rgba` and `export::read_rgba` support:

| Format | Feature | Notes |
| --- | --- | --- |
| PNG | always enabled | Primary `576 x 576` RGBA record file format. |
| TIFF | `tiff` | Uncompressed RGBA. |
| BMP | `bmp` | Uncompressed `BITMAPV4HEADER` with alpha channel. |
| QOI | `qoi` | Fast lossless RGBA encode and decode. |
| WebP | `webp` | Lossless VP8L only. |
| TGA | `tga` | Run-length encoded RGBA. |
| PAM | `pnm` | Netpbm `P7` RGBA map. |
| Raw | `rgba` | `WVRGBA` header with width, height, and raw RGBA8 bytes. |

Run the format benchmark example with:

```sh
cargo run --release -p record-render --features all-formats --example export_formats
```

## License

This crate is source-available under the Wavey Artist Source Licence. Individual artists and artist-controlled entities may use it free of charge to create and sell records containing their own work. Record labels, platforms, hosted services, technology providers, and other commercial users require a separate license from Wavey Inc. Commercial licensing: `label@yl.vin`. This crate is not open-source software.
