# Bitneedle

**Playable picture records — where the image *is* the music.**

Bitneedle is the public reference implementation for Bitneedle picture records: lossless `576 × 576` PNG images whose spiral vinyl groove carries compressed audio bytes directly in the pixels. There is no remote audio host, streaming URL, or server required to play a record — download the PNG, AirDrop it, or share a lossless copy, trace the groove from the outer rim to the centre, and decode the song back out.

<p align="center">
  <img src="docs/assets/nft-loriasha-gallery-records.jpg" alt="Lori Asha — Sugar Free — Bitcoin Editions gallery (nft.loriasha.xyz), showing all eight 45 rpm singles rendered from Bitcoin Ordinals inscriptions (June–July 2024)" width="100%" />
</p>
<p align="center">
  <em><strong>Lori Asha — Sugar Free — Bitcoin Editions</strong> (<a href="https://nft.loriasha.xyz/">nft.loriasha.xyz</a> · <a href="https://test.loriasha.xyz/concept/">concept notes</a> · <a href="https://test.loriasha.xyz/">jukebox</a>), rendered directly from the original June–July 2024 Bitcoin Ordinals inscriptions with sleeves pulled back to expose each single's RGB audio groove.</em>
</p>

---

## Origin & History: *Sugar Free* on Bitcoin (June–July 2024)

Bitneedle began in **summer 2024** as an effort to put a complete musical release permanently onto Bitcoin — not as cover art pointing to an off-chain MP3 that could go dark, but as **playable picture-record images** whose grooves literally contain the audio.

Between **23 June and 15 July 2024**, UK artist **Lori Asha** released ***Sugar Free — Bitcoin Editions*** as **eight 45 rpm singles** modelled after a classic Beatles advance pressing — **the first full EP/album pressed acoustically onto Bitcoin as images**.

Each single was compressed with a neural audio codec (EnCodec 48 kHz — roughly ten times tighter than MP3), packed three bytes per pixel into an RGB track-map PNG, and inscribed onto Bitcoin. A shared on-chain recursive runtime (CSS, label artwork layers, spiral plotter, sleeve animation, and BMP exporter) reassembles each `576 × 576` record directly in the browser from Bitcoin inscriptions alone — complete with block height, satoshi index, and inscription number printed around the label rim.

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/assets/sugar-free-westside-2024.png" alt="Lori Asha — Westside (2024 Bitcoin Edition, native 576x576, block 849,187, inscription #71,847,905)" width="340" /><br />
      <sub><strong>2024 Bitcoin Edition (native 576×576):</strong> <em>Westside</em> — first track inscribed on 23 June 2024 (block 849,187, #71,847,905; wrapper 2 July 2024, block 850,303).</sub>
    </td>
    <td align="center" width="50%">
      <img src="goldenfiles/records/lori-asha-westside-single45-hq/lori-asha-westside-single45-hq.record.png" alt="Bitneedle draft-07 reference single45 record of Westside" width="340" /><br />
      <sub><strong>Current reference format (<code>draft-07</code>):</strong> <em>Westside</em> cut as a self-describing <code>BRD1</code>/<code>BRS1</code> 7-inch <code>single45</code> with RIAA/IEC lead-in, programme, silent groove, run-out, and locked groove.</sub>
    </td>
  </tr>
</table>

<details>
<summary>View the 2024 Bitcoin Editions gallery in their original cut-out sleeves (click to expand)</summary>
<p align="center">
  <img src="docs/assets/nft-loriasha-gallery-sleeves.jpg" alt="Lori Asha — Sugar Free — Bitcoin Editions in their original interactive paper sleeves" width="100%" />
</p>
</details>

### Release Timeline

* **23 June 2024 (`19:18:41 UTC`, block `849,187`):** *Westside* (`#71,847,905`) lands on Bitcoin — the first audio track-map PNG confirmed on-chain, opening the release run.
* **24–25 June 2024 (blocks `849,244`–`849,379`):** *There Is A Light* (`#71,858,041`), *Sugar Free* (`#71,865,362`), and *As It Seems* (`#71,867,558`) are pressed on-chain over two days.
* **28–30 June 2024 (blocks `849,869`–`850,147`):** *Pray For Me* (`#72,040,280`) and the shared visual runtime layers (label signature AVIF, label overlay AVIF, CSS runtime) are inscribed.
* **1–2 July 2024 (blocks `850,267`–`850,311`):** *I Want Her* (`#72,197,555`), *After Dark* (`#72,224,064`), the shared JavaScript spiral press/label/sleeve runtime, and the first seven self-assembling recursive HTML record wrappers (`#72,221,443`–`#72,226,250`) confirm on-chain.
* **14–15 July 2024 (blocks `852,161`–`852,241`):** *1976* closes the eight-single run (track map `#72,540,718` on 14 July, wrapper `#72,563,648` on 15 July).
* **June 2026 – present:** The open-source Rust and WebAssembly reference implementation (`wavey-ai/bitneedle`) formalises the standalone picture-record format (`BRD1` / `BRS1` / `BPK1`, now at [`draft-07`](bitneedle-format/draft-bitneedle-picture-record-format-07.txt)), physical RIAA/IEC vinyl geometry, continuous `toned-v3` picture-matched grooves, `2-2-2` RGB-LSB metadata carriers, cryptographic release attestation, and a canonical recursive Ordinals renderer ([`ordinals/README.md`](ordinals/README.md)).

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

Full inscription IDs, satoshi fees, and shared runtime assets are archived on the live [Concept Notes](https://test.loriasha.xyz/concept/) page and [Bitcoin Editions gallery](https://nft.loriasha.xyz/).

---

## How Bitneedle Works

A Bitneedle picture record is a self-describing `576 × 576` RGBA PNG composed of three binary layers (optionally transported before rendering in a `BPK1` package):

* **`BRD1` (Record Descriptor):** Geometry, spiral pitch (`b_value`), exact `BRS1` byte length, payload encoding mode, display metadata (title, artist, label, catalogue number, credits, URL), tone-field map, signed-release references, and optional sidecar pointer. Written across the **lead-in** and **run-out / locked-groove** bands using unified `2-2-2` RGB-LSB coding (6 bits/pixel).
* **`BRS1` (Record Stream):** Compact binary container carrying CRC-protected audio chunks (EnCodec `ECDC`, `RAW`, `MOSSNANO`, or extensions), track tables, optional encryption, and signatures. Written along the main **programme** Archimedean spiral in direct 24-bit RGB (`rgb`) or picture-matched **`toned-v3`** continuous background tone field (adaptive `16–20` bits/pixel with O(1) integer bilinear interpolation and lossless causal blue-noise feedback — see [`bitneedle/docs/tone-field.md`](bitneedle/docs/tone-field.md)).
* **`BSC1` (Sidecar, optional):** Steganographic extras (edition metadata, liner notes, re-authored labels) embedded in free carrier bands with its own replaceable attestation.

See [`bitneedle-format/README.md`](bitneedle-format/README.md) for the visual format guide and [`bitneedle-format/draft-bitneedle-picture-record-format-07.txt`](bitneedle-format/draft-bitneedle-picture-record-format-07.txt) for the normative specification.

---

## Record Geometry

Every profile takes its dimensions from the RIAA standard (with finishing-groove and run-out pitch limits from IEC 60098). The three physical sizes have three outer diameters, each starting its recorded band at its own diameter. A 10 in and a 12 in share one inner recording diameter.

| | 7 in `single45` | 7 in `single45vintage` | 10 in `ten` | 12 in `lp` |
| --- | --- | --- | --- | --- |
| Outside diameter | 6 7/8 in = **174.6 mm** | 6 7/8 in = **174.6 mm** | 9 7/8 in = **250.8 mm** | 11 7/8 in = **301.6 mm** |
| Outermost groove at recording pitch | 6 5/8 in = **168.3 mm** | 6 5/8 in = **168.3 mm** | 9 1/2 in = **241.3 mm** | 11 1/2 in = **292.1 mm** |
| Minimum inside diameter of recording | 4 1/4 in = **107.95 mm** | 4 1/4 in = **107.95 mm** | 4 3/4 in = **120.65 mm** | 4 3/4 in = **120.65 mm** |
| Label diameter | 92.1 mm | **84.0 mm** | 100.0 mm | 100.0 mm |
| Centre hole | 7.5 mm (+ 38.1 mm dink) | 7.5 mm (+ 38.1 mm dink) | 7.24 mm | 7.24 mm |

Label diameters follow published pressing-plant templates: 92 mm on modern 7 in pressings, 84 mm on `single45vintage` (leaving 39 px of label clearance vs 26 px on `single45`), and 100 mm on 10 in and 12 in pressings. Both 7 in profiles carry a 35.1 mm knockout inside the 38.1 mm dink (independent of hole style).

### The Groove, Rim to Label

The cut is one continuous spiral from rim to label. The stylus travels left to right through every band below, transitioning from the programme into the silent groove at the exact exit angle and terminating in a closed locked groove:

```text
   travel of the stylus  ─────────────────────────────────────────────────────▶

   r_outer   payload_outer   cut_inner      entry        lock    label_radius
      │           │              │             │            │          │
      ▼           ▼              ▼             ▼            ▼          ▼
   ┌──────┬────────────┬───────────────┬─────────────┬────────────┬────────┬──────┐
   │ rim  │  LEAD-IN   │   PROGRAMME   │SILENT GROOVE│  RUN-OUT   │  LOCK  │ LAND │
   │      │            │               │             │            │        │      │
   │ flat │ 2 turns    │ pitch = b     │ 2 px a turn │ 6.4 mm a   │ 1 turn │ bare │
   │ no   │ fixed      │ from the fit  │ 2 or 3 turns│ turn, at   │ closed │ vinyl│
   │groove│            │               │             │ least 3.2  │ IEC    │      │
   ├──────┼────────────┼───────────────┼─────────────┼────────────┴────────┼──────┤
   │  ―   │ BRD1 [1/2] │ audio payload │ free carrier│ BRD1 [2/2]          │  ―   │
   │      │ 2-2-2 LSB  │ rgb / toned-v3│ 2-2-2 LSB   │ 2-2-2 LSB           │      │
   │      │ 6 bits/px  │ 16–24 bits/px │ 6 bits/px   │ 6 bits/px           │      │
   └──────┴────────────┴───────────────┴─────────────┴─────────────────────┴──────┘
                        └── the cut stops where the programme ends;
                            the run-out takes the room to the lock
```

* **Lead-in:** Two fixed turns at the rim carrying the 29-byte `BRD1` prefix and leading segments (up to 2,428 bytes on an LP) using self-bootstrapping `2-2-2` RGB-LSB coding (6 bits/pixel, continuously toned to the artwork with causal blue-noise dithering).
* **Programme:** The `BRS1` audio stream, laid out from `payload_outer` inward at the solved pitch `b` down to `cut_inner_radius`. `toned-v3` automatically chooses the lowest `bpp` in `16..=20` that preserves crisp daylight between turns, stepping up to 20 bpp on full sides (~330 KB on 7", ~412 KB on 10", ~457 KB on 12").
* **Silent groove:** 2 px/turn (2–3 turns) bridging programme exit to run-out entry; exposed to `record-sidecar` as an addressable free carrier.
* **Run-out & Locked groove (Rev 4):** Constant-pitch run-out derived deterministically from `cut_inner_radius` (nominally 6.4 mm/turn, floor 3.2 mm/turn per IEC 60098), ending in a closed locked groove at IEC finishing-groove diameter (105.6 mm on 10"/12", 96.4 mm on 7"). Together they form the trailer carrier for any `BRD1` bytes exceeding lead-in capacity (guaranteed ≥ 512 bytes on every profile). See [`docs/DEAD_WAX_STUDY.md`](docs/DEAD_WAX_STUDY.md).
* **Land:** Bare vinyl between the locked groove and the paper label (2.9 mm on 12", 3.0 mm on 10", 2.3 mm on 7").

### Exact Canvas Radii (`576 × 576`)

Every profile fills the `576 × 576` canvas at `outer_radius_px = 287`, so the **label-to-disc ratio** communicates physical format identity on screen (52.7% for 7", 39.9% for 10", 33.2% for 12"):

| Feature | `single45` | `single45vintage` | `ten` | `lp` |
| --- | ---: | ---: | ---: | ---: |
| Disc edge | 287 px | 287 px | 287 px | 287 px |
| Outer rim thickness | 4 px | 4 px | 4 px | 4 px |
| Lead-in band thickness | 6 px | 6 px | 7 px | 5 px |
| Payload outer radius | 280 px | 280 px | 279 px | 281 px |
| Payload inner radius | 177 px | 177 px | 138 px | 115 px |
| Locked groove radius | 158.5 px | 158.5 px | 120.8 px | 100.5 px |
| Label radius | 151 px | 138 px | 114 px | 95 px |
| Spindle hole radius | 12 px | 12 px | 8 px | 7 px |
| Dink / knockout radius | 63 / 58 px | 63 / 58 px | none | none |
| Pixels per mm | 3.2875 | 3.2875 | 2.2884 | 1.9032 |

---

## Record Attestation

A pressed record is immutable, and its release commitment covers both the audio stream and every descriptive statement the record makes about itself (title, artist, label, catalogue number, copyright, credits, tone field, and cut geometry).

Four post-press items may arrive separately under deferred or replaceable signatures:

* **Chain anchor, ISRC, and barcode:** Issued after pressing; each requires a deferred attestation bound to the record's release commitment.
* **Sidecar (`BSC1`):** Designed to be rewritten as editions are issued or labels are re-authored; carries its own self-contained attestation replaced on each write.

The artist (via EIP-191 wallet signing or account-based creator authorisation), a platform, or both may sign one release commitment. `record-verify` reconstructs canonical identities, verifies Ed25519 / EIP-191 signatures, and validates append-only registration receipt chains. See [`bitneedle-format/README.md`](bitneedle-format/README.md) for full details.

---

## Repository Scope & Licensing

Different licences apply to the components in this workspace:

* **Apache License, Version 2.0** ([`LICENSE`](LICENSE)) applies to the decoding, verification, and interoperability crates.
* **CC0-1.0** applies to `bitneedle-id`.
* **Wavey Artist Source Licence** ([`LICENSE-ARTIST`](LICENSE-ARTIST)) applies to the record-authoring crates. Qualifying Artists and Artist Entities may use these crates to make and sell their own Bitneedle records; record labels, platforms, and other commercial users require a separate licence (see Section 15 of `LICENSE-ARTIST`).

A patent licence comes solely from the applicable component licence; every other patent right stays reserved on publication and patent-pending technology stays patent pending. Refer to [`PATENTS.md`](PATENTS.md) for the patent notice and the limited decoder pledge.

| Crate | Licence | Role |
| --- | --- | --- |
| [`bitneedle`](bitneedle) | Apache-2.0 | Reference CLI and library for decoding Bitneedle picture records. |
| [`record-core`](record-core) | Apache-2.0 | Shared geometry, record-profile, chunk/gap, and spiral-index primitives. |
| [`record-descriptor`](record-descriptor) | Apache-2.0 | `BRD1` descriptor wire format, parsing, `2-2-2` RGB-LSB decoding, and release commitment identity. |
| [`record-package`](record-package) | Apache-2.0 | Optional `BPK1` container for exact `BRD1`, `BRS1`, and `BSC1` component bytes. |
| [`record-decode`](record-decode) | Apache-2.0 | Decode and inspect Bitneedle picture-record PNG images. |
| [`record-verify`](record-verify) | Apache-2.0 | Canonical hashing, registration receipt chains, and Ed25519 / EIP-191 signature verification. |
| [`record-wasm`](record-wasm) | Apache-2.0 | WebAssembly facade for decoding, verification, and sidecar inspection. |
| [`bytes2rgb`](bytes2rgb) | Apache-2.0 | Blind decoder-side colour/byte utilities and `toned-v3` tone-field decoding. |
| [`test-spin`](test-spin) | Apache-2.0 | Record inspection, structure reporting, and verification test harness CLI. |
| [`bitneedle-id`](bitneedle-id) | CC0-1.0 | Typed prefixed ULID identifiers for public record objects. |
| [`record-groove`](record-groove) | Wavey Artist Source Licence | Byte-to-pixel carrier encoding, `toned-v3` tone-field authoring, and OKLCH helpers. |
| [`record-label`](record-label) | Wavey Artist Source Licence | Canonical label geometry and spindle/dink cutout authoring primitives. |
| [`record-render`](record-render) | Wavey Artist Source Licence | Constructs and renders finished `576 × 576` picture-record PNGs. |
| [`record-cut`](record-cut) | Wavey Artist Source Licence | Canonical `BRS1` stream authoring, `BRD1` descriptor authoring, and `GAP1` authoring. |
| [`record-sidecar`](record-sidecar) | Wavey Artist Source Licence | `BSC1` steganographic data carrier authoring, capacity planning, and sidecar attestation. |
| [`record-proof`](record-proof) | Wavey Artist Source Licence | Print-proof post-processing with colour calibration targets around the disc. |
| [`record-cut-wasm`](record-cut-wasm) | Wavey Artist Source Licence | WebAssembly facade for record rendering, programme assembly, and label profile helpers. |
| [`ordinals`](ordinals) | — | Browser-only recursive Bitcoin Ordinals record renderer (`record-core` spiral parity). |

This repository is the public reference implementation. The commercial Bitneedle authoring platform is a separate product.
