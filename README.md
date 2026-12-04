# Bitneedle

Bitneedle stores audio inside a lossless `576 × 576` RGBA image shaped like a vinyl record. A decoder traces the groove pixels from the outer rim to the centre and recovers the audio stream from the image alone.

Any lossless image format works (PNG, lossless WebP, BMP, TIFF, or raw RGBA).

<p align="center">
  <img src="docs/assets/nft-loriasha-gallery-records.jpg" alt="Lori Asha — Sugar Free — Bitcoin Editions gallery (nft.loriasha.xyz), eight 45 rpm singles rendered from Bitcoin Ordinals inscriptions (June–July 2024)" width="100%" />
</p>
<p align="center">
  <em><strong>Lori Asha — Sugar Free — Bitcoin Editions</strong> (<a href="https://nft.loriasha.xyz/">nft.loriasha.xyz</a> · <a href="https://test.loriasha.xyz/concept/">concept notes</a> · <a href="https://test.loriasha.xyz/">jukebox</a>). Eight 45 rpm singles rendered from June–July 2024 Bitcoin Ordinals inscriptions.</em>
</p>

---

## History: *Sugar Free* on Bitcoin (June–July 2024)

Bitneedle started in June 2024 to store a musical release directly on Bitcoin without off-chain audio links.

Between 23 June and 15 July 2024, UK artist **Lori Asha** inscribed ***Sugar Free — Bitcoin Editions*** as eight 45 rpm singles. Each single used EnCodec 48 kHz compression, packed three bytes per pixel into an RGB track-map PNG, and was inscribed on Bitcoin. A shared on-chain recursive runtime (CSS, label artwork layers, spiral plotter, sleeve view, and BMP exporter) builds each `576 × 576` record in the browser from the Bitcoin inscriptions alone.

### Evolution from 2024 to `draft-07`

The 2024 Bitcoin editions stored one track per raw RGB map and relied on an external wrapper to plot the spiral, apply label artwork, and supply track metadata. The format later expanded into a self-describing standalone image (`draft-07`) that requires no external wrapper or runtime:

* **Self-describing header (`BRD1`):** Geometry, spiral pitch, stream length, metadata, and release references sit inside the lead-in and run-out grooves.
* **Multi-track framed stream (`BRS1`):** Replaces a single raw byte dump with CRC-checked chunks, track tables, inter-track silence (`GAP1`), multiple codecs, and optional encryption.
* **Physical profiles:** Expands from one 7-inch single layout to four RIAA/IEC disc profiles (`single45`, `single45vintage`, `ten`, `lp`) with lead-in, programme, silent groove, run-out, and finishing groove bands.
* **Picture-matched grooves and sidecars:** Adds `toned-v3` continuous background colour fields alongside raw 24-bit RGB, `2-2-2` RGB-LSB metadata coding, cryptographic attestation, and optional `BSC1` sidecars for post-press data.

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/assets/sugar-free-westside-2024.png" alt="Lori Asha — Westside (2024 Bitcoin Edition, 576x576, block 849,187, inscription #71,847,905)" width="340" /><br />
      <sub><strong>2024 Bitcoin Edition (576×576):</strong> <em>Westside</em> — inscribed on 23 June 2024 (block 849,187, #71,847,905; wrapper 2 July 2024, block 850,303).</sub>
    </td>
    <td align="center" width="50%">
      <img src="goldenfiles/records/lori-asha-westside-single45-hq/lori-asha-westside-single45-hq.record.png" alt="Bitneedle draft-07 single45 record of Westside" width="340" /><br />
      <sub><strong>Current format (<code>draft-07</code>):</strong> <em>Westside</em> cut as a <code>BRD1</code>/<code>BRS1</code> 7-inch <code>single45</code> with RIAA/IEC lead-in, programme, silent groove, run-out, and finishing groove.</sub>
    </td>
  </tr>
</table>

<details>
<summary>View the 2024 Bitcoin Editions in their sleeves</summary>
<p align="center">
  <img src="docs/assets/nft-loriasha-gallery-sleeves.jpg" alt="Lori Asha — Sugar Free — Bitcoin Editions in paper sleeves" width="100%" />
</p>
</details>

### Release Timeline

* **23 June 2024 (`19:18:41 UTC`, block `849,187`):** *Westside* (`#71,847,905`) confirmed on Bitcoin.
* **24–25 June 2024 (blocks `849,244`–`849,379`):** *There Is A Light* (`#71,858,041`), *Sugar Free* (`#71,865,362`), and *As It Seems* (`#71,867,558`) confirmed.
* **28–30 June 2024 (blocks `849,869`–`850,147`):** *Pray For Me* (`#72,040,280`) and the shared runtime layers (label signature AVIF, label overlay AVIF, CSS) confirmed.
* **1–2 July 2024 (blocks `850,267`–`850,311`):** *I Want Her* (`#72,197,555`), *After Dark* (`#72,224,064`), the shared JavaScript spiral runtime, and the first seven recursive HTML record wrappers (`#72,221,443`–`#72,226,250`) confirmed.
* **14–15 July 2024 (blocks `852,161`–`852,241`):** *1976* completed the eight-single set (track map `#72,540,718` on 14 July; wrapper `#72,563,648` on 15 July).
* **June 2026 – present:** This Rust and WebAssembly workspace defines the standalone format (`BRD1`, `BRS1`, `BSC1`, `BPK1`, currently [`draft-07`](bitneedle-format/draft-bitneedle-picture-record-format-07.txt)), RIAA/IEC vinyl geometry, `toned-v3` continuous background tone fields, `2-2-2` RGB-LSB metadata carriers, release attestation, and the recursive Ordinals renderer ([`ordinals/README.md`](ordinals/README.md)).

### On-Chain Record Log (*Sugar Free*, June–July 2024)

| # | Track | Duration | Track-Map Inscription (UTC) | Block | Wrapper Inscription (UTC) | Block |
|---:|---|---:|---|---:|---|---:|
| 1 | **Westside** | 3:29 | `#71,847,905` · 2024-06-23 19:18:41 | 849,187 | `#72,221,443` · 2024-07-02 00:06:42 | 850,303 |
| 2 | **There Is A Light** | 3:49 | `#71,858,041` · 2024-06-24 03:50:40 | 849,244 | `#72,222,084` · 2024-07-02 00:22:53 | 850,305 |
| 3 | **Sugar Free** | 2:46 | `#71,865,362` · 2024-06-24 19:41:36 | 849,346 | `#72,222,092` · 2024-07-02 00:22:53 | 850,305 |
| 4 | **As It Seems** | 2:53 | `#71,867,558` · 2024-06-25 01:09:54 | 849,379 | `#72,222,093` · 2024-07-02 00:22:53 | 850,305 |
| 5 | **Pray For Me** | 4:07 | `#72,040,280` · 2024-06-29 21:41:09 | 850,019 | `#72,222,088` · 2024-07-02 00:22:53 | 850,305 |
| 6 | **I Want Her** | 2:28 | `#72,197,555` · 2024-07-01 17:42:36 | 850,267 | `#72,222,083` · 2024-07-02 00:22:53 | 850,305 |
| 7 | **After Dark** | 3:19 | `#72,224,064` · 2024-07-02 01:08:40 | 850,308 | `#72,226,250` · 2024-07-02 01:31:36 | 850,311 |
| 8 | **1976** | 3:48 | `#72,540,718` · 2024-07-14 17:16:15 | 852,161 | `#72,563,648` · 2024-07-15 03:15:36 | 852,241 |

Full inscription IDs, satoshi fees, and shared runtime assets are listed on the [Concept Notes](https://test.loriasha.xyz/concept/) page and in the [Bitcoin Editions gallery](https://nft.loriasha.xyz/).

---

## Format Structure

A Bitneedle record is a `576 × 576` lossless RGBA image with three binary layers. An optional `BPK1` package can transport these layers before image rendering.

* **`BRD1` (Record Descriptor):** Holds record geometry, spiral pitch (`b_value`), `BRS1` byte length, payload encoding mode, display metadata (title, artist, label, catalogue number, credits, URL), tone-field map, signed-release references, and optional sidecar pointer. The encoder writes `BRD1` into the **lead-in** band and, when overflow occurs, into the **run-out** and **finishing groove** bands using `2-2-2` RGB-LSB coding (6 bits/pixel).
* **`BRS1` (Record Stream):** Holds CRC-protected audio chunks (`ECDC`, `RAW`, `MOSSNANO`, or extensions), track tables, optional encryption, and signatures. The encoder writes `BRS1` along the **programme** Archimedean spiral in 24-bit RGB (`rgb`) or in `toned-v3` (16–20 bits/pixel using integer bilinear interpolation and reversible causal blue-noise feedback; see [`bitneedle/docs/tone-field.md`](bitneedle/docs/tone-field.md)).
* **`BSC1` (Sidecar, optional):** Holds post-press data (edition metadata, liner notes, replacement label data) in free carrier bands, with its own replaceable attestation.

See [`bitneedle-format/README.md`](bitneedle-format/README.md) for the format guide and [`bitneedle-format/draft-bitneedle-picture-record-format-07.txt`](bitneedle-format/draft-bitneedle-picture-record-format-07.txt) for the full specification.

---

## Record Geometry

Each profile uses physical dimensions from the RIAA standard, with run-out pitch limits and finishing-groove diameters from IEC 60098. The three disc sizes have three outside diameters and three starting groove diameters. The 10 in and 12 in profiles share one inner recording diameter.

| Dimension | 7 in `single45` | 7 in `single45vintage` | 10 in `ten` | 12 in `lp` |
| --- | --- | --- | --- | --- |
| Outside diameter | 6 7/8 in (174.6 mm) | 6 7/8 in (174.6 mm) | 9 7/8 in (250.8 mm) | 11 7/8 in (301.6 mm) |
| Outermost recording groove | 6 5/8 in (168.3 mm) | 6 5/8 in (168.3 mm) | 9 1/2 in (241.3 mm) | 11 1/2 in (292.1 mm) |
| Minimum inner recording diameter | 4 1/4 in (107.95 mm) | 4 1/4 in (107.95 mm) | 4 3/4 in (120.65 mm) | 4 3/4 in (120.65 mm) |
| Label diameter | 92.1 mm | 84.0 mm | 100.0 mm | 100.0 mm |
| Centre hole | 7.5 mm (+ 38.1 mm dink) | 7.5 mm (+ 38.1 mm dink) | 7.24 mm | 7.24 mm |

Label diameters match pressing-plant templates: 92 mm on modern 7 in pressings, 84 mm on `single45vintage` (39 px label clearance vs 26 px on `single45`), and 100 mm on 10 in and 12 in pressings. Both 7 in profiles include a 35.1 mm knockout inside the 38.1 mm dink.

### Groove Bands, Rim to Label

The groove forms one continuous path from rim to label.

```text
   trace order  ──────────────────────────────────────────────────────────────▶

   r_outer   payload_outer   cut_inner      entry        finish  label_radius
      │           │              │             │            │          │
      ▼           ▼              ▼             ▼            ▼          ▼
   ┌──────┬────────────┬───────────────┬─────────────┬────────────┬────────┬──────┐
   │ rim  │  LEAD-IN   │   PROGRAMME   │SILENT GROOVE│  RUN-OUT   │ FINISH │ LAND │
   │      │            │               │             │            │        │      │
   │ flat │ 2 turns    │ pitch = b     │ 2 px/turn   │ 6.4 mm/turn│ 1 turn │ bare │
   │ no   │ fixed      │ from fit      │ 2–3 turns   │ min 3.2 mm │ closed │ disc │
   │groove│            │               │             │            │ IEC    │      │
   ├──────┼────────────┼───────────────┼─────────────┼────────────┴────────┼──────┤
   │  ―   │ BRD1 [1/2] │ audio stream  │ free carrier│ BRD1 [2/2]          │  ―   │
   │      │ 2-2-2 LSB  │ rgb / toned-v3│ 2-2-2 LSB   │ 2-2-2 LSB           │      │
   │      │ 6 bits/px  │ 16–24 bits/px │ 6 bits/px   │ 6 bits/px           │      │
   └──────┴────────────┴───────────────┴─────────────┴─────────────────────┴──────┘
                        └── programme ends here;
                            run-out fills the space to the finishing groove
```

* **Lead-in:** Two fixed turns at the rim. Carries the 29-byte `BRD1` prefix and leading segments (up to 2,428 bytes on an LP) using `2-2-2` RGB-LSB coding (6 bits/pixel).
* **Programme:** Carries the `BRS1` audio stream from `payload_outer` inward at pitch `b` down to `cut_inner_radius`. In `toned-v3`, the encoder selects the lowest density in `16..=20` bits/pixel that keeps spacing between turns, up to 20 bits/pixel on full sides (about 330 KB on 7 in, 412 KB on 10 in, 457 KB on 12 in).
* **Silent groove:** 2 px/turn for 2–3 turns between the programme exit and the run-out entry. Available to `record-sidecar` as a free carrier.
* **Run-out and finishing groove (Rev 4):** Constant-pitch run-out derived from `cut_inner_radius` (nominal 6.4 mm/turn, minimum 3.2 mm/turn per IEC 60098), ending in a closed 1-turn finishing groove at the IEC 60098 finishing-groove diameter (105.6 mm on 10 in and 12 in; 96.4 mm on 7 in). Together they form the trailer carrier for `BRD1` bytes that exceed lead-in capacity (at least 512 bytes on every profile). Playback behaviour at the end of a side (such as looping) is a player choice, not part of the image format. See [`docs/DEAD_WAX_STUDY.md`](docs/DEAD_WAX_STUDY.md).
* **Land:** Bare disc area between the finishing groove and the paper label (2.9 mm on 12 in, 3.0 mm on 10 in, 2.3 mm on 7 in).

### Canvas Radii (`576 × 576`)

Every profile fills the `576 × 576` canvas to `outer_radius_px = 287`. The label-to-disc ratio shows the physical size (52.7% for 7 in, 39.9% for 10 in, 33.2% for 12 in).

| Feature | `single45` | `single45vintage` | `ten` | `lp` |
| --- | ---: | ---: | ---: | ---: |
| Disc edge | 287 px | 287 px | 287 px | 287 px |
| Outer rim thickness | 4 px | 4 px | 4 px | 4 px |
| Lead-in band thickness | 6 px | 6 px | 7 px | 5 px |
| Payload outer radius | 280 px | 280 px | 279 px | 281 px |
| Payload inner radius | 177 px | 177 px | 138 px | 115 px |
| Finishing groove radius | 158.5 px | 158.5 px | 120.8 px | 100.5 px |
| Label radius | 151 px | 138 px | 114 px | 95 px |
| Spindle hole radius | 12 px | 12 px | 8 px | 7 px |
| Dink / knockout radius | 63 / 58 px | 63 / 58 px | none | none |
| Pixels per mm | 3.2875 | 3.2875 | 2.2884 | 1.9032 |

---

## Attestation

A pressed record is immutable. Its release commitment hashes the audio stream and the descriptor metadata (title, artist, label, catalogue number, copyright, credits, tone field, and cut geometry).

Four items can be added after pressing under deferred or replaceable signatures:

* **Chain anchor, ISRC, and barcode:** Issued after pressing; each binds to the release commitment through a deferred attestation.
* **Sidecar (`BSC1`):** Rewritable for edition updates or label changes; carries its own attestation replaced on each write.

An artist (via EIP-191 wallet signature or account-based creator authorisation), a platform, or both can sign a release commitment. `record-verify` computes canonical hashes, checks Ed25519 and EIP-191 signatures, and validates append-only registration receipt chains. See [`bitneedle-format/README.md`](bitneedle-format/README.md).

---

## Crates and Licensing

This repository is **source-available, not open-source**, under the **Wavey Artist Source Licence** ([`LICENSE`](LICENSE) / [`LICENSE-ARTIST`](LICENSE-ARTIST)).

* **Wavey Artist Source Licence** ([`LICENSE`](LICENSE)) applies to every Bitneedle Rust and WebAssembly crate in this workspace. Qualifying Artists and Artist Entities may use these crates free of charge to create, play, distribute, and sell their own records. Record labels, platforms, technology providers, and other commercial users require a separate written licence (`licence@yl.vin`; see Section 15 of `LICENSE`).
* **CC0-1.0** applies only to `bitneedle-id` (typed ULID prefixes) and the specification text in `bitneedle-format/`. CC0 grants no patent rights.

All patent rights remain reserved except for the limited Artist permission in Section 3 of `LICENSE` and the limited non-commercial preservation pledge in [`PATENTS.md`](PATENTS.md). No Apache-2.0 or other open-source patent licence is granted for any `toned-v3` or Bitneedle technology in this repository.

| Crate | Licence | Role |
| --- | --- | --- |
| [`bitneedle`](bitneedle) | Wavey Artist Source Licence | CLI and library facade for decoding Bitneedle picture records. |
| [`record-core`](record-core) | Wavey Artist Source Licence | Geometry, record profiles, chunk/gap framing, and spiral-index tables. |
| [`record-descriptor`](record-descriptor) | Wavey Artist Source Licence | `BRD1` wire format, `toned-v3` tone-field map, `2-2-2` RGB-LSB codec, and release commitment identity. |
| [`record-package`](record-package) | Wavey Artist Source Licence | Optional `BPK1` container for `BRD1`, `BRS1`, and `BSC1` bytes. |
| [`record-decode`](record-decode) | Wavey Artist Source Licence | Decoder and inspector for Bitneedle record images (including `toned-v3` and `2-2-2`). |
| [`record-verify`](record-verify) | Wavey Artist Source Licence | Canonical hashing, registration receipt chains, and Ed25519 / EIP-191 signature checks. |
| [`record-wasm`](record-wasm) | Wavey Artist Source Licence | WebAssembly facade for decoding, verification, and sidecar inspection. |
| [`bytes2rgb`](bytes2rgb) | Wavey Artist Source Licence | Colour/byte utilities and `toned-v3` blind tone-field decoding. |
| [`test-spin`](test-spin) | Wavey Artist Source Licence | Record inspection, structure reporting, and verification CLI. |
| [`record-groove`](record-groove) | Wavey Artist Source Licence | Byte-to-pixel carrier encoding, `toned-v3` tone-field encoding, and OKLCH utilities. |
| [`record-label`](record-label) | Wavey Artist Source Licence | Label geometry and spindle/dink cutout primitives. |
| [`record-render`](record-render) | Wavey Artist Source Licence | Renders `576 × 576` RGBA picture-record images (with PNG output helpers). |
| [`record-cut`](record-cut) | Wavey Artist Source Licence | `BRS1` stream authoring, `BRD1` descriptor authoring, and `GAP1` authoring. |
| [`record-sidecar`](record-sidecar) | Wavey Artist Source Licence | `BSC1` sidecar authoring, capacity planning, and sidecar attestation. |
| [`record-proof`](record-proof) | Wavey Artist Source Licence | Print-proof post-processing with corner colour-calibration targets. |
| [`record-cut-wasm`](record-cut-wasm) | Wavey Artist Source Licence | WebAssembly facade for record rendering, programme assembly, and label profile helpers. |
| [`bitneedle-id`](bitneedle-id) | CC0-1.0 | Typed prefixed ULID identifiers (no patent grant). |
| [`ordinals`](ordinals) | Wavey Artist Source Licence | Browser recursive Bitcoin Ordinals record renderer (`record-core` spiral parity). |
