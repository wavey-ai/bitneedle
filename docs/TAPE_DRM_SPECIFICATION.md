# Quantum-safe Tape DRM specification (`BTD1` and `BTE1`)

Status: Official 1.0 (`suite_id = 1`)
Reference crate: [`record-drm`](../record-drm)
Format specification: [`bitneedle-format/bitneedle-picture-record-format-1.0.txt`](../bitneedle-format/bitneedle-picture-record-format-1.0.txt)
License: **Wavey Artist Source Licence** ([`LICENSE`](../LICENSE) / [`LICENSE-ARTIST`](../LICENSE-ARTIST)), Patent pending ([`PATENTS.md`](../PATENTS.md))

---

## 1. Design goal

A pressed Bitneedle 1.0 picture record PNG separates audio playback into two tiers:

1. **Open groove (`WVA1`):** The audio groove cut into the `576 x 576` spiral stays unencrypted. Any recipient plays the picture record offline without an account or license check.
2. **Device-locked lossless master (`BTE1`):** The 24-bit lossless `FLAC` master is encrypted under a random 256-bit Tape Content Key (`TCK`). Each buyer's PNG carries a signed `BTD1` rights capsule (~2.6 KB) inside the `WVS1` sidecar that encapsulates `TCK` to the device's full **X-Wing (`X25519 + ML-KEM-768`)** public key.

Authorized devices decapsulate `TCK` locally and play the lossless master offline. Recipients of a shared PNG lack the device secret key and play the open `WVA1` groove. When an owner signs in on another device, an entitlement service checks the release's `1..N` device cap and re-encapsulates `TCK` to the new device's public key.

---

## 2. Cryptographic suite (`suite_id = 1`)

| Layer | Primitive | Key and object sizes | Role |
| --- | --- | --- | --- |
| **Hybrid PQ KEM** | **X-Wing** (`X25519 + ML-KEM-768`, NIST FIPS 203 Level 3) | seed `32 B`, `pk` `1,216 B`, `ct` `1,120 B`, `ss` `32 B` | Post-quantum key encapsulation to each authorized device |
| **Key derivation** | `HKDF-SHA256` | `KEK` `32 B` | Derives the wrapping key with `salt = release_binding_hash`, `info = "bitneedle-tape-drm-v1"` |
| **Key wrap** | `XChaCha20-Poly1305` | `24 B nonce + 32 B TCK + 16 B tag` (`72 B`) | Wraps `TCK` with AAD covering `BTD1` bytes from `magic` through `owner_pk` |
| **Tape envelope** | **`BTE1`** (`XChaCha20-Poly1305`) | `66 B` header + ciphertext + `16 B` tag | Encrypts the lossless master audio, binding `release_binding_hash` and `chunk_index` in AAD |
| **Issuer signature** | `Ed25519` | `pk` `32 B`, `sig` `64 B` | Signs every minted or re-encapsulated `BTD1` capsule |

### X-Wing seed expansion

Each device stores a 32-byte seed `sk`. Key generation expands `sk` with `SHAKE256(sk)` into 96 bytes `(d, z, sk_x)`:

- `(dk_m, ek_m) = ML-KEM-768.KeyGen_internal(d, z)` (`ek_m` = 1,184 bytes)
- `pk_x = X25519(sk_x, BASEPOINT)` (`pk_x` = 32 bytes)
- `pk_device = ek_m || pk_x` (1,216 bytes)

---

## 3. `BTD1` binary capsule layout (~2,591 bytes)

`BTD1` is embedded as a typed capsule item inside the PNG's `WVS1` sidecar:

- **Item name:** `bitneedle-tape-drm.bin`
- **MIME type:** `application/vnd.bitneedle.tape-drm`
- **Item type:** `4` (`SIDECAR_TYPE_TAPE_CAPSULE`), **Codec:** `0` (`SIDECAR_CODEC_RAW`), **Flags:** `0`

| Offset | Field | Size | Description |
| --- | --- | --- | --- |
| `0` | `magic` | `4 B` | ASCII `BTD1` |
| `4` | `version` | `1 B` | Wire format version (`1`) |
| `5` | `suite_id` | `1 B` | `1` (`X-Wing / XChaCha20-Poly1305 / Ed25519`) |
| `6` | `flags` | `2 B` | Bit 0: `FULL_PK_EMBEDDED (0x0001)`, Bit 1: `TRANSFERABLE (0x0002)` |
| `8` | `max_devices` | `1 B` | Authorized device cap `N` (`1..=32`, typical default `3`) |
| `9` | `slot_epoch` | `4 B` | Big-endian `u32`, incremented on revocation or slot transfer |
| `13` | `edition_id` | `16 B` | Binary edition identifier |
| `29` | `edition_number` | `4 B` | Big-endian `u32` copy number |
| `33` | `edition_total` | `4 B` | Big-endian `u32` run size (`0` for open edition) |
| `37` | `release_binding_hash` | `32 B` | Invariant SHA-256 commitment over the `WVR1` immutable core |
| `69` | `tape_url_len` + `tape_url` | `2 + L B` | Big-endian `u16` length + UTF-8 URL to the encrypted `BTE1` master |
| `71 + L` | `owner_pk` | `1,216 B` | Full X-Wing public key (`1,184 B ML-KEM-768 \|\| 32 B X25519`) |
| `1287 + L` | `kem_ciphertext` | `1,120 B` | X-Wing ciphertext (`1,088 B ML-KEM-768 \|\| 32 B X25519`) |
| `2407 + L` | `wrapped_tck` | `72 B` | `24 B XNonce \|\| 32 B encrypted TCK \|\| 16 B Poly1305 tag` |
| `2479 + L` | `issuer_key_id` | `8 B` | First 8 bytes of `SHA-256(issuer_pk)` |
| `2487 + L` | `issuer_sig` | `64 B` | Ed25519 signature over bytes `0..(len - 64)` |

---

## 4. `BTE1` sealed lossless tape layout

| Offset | Field | Size | Description |
| --- | --- | --- | --- |
| `0` | `magic` | `4 B` | ASCII `BTE1` |
| `4` | `version` | `1 B` | `1` |
| `5` | `algorithm` | `1 B` | `1` (`XChaCha20-Poly1305`) |
| `6` | `chunk_index` | `4 B` | Big-endian `u32` (`0` for single-object master) |
| `10` | `release_binding_hash` | `32 B` | Matches `BTD1.release_binding_hash` |
| `42` | `nonce` | `24 B` | Random `XNonce` |
| `66` | `ciphertext_and_tag` | `N + 16 B` | `XChaCha20-Poly1305(TCK, nonce, aad = bytes[0..66], plaintext)` |

---

## 5. `WVS1` carrier placement and invariant release binding

`record-drm` embeds `BTD1` into the `WVS1` sidecar across `silent_groove`, `trailer`, `leadIn`, `intergroove`, and `label` carriers with automatic interleaved `GF(256)` Reed-Solomon parity.

Because `WVR1` 1.0 places `SidecarPointer` (`0x10`), `RegistrarDeferred` (`0x11`), and `LocalCacheBinding` (`0x12`) in the post-press mutable trailer outside `descriptor_commitment`, `release_binding_hash` stays identical before stamping, after Device 1 stamping, and across `2..N` device transfers. Any change to the `WVA1` audio length, groove pitch, title, artist, profile, or release ID changes `release_binding_hash` and prevents key transplant across pressings.

---

## 6. Device keystore and `1..N` re-encapsulation

1. On first run, the browser creates a non-extractable WebCrypto `AES-GCM-256` wrapping key (`extractable: false`) in IndexedDB and encrypts a 32-byte X-Wing seed alongside its 1,216-byte public key.
2. During playback on an authorized device, WASM decapsulates `BTD1`, derives `KEK`, unwraps `TCK`, decrypts `BTE1`, and zeroes secret material on return.
3. On a new device (`2..N`), the authenticated owner submits `owner_pk_2`. When active slots remain below `max_devices`, the entitlement service issues a signed `BTD1` capsule for `owner_pk_2`. When slots reach `max_devices`, the owner revokes an older slot, advancing `slot_epoch`.
