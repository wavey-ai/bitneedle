# Wavey picture record format 1.0

This guide summarizes the official Wavey Picture Record Format 1.0, which combines a `WVR1` rim descriptor, a `WVA1` groove audio stream, and an optional `WVS1` sidecar inside a `576 x 576` RGBA image.

`WVP1` (`.wvp`) transports these exact components along with an optional `ArtworkBase` PNG section for pixel-exact reconstruction of the `576 x 576` record image.

The normative specification is [`wavey-record-format-1.0.txt`](wavey-record-format-1.0.txt). Historical pre-1.0 drafts remain archived in `draft-bitneedle-picture-record-format-00.txt` through `draft-bitneedle-picture-record-format-07.txt`.

The [two-note record](../bitneedle/examples/records/two-notes.record.png) holds 1⅓ seconds of mono audio. Compare a decoder's output with the [extracted FLAC](../bitneedle/examples/records/two-notes.flac) and the hashes in Appendix A.6.

## At a glance

```text
576 x 576 PNG / RGBA
┌──────────────────────────────────────────────────────────┐
│ Outer metadata band (lead-in, 2-2-2 RGB-LSB, 6 bpp)      │
│   WVR1 begins here (+ GF(256) Reed-Solomon parity)       │
│  ┌────────────────────────────────────────────────────┐  │
│  │ Main visible program groove (Q16.16 + COS_Q24 LUT) │  │
│  │   rgb / toned-v3 pixels -> WVA1 + WVG1 bytes       │  │
│  │                                                    │  │
│  │      ┌──────────────────────────────────────┐      │  │
│  │      │ Silent groove, run-out, locked ring  │      │  │
│  │      │   WVR1 spill + WVS1 groove carriers  │      │  │
│  │      │                                      │      │  │
│  │      │ Label / intergroove WVS1 pair pixels │      │  │
│  │      └──────────────────────────────────────┘      │  │
│  └────────────────────────────────────────────────────┘  │
└──────────────────────────────────────────────────────────┘
```

## Format stack

| Layer | Magic | Purpose | Wire encoding |
| --- | --- | --- | --- |
| Package | `WVP1` | Transport container for record components and artwork base | 24 B prefix + 52 B directory entries + sections |
| Raster | PNG | Lossless RGBA image carrier | `576 x 576`, 8-bit RGBA |
| Descriptor | `WVR1` | Geometry, pitch, identity, tone field, and RS parity | 32 B prefix + immutable core + mutable trailer + RS tail |
| Audio stream | `WVA1` | Groove-order audio packets, track map, and `NTE1` encryption | Binary metadata + `FrameHeaderV2` packets |
| Repair gap | `WVG1` | Inter-track silence and Cauchy `GF(256)` packet parity | 28 B header + Cauchy parity shards or quiet filler |
| Sidecar | `WVS1` | Post-press items (`DeflateRaw`, AVIF, JSON, `BTD1`) | 12 B header + 16 B item headers + RS carrier parity |
| Display header | `WVD1` | Cover crop, grain, and inner-sleeve settings | Fixed 32 B binary record with CRC-32 |
| Cache envelope | `WVC1` | Convergent local audio cache encryption | 84 B header + `XChaCha20-Poly1305` ciphertext |

## Record profiles and spindle geometry

All three profiles use the UK and LP standard `7.24 mm` physical spindle hole (`SmallSpindle`, code `0`) by default. The 7-inch `single45` profile supports the US 45 `38.1 mm` dink (`63 px` radius) as an optional center-hole mode (`LargeDink`, code `1`).

| Profile | Code | Spindle radius | Optional dink | Label radius | Lock groove | Program floor | Payload inner | Payload outer | Outer radius |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `single45` | `0` | `12 px` | `63 px` | `151 px` | `158.5 px` | `175 px` | `177 px` | `280 px` | `287 px` |
| `lp` | `1` | `7 px` | none | `95 px` | `100.5 px` | `113 px` | `115 px` | `281 px` | `287 px` |
| `ten` | `2` | `8 px` | none | `114 px` | `120.8 px` | `135 px` | `138 px` | `279 px` | `287 px` |

## WVR1 descriptor layout

```text
0        4   5     6       7      8        10          12             16
┌────────┬───┬─────┬───────┬──────┬────────┬───────────┬──────────────┬──────────────┐
│ "WVR1" │ 1 │flags│profile│ mode │core_len│trailer_len│audio_byte_len│base_pitch_q16│
└────────┴───┴─────┴───────┴──────┴────────┴───────────┴──────────────┴──────────────┘
16             20               22             24               28            32
               ┌────────────────┬──────────────┬────────────────┬─────────────┐
               │cut_inner_radius│fec_parity_len│silent_pitch_q16│prefix_crc32 │
               └────────────────┴──────────────┴────────────────┴─────────────┘
```

Following the 32-byte prefix:

1. **Immutable press core (`core_len` bytes):** Ascending TLV tags `0x01` (`ReleaseIdentity`), `0x02` (`Credits`), `0x03` (`SpiralModulation`), `0x04` (`ToneField`), `0x05` (`SeekAndWaveform`), `0x06` (`EncryptionParams`), and `0x07` (`PressAttestation`), ending with `core_crc32`.
2. **Post-press mutable trailer (`trailer_len` bytes):** Ascending TLV tags `0x10` (`SidecarPointer`), `0x11` (`RegistrarDeferred`), and `0x12` (`LocalCacheBinding`), ending with `trailer_crc32`.
3. **Reed-Solomon parity tail (`fec_parity_len` bytes):** Interleaved systematic `GF(256)` parity (64 bytes by default, healing up to 32 corrupted bytes or 42 scratched 6-bpp rim pixels).

Because `descriptor_commitment` (`wavey.record.wvr1-core.v1\0`) hashes only the immutable press core (`0x01..=0x06`), adding a `WVS1` sidecar or deferred ISRC and GTIN registrations after press time preserves the press signature.

## WVA1 audio stream and WVG1 Cauchy repair

`WVA1` stores compact binary stream metadata (including an 11-byte binary `ECDC` wire configuration) followed by groove-order `FrameHeaderV2` packets:

* Every packet carries a 32-bit IEEE CRC-32 covering both header and payload bytes.
* `NTE1` encrypted streams derive a deterministic 96-bit nonce from `(key_epoch, packet_seq)` and bind `stream_id`, `packet_seq`, and `metadata_bytes` as AEAD associated data with zero per-packet nonce bytes on the groove.
* Optional `WVG1` inter-track gap rings carry systematic Cauchy `GF(256)` parity shards over the preceding track's `WVA1` packets, allowing decoders to reconstruct scratched revolutions automatically.

## Historical draft archive

* [`wavey-record-format-1.0.txt`](wavey-record-format-1.0.txt): Official 1.0 specification.
* [`draft-bitneedle-picture-record-format-07.txt`](draft-bitneedle-picture-record-format-07.txt): Final pre-1.0 draft (`BRD1` / `BRS1` / `BSC1` / `BPK1`).
* `draft-bitneedle-picture-record-format-00.txt` through `draft-bitneedle-picture-record-format-06.txt`: Earlier working drafts.
