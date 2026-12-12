# Bitneedle

Bitneedle cuts a virtual vinyl record to exact RIAA and IEC 60098 geometry inside a lossless `576 × 576` RGBA image. Every physical band scales to real pressing dimensions: outer rim, lead-in, programme spiral, silent groove, run-out, finishing groove, label, and spindle hole. A decoder traces that groove from rim to centre and plays the audio directly from the pixels alone.

Any lossless image format works (PNG, lossless WebP, BMP, TIFF, or raw RGBA).

## How the Format Evolved

Bitneedle began in June 2024 with a secret Bitcoin drop: **Lori Asha** inscribed ***Sugar Free — Bitcoin Editions***, the first EP ever released on Bitcoin, with lead single *Westside* landing on-chain on **23 June 2024** — one month before its **22 July 2024** DSP release. Those first editions packed EnCodec 48 kHz audio into raw RGB track-map PNGs with no off-chain audio links, using a shared recursive browser runtime to plot the spiral, composite label artwork, and supply metadata.

The current standalone format (`draft-07`) moves everything into the image itself so a single picture record plays with no wrapper or external files:

* **Self-describing header (`BRD1`):** Disc profile, spiral pitch, stream length, display metadata, and release commitments sit inside the lead-in and run-out grooves.
* **Multi-track framed audio (`BRS1`):** CRC-checked audio chunks, track tables, and inter-track gaps (`GAP1`) follow RIAA and IEC 60098 vinyl geometry across four disc sizes.
* **Picture-matched grooves (`toned-v3`):** Continuous colour fields with causal blue-noise feedback blend the data groove directly into full-bleed record photography.
* **Post-press sidecars and Tape DRM (`BSC1` / `BTD1`):** Free groove bands carry replaceable edition metadata and optional quantum-safe key capsules so shared images play the open groove while lossless masters stay device-locked.

<table>
  <thead>
    <tr>
      <th align="center" width="50%">2024 · Bitcoin Edition</th>
      <th align="center" width="50%">Current format (<code>draft-07</code>)</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td align="center" valign="middle" width="50%">
        <img src="docs/assets/sugar-free-westside-2024.png" alt="Lori Asha — Westside (2024 Bitcoin Edition)" width="340" height="340" />
      </td>
      <td align="center" valign="middle" width="50%">
        <img src="docs/assets/lori-asha-compensate-draft-07.png" alt="Lori Asha — Compensate (draft-07 toned-v3 7-inch single45)" width="340" height="340" />
      </td>
    </tr>
    <tr>
      <td align="left" valign="top">
        <strong>Track:</strong> <em>Westside</em> (Lori Asha)<br />
        <strong>Format:</strong> <code>576×576</code> raw RGB track-map; external wrapper<br />
        <strong>Design:</strong> 1960s UK "Red A" white-label advance pressing<br />
        <strong>Edition:</strong> Secret Bitcoin drop · 23 June 2024 (1 month before its 22 July 2024 DSP release) · block <code>849,187</code> · <code>#71,847,905</code>
      </td>
      <td align="left" valign="top">
        <strong>Track:</strong> <em>Compensate</em> (Lori Asha)<br />
        <strong>Format:</strong> Standalone <code>toned-v3</code> picture-matched 7-inch <code>single45</code><br />
        <strong>Design:</strong> Full-bleed picture disc with colour-matched groove<br />
        <strong>Geometry:</strong> RIAA/IEC lead-in, programme, silent groove, run-out, finish, UK spindle
      </td>
    </tr>
  </tbody>
</table>

---

## Specifications and Documentation

| Document | Scope |
| --- | --- |
| [**Picture Record Format Specification (`draft-07`)**](bitneedle-format/draft-bitneedle-picture-record-format-07.txt) | Normative specification for `BRD1`, `BRS1`, `BSC1`, `BPK1`, RIAA/IEC disc geometry, `toned-v3`, and `2-2-2` RGB-LSB carriers. |
| [**Format Guide & Draft Index**](bitneedle-format/README.md) | Overview of format layers and archive of drafts `draft-00` through `draft-07` ([`TODO.md`](bitneedle-format/TODO.md)). |
| [**Quantum-Safe Tape DRM Specification (`BTD1` / `BTE1`)**](docs/TAPE_DRM_SPECIFICATION.md) | Two-tier playback (open `BRS1` groove + device-locked lossless master), X-Wing (`X25519 + ML-KEM-768`), `BTD1` wire layout, `BSC1` carrier plan, and `1..N` device re-encapsulation. |
| [**Tone-Field Specification (`toned-v3`)**](bitneedle/docs/tone-field.md) | Continuous background colour fields, two's-complement integer bilinear interpolation, and causal blue-noise feedback. |
| [**Tone Clock & Timing Notes**](bitneedle/docs/tone-clock.md) | Revolution timing and tone-clock behaviour. |
| [**Toned Palette Performance**](bitneedle/docs/toned-palette-performance.md) | Benchmarks and analysis for toned carrier encoding. |
| [**Dead Wax & Run-Out Study**](docs/DEAD_WAX_STUDY.md) | Silent groove, IEC 60098 run-out pitch limits, and finishing-groove study. |
| [**Lead-Out and Side-Fit Notes**](docs/LEAD_OUT_AND_FIT_HANDOVER.md) | Capacity fitting and lead-out geometry notes. |
| [**Recursive Ordinals Renderer**](ordinals/README.md) | Browser recursive Bitcoin Ordinals renderer with `record-core` spiral parity. |
| [**Changelog**](CHANGELOG.md) · [**Licence**](LICENSE) · [**Patents**](PATENTS.md) | Release history, Wavey Artist Source Licence, and patent notice. |

---

## Format Layers

A Bitneedle record is a `576 × 576` lossless RGBA image built from four binary layers (transportable prior to rendering inside an optional [`BPK1`](record-package/README.md) container):

* **`BRD1` (Record Descriptor):** Geometry, spiral pitch (`b_value`), `BRS1` byte length, payload encoding mode, release metadata (title, artist, label, catalogue number, copyright, credits, URL), `toned-v3` tone-field map, signed-release references, and optional sidecar pointer. Written in the **lead-in** band and overflow **run-out / finishing groove** using `2-2-2` RGB-LSB coding (6 bits/pixel). See [`record-descriptor`](record-descriptor/README.md).
* **`BRS1` (Record Stream):** CRC-protected audio chunks (`ECDC`, `MOSSNANO`, `GAP1`), track tables, and optional ChaCha20-Poly1305 encryption. Written along the **programme** spiral (Archimedean or vari-pitch) in 24-bit RGB (`rgb`), `toned-v1`, or `toned-v3` (16–20 bits/pixel). See [`record-core`](record-core/README.md) and [`record-cut`](record-cut/README.md).
* **`BSC1` (Sidecar, optional):** Post-press auxiliary container stored in free carrier bands (`silent_groove`, `trailer`, `leadIn`, `intergroove`, `label`) with replaceable attestation. See [`record-sidecar`](record-sidecar/README.md).
* **`BTD1` / `BTE1` (Quantum-Safe Lossless Tape DRM, optional):** Keeps `BRS1` open for viral offline sharing while sealing the 24-bit lossless master (`BTE1`) under a 256-bit `TCK` wrapped inside `BSC1` (`BTD1`) to the buyer's full 1,216-byte **X-Wing (`X25519 + ML-KEM-768`)** public key. Supports up-to-`N` device transfers via server re-encapsulation. See [`docs/TAPE_DRM_SPECIFICATION.md`](docs/TAPE_DRM_SPECIFICATION.md) and [`record-drm`](record-drm/README.md).

---

## Record Geometry

Each profile uses physical dimensions from the RIAA standard, with run-out pitch limits and finishing-groove diameters from IEC 60098.

| Dimension | 7 in `single45` | 7 in `single45vintage` | 10 in `ten` | 12 in `lp` |
| --- | --- | --- | --- | --- |
| Outside diameter | 6 7/8 in (174.6 mm) | 6 7/8 in (174.6 mm) | 9 7/8 in (250.8 mm) | 11 7/8 in (301.6 mm) |
| Outermost recording groove | 6 5/8 in (168.3 mm) | 6 5/8 in (168.3 mm) | 9 1/2 in (241.3 mm) | 11 1/2 in (292.1 mm) |
| Minimum inner recording diameter | 4 1/4 in (107.95 mm) | 4 1/4 in (107.95 mm) | 4 3/4 in (120.65 mm) | 4 3/4 in (120.65 mm) |
| Label diameter | 92.1 mm | 84.0 mm | 100.0 mm | 100.0 mm |
| Centre hole | 7.5 mm (+ 38.1 mm dink) | 7.5 mm (+ 38.1 mm dink) | 7.24 mm | 7.24 mm |

### Groove Bands, Rim to Label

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
   │groove│            │               │             │ IEC        │ IEC    │      │
   ├──────┼────────────┼───────────────┼─────────────┼────────────┴────────┼──────┤
   │  ―   │ BRD1 [1/2] │ audio stream  │ free carrier│ BRD1 [2/2]          │  ―   │
   │      │ 2-2-2 LSB  │ rgb / toned-v3│ 2-2-2 LSB   │ 2-2-2 LSB           │      │
   │      │ 6 bits/px  │ 16–24 bits/px │ 6 bits/px   │ 6 bits/px           │      │
   └──────┴────────────┴───────────────┴─────────────┴─────────────────────┴──────┘
                        └── programme ends here;
                            run-out fills the space to the finishing groove
```

### Canvas Radii (`576 × 576`)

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

Full geometry rules live in [`bitneedle-format/draft-bitneedle-picture-record-format-07.txt`](bitneedle-format/draft-bitneedle-picture-record-format-07.txt) and [`docs/DEAD_WAX_STUDY.md`](docs/DEAD_WAX_STUDY.md).

---

## Attestation and Tape DRM

A pressed record is immutable. Its release commitment hashes the `BRS1` audio stream and `BRD1` metadata, signed using binary SHA-256 + Ed25519 envelopes (`SignedReleaseReference` in segment 16 and additional signatures in segment 31).

Two post-press extensions sit outside the core release signature:

* **Deferred registrar fields (segments 26–29):** Chain anchor, ISRCs, and UPC/EAN barcodes signed together under `deferred_attestation`.
* **Sidecar (`BSC1`) and Tape DRM (`BTD1`):** Rewritable edition extras and quantum-safe lossless key capsules (`X-Wing` `X25519 + ML-KEM-768` + `XChaCha20-Poly1305` + `Ed25519`) bound to the record's invariant `BRD1` hash so device transfers re-stamp the PNG without altering the EnCodec groove. See [`docs/TAPE_DRM_SPECIFICATION.md`](docs/TAPE_DRM_SPECIFICATION.md).

---

## Workspace Crates and Licensing

This repository is **source-available, not open-source**, under the **Wavey Artist Source Licence** ([`LICENSE`](LICENSE) / [`LICENSE-ARTIST`](LICENSE-ARTIST)). Qualifying Artists and Artist Entities may use these crates free of charge to create, play, distribute, and sell their own records. Record labels, platforms, technology providers, and other commercial users require a separate written licence (`label@yl.vin`; see Section 15 of [`LICENSE`](LICENSE)).

`CC0-1.0` applies only to `bitneedle-id` and the specification text in `bitneedle-format/` and grants no patent rights. See [`PATENTS.md`](PATENTS.md).

| Crate | Licence | Role |
| --- | --- | --- |
| [`bitneedle`](bitneedle/README.md) | Wavey Artist Source Licence | Library facade re-exporting decoding, descriptor, package, and sidecar crates. |
| [`record-core`](record-core/README.md) | Wavey Artist Source Licence | Disc profiles, RIAA/IEC geometry, `BRS1`/`GAP1` framing, and spiral-index tables. |
| [`record-descriptor`](record-descriptor/README.md) | Wavey Artist Source Licence | `BRD1` wire format, `toned-v3` tone-field map, `2-2-2` RGB-LSB codec, and release commitments. |
| [`record-package`](record-package/README.md) | Wavey Artist Source Licence | Optional `BPK1` container for `BRD1`, `BRS1`, and `BSC1` bytes. |
| [`record-decode`](record-decode/README.md) | Wavey Artist Source Licence | Decoder and inspector for Bitneedle record images (`rgb`, `toned-v1`, `toned-v3`, `2-2-2`). |
| [`record-verify`](record-verify) | Wavey Artist Source Licence | Trust-policy verification trait and helper for `SignedReleaseReference` envelopes. |
| [`record-wasm`](record-wasm) | Wavey Artist Source Licence | WebAssembly facade for decoding, verification, and sidecar inspection. |
| [`bytes2rgb`](bytes2rgb/README.md) | Wavey Artist Source Licence | Colour/byte utilities and `toned-v3` blind tone-field decoding. |
| [`test-spin`](test-spin/README.md) | Wavey Artist Source Licence | Record inspection, structure reporting, and verification CLI. |
| [`record-groove`](record-groove/README.md) | Wavey Artist Source Licence | Byte-to-pixel carrier encoding, `toned-v3` tone-field encoding, and OKLCH utilities. |
| [`record-label`](record-label/README.md) | Wavey Artist Source Licence | Label geometry and spindle/dink cutout primitives. |
| [`record-render`](record-render/README.md) | Wavey Artist Source Licence | Renders `576 × 576` RGBA picture-record images with PNG output helpers. |
| [`record-cut`](record-cut/README.md) | Wavey Artist Source Licence | `BRS1` stream authoring, `BRD1` descriptor authoring, and `GAP1` authoring. |
| [`record-sidecar`](record-sidecar/README.md) | Wavey Artist Source Licence | `BSC1` sidecar authoring, capacity planning, and sidecar attestation. |
| [`record-drm`](record-drm/README.md) | Wavey Artist Source Licence | Quantum-safe X-Wing (`X25519 + ML-KEM-768`) `BTD1`/`BTE1` Tape DRM and `BSC1` embedding. |
| [`record-proof`](record-proof/README.md) | Wavey Artist Source Licence | Print-proof post-processing with corner colour-calibration targets. |
| [`record-cut-wasm`](record-cut-wasm/README.md) | Wavey Artist Source Licence | WebAssembly facade for record rendering, programme assembly, and label profiles. |
| [`bitneedle-id`](bitneedle-id) | CC0-1.0 | Typed prefixed ULID identifiers (no patent grant). |
| [`ordinals`](ordinals/README.md) | Wavey Artist Source Licence | Browser recursive Bitcoin Ordinals record renderer (`record-core` spiral parity). |

---

## 2024 Bitcoin Ordinals Archive

Between 23 June and 15 July 2024, UK artist **Lori Asha** secretly dropped the first EP ever inscribed on Bitcoin as eight Bitneedle 45 rpm singles — ***Sugar Free — Bitcoin Editions*** ([gallery](https://nft.loriasha.xyz/) · [concept notes](https://test.loriasha.xyz/concept/) · [jukebox](https://test.loriasha.xyz/)), opening with *Westside* one month ahead of its 22 July 2024 DSP release.

<details>
<summary>On-chain inscription log (June–July 2024)</summary>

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

</details>
