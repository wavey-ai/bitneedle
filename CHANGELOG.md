# Changelog

All notable changes to the Bitneedle picture record format and workspace crates are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased

- Restored the Bitneedle name to the [picture record specification](bitneedle-format/bitneedle-picture-record-format-1.0.txt). Wavey Inc publishes the format.
- Corrected the 1.0 specification for audio table counts and the registrar signature example. The example now uses the descriptor core and the complete encoded registration fields.
- Specified the lead-in trace and the cosine endpoint. Corrected the printed LP pitch in Appendix A.1.
- Added a playable two-note record with hashes for the recovered stream, FLAC file, and decoded samples.

## [1.0.0] - 2026-12-12

### Added
- Official 1.0 normative specification in `bitneedle-format/bitneedle-picture-record-format-1.0.txt` with machine-verified hexadecimal test vectors in `bitneedle/tests/spec_vectors.rs`.
- Bitneedle 1.0 wire format across all 17 workspace crates (`WVR1` rim descriptor, `WVA1` `FrameHeaderV2` groove audio stream, `WVG1` Cauchy `GF(256)` repair gap rings, `WVS1` `DeflateRaw` sidecar, `WVD1` 32-byte binary display header, `WVC1` local cache envelope, and `WVP1` `.wvp` outer package).
- Deterministic 64-bit integer `Q16.16` spiral tracing with `isqrt_u64` and the frozen 257-entry `COS_Q24` cosine lookup table in `record-core` and `ordinals`, giving bit-identical pixel chains across native CPUs, WebAssembly, and JavaScript.
- Interleaved systematic `GF(256)` Reed-Solomon forward error correction (`0x11D`) on `WVR1` rim descriptors and `WVS1` pixel carriers, plus systematic Cauchy `GF(256)` packet-erasure recovery in `WVG1` inter-track gap bands.
- `LoudnessVariPitch` audio-envelope groove modulation with automatic headroom clamping on full-capacity sides, and exact rational `PlaybackSpeed` (`Rpm45`, `Rpm33Third`, `Rpm78`, `CustomMilliRpm`).
- Zero-nonce `NTE1` authenticated packet encryption (`AES-256-GCM` and `ChaCha20-Poly1305`), compact 11-byte binary `ECDC` wire configuration, and `OPUS`, `OPUS-CUSTOM`, and `FLAC` container codes in `WVA1`.
- Lossless `ArtworkBase` PNG section (`4`) in `WVP1` with pixel-exact `576 x 576` RGBA reconstruction (`reconstruct_png_from_package`).
- Press-time ISO 3901 `TrackIsrc`, GS1 `GTIN`/`UPC-A`/`EAN-13` barcode, ISO 15707 `TrackIswc`, ISO 8601 `release_date`, `ContentAdvisory`, `genre`, and BCP-47 `language` fields in `WVR1` core tag `0x02` (`Credits`).
- `WVPF` corner print-calibration QR payloads for `toned-v3` records in `record-proof`.

### Changed
- Standardized the three vinyl profiles (`single45`, `ten`, `lp`) on the UK and LP `7.24 mm` spindle hole (`SmallSpindle` default), keeping the US 45 `38.1 mm` dink (`LargeDink`) as an optional 7-inch center mode with automatic `66 px` label sidecar exclusion.
- Split `WVR1` into an immutable press core (`0x01..=0x07`) and a post-press mutable trailer (`0x10..=0x12`) with domain-separated SHA-256 commitments (`wavey.record.{wvr1-core,revolution,press,deferred,sidecar}.v1\0`).
- Replaced Brotli across the entire workspace with a zero-dependency planar Clamped-Gradient prefix-tree cell coder for `toned-v3` and RFC 1951 `DeflateRaw` for `WVS1`.
- Froze IEC 60098 pressed dead-wax lead-out geometry revision 4 and pure-integer Rec. 709 `Q8` luma (`54*R + 183*G + 19*B`) for steganographic pair-sign carriers.

### Removed
- Legacy pre-1.0 `BRD1`, `BRS1`, `BSC1`, `BDH1`, `BPK1`, `GAP1`, `MOSSNANO`, `toned-v1`, `toned-v2`, `single45vintage`, and Brotli dependencies.
