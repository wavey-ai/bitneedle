# `record-drm`

Quantum-safe lossless Tape DRM (`BTD1` / `BTE1`) and `BSC1` PNG sidecar embedding for Bitneedle picture records.

## Overview

`record-drm` separates a pressed Bitneedle record into two playback tiers inside one PNG file:

- **Picture record groove (`BRS1`):** Unencrypted neural audio stream decoded directly from the pixels by any Bitneedle player, offline.
- **Lossless studio master (`BTE1`):** Sealed under a 256-bit Tape Content Key (`TCK`) using `XChaCha20-Poly1305`, with `TCK` encapsulated inside a signed `BTD1` capsule to the buyer's full 1,216-byte **X-Wing (`X25519 + ML-KEM-768`)** device public key.

## Features

- `png` (default): Enables `BSC1` sidecar embedding, extraction, and invariant `BRD1` release-binding hash computation via `record-sidecar`, `record-decode`, and `record-descriptor`.
- `wasm`: Exposes `wasm-bindgen` exports for browser clients (with `png`) or lightweight server re-encapsulation modules (`--no-default-features --features wasm`).

## Specification

See [`docs/TAPE_DRM_SPECIFICATION.md`](../docs/TAPE_DRM_SPECIFICATION.md) for the complete cryptographic suite, binary `BTD1` / `BTE1` wire layouts, `BSC1` carrier plan, device transfer protocol, and security boundary.

## Licence

Licensed under the **Wavey Artist Source Licence** ([`LICENSE`](../LICENSE) / [`LICENSE-ARTIST`](../LICENSE-ARTIST)). Patent pending; see [`PATENTS.md`](../PATENTS.md). Commercial licensing: `label@yl.vin`.
