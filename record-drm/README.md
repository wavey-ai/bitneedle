# `record-drm`

Quantum-safe lossless Tape DRM (`BTD1` / `BTE1`) and `WVS1` PNG sidecar embedding for Bitneedle 1.0 picture records.

## Overview

`record-drm` separates a pressed Bitneedle 1.0 record into two playback tiers inside one `576 x 576` PNG file:

* **Picture record groove (`WVA1`):** Open audio stream decoded directly from the groove pixels by any Bitneedle 1.0 player offline.
* **Lossless studio master (`BTE1`):** Sealed under a 256-bit Tape Content Key (`TCK`) using `XChaCha20-Poly1305`, with `TCK` encapsulated inside a signed `BTD1` capsule (`SIDECAR_TYPE_TAPE_CAPSULE = 4`) to the buyer's 1,216-byte **X-Wing (`X25519 + ML-KEM-768`)** device public key.

## Features

* `png` (default): Enables `WVS1` sidecar embedding, extraction, and immutable `WVR1` `descriptor_commitment` release-binding computation via `record-sidecar`, `record-decode`, and `record-descriptor`.
* `wasm`: Exposes `wasm-bindgen` exports for browser clients (with `png`) or server re-encapsulation workers (`--no-default-features --features wasm`).

## Specification

See [`docs/TAPE_DRM_SPECIFICATION.md`](../docs/TAPE_DRM_SPECIFICATION.md) for the cryptographic suite, binary `BTD1` and `BTE1` wire layouts, `WVS1` carrier plan, device transfer protocol, and security boundary.

## Licence

Licensed under the **Wavey Artist Source Licence** ([`LICENSE`](../LICENSE) / [`LICENSE-ARTIST`](../LICENSE-ARTIST)). Patent pending; see [`PATENTS.md`](../PATENTS.md). Commercial licensing: `label@yl.vin`.
