# Bitneedle Quantum-Safe Tape DRM Specification (`BTD1` / `BTE1`)

Status: Draft v1 (`suite_id = 1`)  
Reference crate: [`record-drm`](../record-drm)  
Related format draft: [`bitneedle-format/draft-bitneedle-picture-record-format-07.txt`](../bitneedle-format/draft-bitneedle-picture-record-format-07.txt)  
Licence: **Wavey Artist Source Licence** ([`LICENSE`](../LICENSE) / [`LICENSE-ARTIST`](../LICENSE-ARTIST)) · Patent pending ([`PATENTS.md`](../PATENTS.md))

---

## 1. Design Goal

A pressed Bitneedle picture record PNG splits audio playback into two tiers without breaking viral sharing:

1. **Record groove (`BRS1`, open):** The EnCodec groove cut into the visible spiral stays unencrypted. Anyone who receives the PNG plays the picture record immediately, offline, with no account and no license check.
2. **Lossless master (`BTE1`, device-locked):** The 24-bit lossless master is encrypted under a random 256-bit Tape Content Key (`TCK`). Each buyer's PNG carries a signed **`BTD1`** rights capsule (~2.6 KB) inside the `BSC1` sidecar encapsulating `TCK` to their device's full **X-Wing (`X25519 + ML-KEM-768`)** public key.

Authorized devices unwrap `TCK` locally and play lossless offline. Anyone else who receives a shared PNG lacks the matching device secret key and plays the EnCodec groove only. When the buyer signs in on another device, an entitlement service enforces the release's `1..N` device cap and re-encapsulates `TCK` to the new device's public key.

---

## 2. Cryptographic Suite (`suite_id = 1`)

| Layer | Primitive | Key / Object Sizes | Role |
| --- | --- | --- | --- |
| **Hybrid PQ KEM** | **X-Wing** (`X25519 + ML-KEM-768`, NIST FIPS 203 Level 3, `draft-connolly-cfrg-xwing-kem`) | seed `32 B`, `pk` `1,216 B`, `ct` `1,120 B`, `ss` `32 B` | Quantum-safe key encapsulation to each authorized device; combines `SHA3-256(ss_m \|\| ss_x \|\| ct_x \|\| pk_x \|\| "\.//^\")` |
| **Key derivation** | `HKDF-SHA256` | `KEK` `32 B` | Derives the wrapping key with `salt = release_binding_hash`, `info = "bitneedle-tape-drm-v1"` |
| **Key wrap** | `XChaCha20-Poly1305` | `24 B nonce + 32 B TCK + 16 B tag` (`72 B`) | Wraps `TCK`; AAD covers `BTD1` bytes from `magic` through `owner_pk` |
| **Tape envelope** | **`BTE1`** (`XChaCha20-Poly1305`) | `66 B` header + ciphertext + `16 B` tag | Encrypts the lossless master audio; AAD binds `release_binding_hash` and `chunk_index` |
| **Issuer signature** | `Ed25519` | `pk` `32 B`, `sig` `64 B` | Signs every minted or re-encapsulated `BTD1` capsule; `suite_id` is versioned for hybrid `Ed25519 + ML-DSA-65` |

### X-Wing Seed Expansion

Each device stores a canonical **32-byte seed** `sk`. Key generation expands `sk` via `SHAKE256(sk)` into 96 bytes `(d, z, sk_x)`:

- `(dk_m, ek_m) = ML-KEM-768.KeyGen_internal(d, z)` (`ek_m` = 1,184 bytes)
- `pk_x = X25519(sk_x, BASEPOINT)` (`pk_x` = 32 bytes)
- `pk_device = ek_m || pk_x` (**1,216 bytes**)

---

## 3. `BTD1` Binary Capsule Layout (~2,591 bytes)

`BTD1` is embedded as an opaque item inside the PNG's `BSC1` sidecar:

- **Item name:** `bitneedle-tape-drm.bin`
- **MIME type:** `application/vnd.bitneedle.tape-drm`
- **Item type:** `0` (`SIDECAR_TYPE_OPAQUE`), **Codec:** `0` (`SIDECAR_CODEC_RAW`), **Flags:** `0`

| Offset | Field | Size | Description |
| --- | --- | --- | --- |
| `0` | `magic` | `4 B` | ASCII `BTD1` |
| `4` | `version` | `1 B` | Wire format version (`1`) |
| `5` | `suite_id` | `1 B` | `1` (`X-Wing / XChaCha20-Poly1305 / Ed25519`) |
| `6` | `flags` | `2 B` | Bit 0: `FULL_PK_EMBEDDED (0x0001)` · Bit 1: `TRANSFERABLE (0x0002)` |
| `8` | `max_devices` | `1 B` | Authorized device cap `N` (`1..=32`, typical default `3`) |
| `9` | `slot_epoch` | `4 B` | Big-endian `u32`, incremented on every revocation or slot transfer |
| `13` | `edition_id` | `16 B` | Binary edition identifier |
| `29` | `edition_number` | `4 B` | Big-endian `u32` copy number |
| `33` | `edition_total` | `4 B` | Big-endian `u32` run size (`0` for open edition) |
| `37` | `release_binding_hash` | `32 B` | Invariant SHA-256 commitment over `BRD1` (Section 5) |
| `69` | `tape_url_len` + `tape_url` | `2 + L B` | Big-endian `u16` length + UTF-8 URL to immutable encrypted `BTE1` master |
| `71 + L` | `owner_pk` | `1,216 B` | Full X-Wing public key (`1,184 B ML-KEM-768 \|\| 32 B X25519`) |
| `1287 + L` | `kem_ciphertext` | `1,120 B` | X-Wing ciphertext (`1,088 B ML-KEM-768 \|\| 32 B X25519`) |
| `2407 + L` | `wrapped_tck` | `72 B` | `24 B XNonce \|\| 32 B encrypted TCK \|\| 16 B Poly1305 tag` |
| `2479 + L` | `issuer_key_id` | `8 B` | First 8 bytes of `SHA-256(issuer_pk)` |
| `2487 + L` | `issuer_sig` | `64 B` | Ed25519 signature over bytes `0..(len - 64)` |

Embedding the full 1,216-byte `owner_pk` lets offline verifiers check ownership challenges directly against the PNG and lets future stems or bonus drops encrypt directly to the record holder using only their PNG.

---

## 4. `BTE1` Sealed Lossless Tape Layout

| Offset | Field | Size | Description |
| --- | --- | --- | --- |
| `0` | `magic` | `4 B` | ASCII `BTE1` |
| `4` | `version` | `1 B` | `1` |
| `5` | `algorithm` | `1 B` | `1` (`XChaCha20-Poly1305`) |
| `6` | `chunk_index` | `4 B` | Big-endian `u32` (`0` for single-object master) |
| `10` | `release_binding_hash` | `32 B` | Must match `BTD1.release_binding_hash` |
| `42` | `nonce` | `24 B` | Random `XNonce` |
| `66` | `ciphertext_and_tag` | `N + 16 B` | `XChaCha20-Poly1305(TCK, nonce, aad = bytes[0..66], plaintext)` |

---

## 5. `BSC1` Carrier Placement and Invariant Release Binding

### Carrier Order
`record-drm` writes `BTD1` into the `BSC1` sidecar plan using carrier priority:

```text
silent_groove (0x10) → trailer (0x20) → leadIn (0x08) → intergroove (0x02) → label (0x01)
```

Placing 2-2-2 RGB-LSB groove bands first keeps capacity deterministic even on solid black or pure white center labels, leaves every bit of `BRS1` programme audio untouched, and survives PNG metadata strippers that discard ancillary text chunks. Existing Bitneedle decoders ignore unknown `BSC1` items and decode `BRS1` normally.

### Invariant `release_binding_hash`
Before hashing `BRD1` with `record_descriptor::cache_encryption_record_binding_hash_hex`, the encoder and decoder clear the two mutable post-press segments:

- `descriptor.bsc_pointer = None`
- `descriptor.cache_encryption = None`

This keeps `release_binding_hash` identical before stamping, after Device 1 stamping, and after Device `2..N` transfer re-stamping, while ensuring any modification to the audio groove, title, artist, profile, or release ID invalidates both `BTD1` and `BTE1` decryption.

---

## 6. Device Keystore and Up-to-`N` Re-Encapsulation

### Browser Device Keystore
1. On first run, the client generates a non-extractable WebCrypto `AES-GCM-256` wrapping key (`extractable: false`) and stores the `CryptoKey` handle in IndexedDB.
2. The 32-byte X-Wing seed is generated via `crypto.getRandomValues`, encrypted under that non-extractable wrapping key, and stored alongside its cached 1,216-byte public key.
3. During decapsulation, the seed is unwrapped into WASM memory and zeroed immediately on return.

### Multi-Device Activation and Transfer
1. **Owner Device 1 (offline):** Matches `BTD1.owner_pk` against its local public key, runs `X-Wing.Decap`, derives `KEK`, unwraps `TCK`, and opens the cached `BTE1` lossless master.
2. **Viral recipient (offline):** Does not possess `sk_device`; `BTD1` decapsulation fails and playback uses the unencrypted `BRS1` EnCodec groove.
3. **Owner Device `2..N` (sign-in transfer):**
   - Device authenticates the edition owner and submits its own 1,216-byte `owner_pk_2`.
   - If active device slots `< max_devices`, the entitlement service unwraps `TCK` (stored encrypted at rest under a server KEK), builds and signs a new `BTD1` capsule for `owner_pk_2`, and returns it so Device 2 can re-stamp its local PNG copy.
   - If active device slots `== max_devices`, the service returns `409 DEVICE_LIMIT_REACHED` with the active device list; the owner selects an old slot to revoke, incrementing `slot_epoch` before issuing the new capsule.

---

## 7. Security Boundary

- **Cryptographically enforced:** Viral sharing of the PNG cannot expose `TCK` to classical or future quantum adversaries (harvest-now, decrypt-later resistant). Release binding prevents key transplant across pressings. Device caps (`1..N`), slot revocation, and future ownership transfers are enforced server-side during re-encapsulation while preserving 100% offline playback on activated devices.
- **Client playback ceiling:** Once an authorized browser decodes lossless PCM into Web Audio (required for interactive platter scratching, FX, and pad sampling), analog capture or local memory inspection remains possible by the authorized owner. Hardware TEE DRM (Widevine L1 / FairPlay EME) restricts playback to streaming media elements and is incompatible with local PNG + Web Audio DSP. Per-edition inaudible acoustic watermarking can be layered onto `BTE1` streams without changing `BTD1` if leak attribution is desired.
