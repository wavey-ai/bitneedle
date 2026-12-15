# Bitneedle picture record format 1.0 release checklist

## Completed for official `1.0.0` (`bitneedle-picture-record-format-1.0.txt`)

- [x] Adopted Bitneedle 1.0 wire identifiers (`WVR1`, `WVA1`, `WVG1`, `WVS1`, `WVD1`, `WVC1`, `WVP1`) across all 17 workspace crates at version `1.0.0`.
- [x] Standardized the UK and LP `7.24 mm` physical spindle hole (`SmallSpindle`) across all three physical profiles (`single45`, `ten`, and `lp`), retired `single45vintage`, and kept the US 45 `38.1 mm` dink (`LargeDink`) as an optional 7-inch center mode.
- [x] Added press-time ISO 3901 `TrackIsrc`, GS1 `GTIN`/`UPC`/`EAN` barcode, ISO 15707 `TrackIswc` (with modulo-10 check digit verification), ISO 8601 `release_date`, and `ContentAdvisory`/genre/BCP-47 language fields to `WVR1` core tag `0x02`.
- [x] Broke all post-press hash cycles by splitting `WVR1` into an immutable press core (`0x01..=0x07`) and a post-press mutable trailer (`0x10..=0x12`), with domain-separated commitments (`wavey.record.{wvr1-core,revolution,press,deferred,sidecar}.v1\0`).
- [x] Replaced floating-point spiral trigonometry with deterministic 64-bit integer `Q16.16` coordinates, `isqrt_u64`, and the frozen 257-entry `COS_Q24` cosine table, verified bit-identical between Rust `record-core` and JavaScript `ordinals`.
- [x] Added systematic interleaved `GF(256)` Reed-Solomon self-healing on `WVR1` rim descriptors and `WVS1` sidecar carriers, plus systematic Cauchy `GF(256)` packet-erasure parity in `WVG1` inter-track gap rings.
- [x] Upgraded `WVA1` groove packet framing to `FrameHeaderV2` with IEEE CRC-32, compact 11-byte binary `ECDC` wire configuration, rational `PlaybackSpeed`, and zero-nonce `NTE1` authenticated encryption.
- [x] Retired `toned-v1`, `MOSSNANO`, and Brotli across the entire format: `toned-v3` uses planar Clamped-Gradient prediction with a zero-dependency prefix-tree coder, and `WVS1` uses RFC 1951 `DeflateRaw`.
- [x] Replaced the 128-byte ASCII `BDH1` display header with the 32-byte binary `WVD1` display header, switched `WVS1` pair-sign luma to pure-integer Rec. 709 `Q8`, and enforced `66 px` label dink exclusion when a 7-inch dink cutout is active.
- [x] Added lossless `ArtworkBase` PNG packaging and pixel-exact `576 x 576` RGBA reconstruction to `WVP1` (`.wvp`).
- [x] Authored [`bitneedle-picture-record-format-1.0.txt`](bitneedle-picture-record-format-1.0.txt) with machine-verified Appendix A test vectors (`bitneedle/tests/spec_vectors.rs`).
