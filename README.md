# Bitneedle picture record format 1.0

Bitneedle cuts a virtual vinyl record to RIAA and IEC 60098 physical geometry inside a lossless `576 x 576` RGBA image. Every physical band scales to real pressing dimensions: outer rim, lead-in, program spiral, silent groove, run-out, finishing lock ring, label, and UK `7.24 mm` spindle hole. A decoder traces that groove from rim to center in exact integer `Q16.16` coordinates and plays the audio directly from the pixels.

Any lossless image format works (PNG, lossless WebP, BMP, TIFF, or raw RGBA).

## Format evolution

Bitneedle began in June 2024 with a Bitcoin Ordinals release: **Lori Asha** inscribed ***Sugar Free (Bitcoin Editions)***, the first EP inscribed on Bitcoin, with lead single *Westside* landing on-chain on **23 June 2024** ahead of its **22 July 2024** streaming release. Those 2024 editions stored EnCodec 48 kHz audio in raw RGB track-map PNGs rendered by a shared recursive browser script.

The official **Bitneedle picture record format 1.0** (`WVR1` / `WVA1` / `WVS1` / `WVP1`) embeds the entire self-healing record stack inside a standalone `576 x 576` image:

* **Self-healing rim descriptor (`WVR1`):** Disc profile, `Q16.16` spiral pitch, `WVA1` stream length, release identity, credits, ISRC/ISWC/GTIN codes, `toned-v3` field map, and press signatures sit in the `2-2-2` RGB-LSB lead-in and run-out grooves with interleaved `GF(256)` Reed-Solomon parity.
* **Groove-order `FrameHeaderV2` audio (`WVA1` and `WVG1`):** CRC-32-checked audio packets (`ECDC`, `OPUS`, `OPUS-CUSTOM`, `FLAC`), zero-nonce `NTE1` encryption, and `WVG1` Cauchy `GF(256)` inter-track repair rings follow integer `Q16.16` spiral paths.
* **Picture-matched grooves (`toned-v3`):** Continuous `N x N` color fields with integer bilinear interpolation and lossless causal blue-noise feedback blend the data groove into full-bleed record photography or solid colored vinyl.
* **Post-press sidecars and Tape DRM (`WVS1`, `WVD1`, and `BTD1`):** Free groove bands and integer Rec. 709 `Q8` pixel pairs carry `DeflateRaw` metadata, 32-byte binary `WVD1` display headers, and X-Wing (`X25519 + ML-KEM-768`) key capsules so shared PNGs play the open groove while lossless masters stay device-locked.

<table>
  <thead>
    <tr>
      <th align="center" width="50%">2024 Bitcoin Edition</th>
      <th align="center" width="50%">Bitneedle picture record format 1.0</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td align="center" valign="middle" width="50%">
        <img src="docs/assets/sugar-free-westside-2024.png" alt="Lori Asha, Westside (2024 Bitcoin Edition)" width="340" height="340" />
      </td>
      <td align="center" valign="middle" width="50%">
        <img src="docs/assets/lori-asha-compensate-draft-07.png" alt="Lori Asha, Compensate (toned-v3 7-inch single45)" width="340" height="340" />
      </td>
    </tr>
    <tr>
      <td align="left" valign="top">
        <strong>Track:</strong> <em>Westside</em> (Lori Asha)<br />
        <strong>Format:</strong> <code>576x576</code> raw RGB track-map with external wrapper<br />
        <strong>Design:</strong> 1960s UK "Red A" white-label advance pressing<br />
        <strong>Edition:</strong> 23 June 2024, block <code>849,187</code>, <code>#71,847,905</code>
      </td>
      <td align="left" valign="top">
        <strong>Track:</strong> <em>Compensate</em> (Lori Asha)<br />
        <strong>Format:</strong> Standalone <code>WVR1</code> + <code>WVA1</code> <code>toned-v3</code> 7-inch <code>single45</code><br />
        <strong>Design:</strong> Full-bleed picture disc with color-matched groove<br />
        <strong>Geometry:</strong> RIAA and IEC 60098 bands with UK <code>7.24 mm</code> spindle hole
      </td>
    </tr>
  </tbody>
</table>

---

## Specifications and documentation

| Document | Scope |
| --- | --- |
| [**Bitneedle picture record format 1.0 specification**](bitneedle-format/bitneedle-picture-record-format-1.0.txt) | Official normative specification for `WVR1`, `WVA1`, `WVG1`, `WVS1`, `WVD1`, `WVC1`, `WVP1`, `Q16.16` spiral math, `GF(256)` FEC, and test vectors. |
| [**Format Guide and Draft Archive**](bitneedle-format/README.md) | Visual overview of 1.0 layers and archive of historical drafts `draft-00` through `draft-07` ([`TODO.md`](bitneedle-format/TODO.md)). |
| [**Quantum-Safe Tape DRM Specification (`BTD1` / `BTE1`)**](docs/TAPE_DRM_SPECIFICATION.md) | Two-tier playback (open `WVA1` groove + device-locked lossless master), X-Wing (`X25519 + ML-KEM-768`), and `1..N` device re-encapsulation. |
| [**Dead Wax and Run-Out Study**](docs/DEAD_WAX_STUDY.md) | Silent groove, IEC 60098 run-out pitch limits, and finishing-groove study. |
| [**Lead-Out and Side-Fit Notes**](docs/LEAD_OUT_AND_FIT_HANDOVER.md) | Capacity fitting and lead-out geometry notes. |
| [**Recursive Ordinals Renderer**](ordinals/README.md) | Browser recursive Bitcoin Ordinals renderer with bit-exact `record-core` `Q16.16` spiral parity. |
| [**Changelog**](CHANGELOG.md), [**License**](LICENSE), [**Patents**](PATENTS.md) | `1.0.0` release notes, Wavey Artist Source Licence, and patent notice. |

---

## Record geometry (`576 x 576`)

Three physical vinyl sizes scale RIAA dimensions onto `outer_radius = 287 px` with IEC 60098 lead-out geometry (revision 4). All three profiles use the UK and LP standard `7.24 mm` spindle hole (`SmallSpindle`) by default. The US 45 `38.1 mm` dink (`63 px`) remains an explicit 7-inch center option (`LargeDink` or `PushOutKnockout`).

| Feature | 7 in `single45` (`0`) | 10 in `ten` (`2`) | 12 in `lp` (`1`) |
| --- | ---: | ---: | ---: |
| Finished diameter | `174.6 mm` (`287 px` r) | `250.825 mm` (`287 px` r) | `301.6 mm` (`287 px` r) |
| Default speed | `45` RPM (`64,000` smp/rev) | `45` RPM (`64,000` smp/rev) | `33 1/3` RPM (`86,400` smp/rev) |
| Outer rim thickness | `4 px` | `4 px` | `4 px` |
| Lead-in band thickness | `6 px` | `7 px` | `5 px` |
| Payload outer radius | `280 px` | `279 px` | `281 px` |
| Payload inner radius | `177 px` | `138 px` | `115 px` |
| Program floor radius | `175 px` | `135 px` | `113 px` |
| Finishing lock radius | `158.5 px` | `120.8 px` | `100.5 px` |
| Label radius | `151 px` (`92.1 mm`) | `114 px` (`100.0 mm`) | `95 px` (`100.0 mm`) |
| UK spindle hole radius | `12 px` (`7.24 mm`) | `8 px` (`7.24 mm`) | `7 px` (`7.24 mm`) |
| Optional US 45 dink / knockout | `63 / 58 px` (`38.1 mm`) | none | none |
| Pixels per mm | `3.2875` | `2.2884` | `1.9032` |

---

## Release identity, rights, and industry metadata

`WVR1` embeds both press-time and post-press industry metadata directly on the rim without external sidecar files:

* **Release and pressing topology (`0x01`):** 16-byte `rel_` ULID (with deterministic 11-symbol `yl_` catalog derivation), Unix press timestamp (`created_at`), rational `PlaybackSpeed`, center-hole mode, `side_topology` (`side`, `disc_number`, `disc_count`, multi-side `set_id`), and dead-wax `matrix_number`.
* **Sound recording rights (`P`-line and ISRC, `0x02`):** `copyright_year` and `copyright_holder`, plus per-track ISO 3901 12-character `TrackIsrc` codes (`CC-XXX-YY-NNNNN`) signed at press time.
* **Publishing rights (`C`-line and ISWC, `0x02`):** `composition_copyright` (`year` and `holder`), plus per-track ISO 15707 11-character `TrackIswc` codes (`T-NNN.NNN.NNN-C`) verified with ISO 15707 weighted modulo-10 check digits.
* **Commercial and editorial metadata (`0x02`):** GS1 `GTIN-12` (`UPC-A`), `GTIN-13` (`EAN-13`), or `GTIN-14` barcode verified with GS1 modulo-10 check digits, label `catalog_number`, ISO 8601 street `release_date` (`YYYY-MM-DD`), per-track artist and role `track_credits`, `artwork_credit`, `ContentAdvisory` (`Clean`, `Explicit`, `Instrumental`), `genre`, BCP-47 `language`, `license`, and `canonical_url`.
* **Post-press registrar trailer (`0x11`):** Dubplates pressed without an ISRC, barcode, or chain anchor can still receive registrar-signed deferred assignments after pressing without altering the artist's press commitment.

---

## Workspace crates (`1.0.0`) and licensing

This repository is source-available under the **Wavey Artist Source Licence** ([`LICENSE`](LICENSE) / [`LICENSE-ARTIST`](LICENSE-ARTIST)). Qualifying Artists and Artist Entities may use these crates free of charge to create, play, distribute, and sell their own records. Record labels, platforms, technology providers, and other commercial users require a separate written license (`label@yl.vin`; see Section 15 of [`LICENSE`](LICENSE)).

`CC0-1.0` applies to `bitneedle-id` and the specification text in `bitneedle-format/` without granting patent rights. See [`PATENTS.md`](PATENTS.md).

| Crate | License | Role |
| --- | --- | --- |
| [`bitneedle`](bitneedle/README.md) | Wavey Artist Source Licence | Facade crate re-exporting core, descriptor, decode, sidecar, and package crates. |
| [`record-core`](record-core/README.md) | Wavey Artist Source Licence | RIAA/IEC profiles, `Q16.16` spiral tracer, `GF(256)` RS and Cauchy FEC, `WVA1`, `WVG1`, and `NTE1`. |
| [`record-descriptor`](record-descriptor/README.md) | Wavey Artist Source Licence | `WVR1` rim descriptor, ISRC/ISWC/GTIN validation, RS self-healing, `WVC1`, and commitments. |
| [`record-package`](record-package/README.md) | Wavey Artist Source Licence | `WVP1` (`.wvp`) package container with lossless `ArtworkBase` PNG reconstruction. |
| [`record-decode`](record-decode/README.md) | Wavey Artist Source Licence | `WVR1` and `WVA1` image decoder with RS rim self-healing and `WVG1` Cauchy packet recovery. |
| [`record-verify`](record-verify) | Wavey Artist Source Licence | Signature verification trait and helpers for press and deferred attestations. |
| [`record-wasm`](record-wasm) | Wavey Artist Source Licence | WebAssembly facade for decoding, verification, `WVS1` inspection, and packed Ordinals extraction. |
| [`bytes2rgb`](bytes2rgb/README.md) | Wavey Artist Source Licence | Planar Clamped-Gradient prefix-tree `toned-v3` coder and integer Rec. 709 `Q8` luma helpers. |
| [`test-spin`](test-spin/README.md) | Wavey Artist Source Licence | Record inspection, flat manifest reporting, and carrier-tier verification CLI. |
| [`record-groove`](record-groove/README.md) | Wavey Artist Source Licence | `rgb` and `toned-v3` groove pixel encoding and color utilities. |
| [`record-label`](record-label/README.md) | Wavey Artist Source Licence | Label geometry and UK spindle / optional 45 dink cutout primitives. |
| [`record-render`](record-render/README.md) | Wavey Artist Source Licence | `576 x 576` RGBA picture-record press and lossless multi-format export. |
| [`record-cut`](record-cut/README.md) | Wavey Artist Source Licence | `WVA1` stream authoring, `WVG1` Cauchy gap authoring, and `WVR1` descriptor authoring. |
| [`record-sidecar`](record-sidecar/README.md) | Wavey Artist Source Licence | `WVS1` (`DeflateRaw`) sidecar, 32-byte binary `WVD1` display header, and RS carrier embedding. |
| [`record-drm`](record-drm/README.md) | Wavey Artist Source Licence | Post-quantum X-Wing (`X25519 + ML-KEM-768`) `BTD1`/`BTE1` Tape DRM and `WVS1` embedding. |
| [`record-proof`](record-proof/README.md) | Wavey Artist Source Licence | `WVPF` corner print-calibration targets and QR metadata. |
| [`record-cut-wasm`](record-cut-wasm/README.md) | Wavey Artist Source Licence | WebAssembly facade for record rendering, program assembly, and `WVP1` packaging. |
| [`bitneedle-id`](bitneedle-id) | CC0-1.0 | Typed prefixed ULID identifiers (`rel_`, `trk_`, `wvs_`) and `yl_` catalog codes. |
| [`ordinals`](ordinals/README.md) | Wavey Artist Source Licence | Browser recursive Bitcoin Ordinals renderer matching `record-core` `Q16.16` spirals bit-for-bit. |

---

## 2024 Bitcoin Ordinals archive

Between 23 June and 15 July 2024, UK artist **Lori Asha** inscribed eight 45 RPM singles on Bitcoin as ***Sugar Free (Bitcoin Editions)*** ([gallery](https://nft.loriasha.xyz/), [concept notes](https://test.loriasha.xyz/concept/), [jukebox](https://test.loriasha.xyz/)), opening with *Westside* one month ahead of its 22 July 2024 streaming release.

<details>
<summary>On-chain inscription log (June to July 2024)</summary>

| # | Track | Duration | Track-map inscription (UTC) | Block | Wrapper inscription (UTC) | Block |
|---:|---|---:|---|---:|---|---:|
| 1 | **Westside** | 3:29 | `#71,847,905` (2024-06-23 19:18:41) | 849,187 | `#72,221,443` (2024-07-02 00:06:42) | 850,303 |
| 2 | **There Is A Light** | 3:49 | `#71,858,041` (2024-06-24 03:50:40) | 849,244 | `#72,222,084` (2024-07-02 00:22:53) | 850,305 |
| 3 | **Sugar Free** | 2:46 | `#71,865,362` (2024-06-24 19:41:36) | 849,346 | `#72,222,092` (2024-07-02 00:22:53) | 850,305 |
| 4 | **As It Seems** | 2:53 | `#71,867,558` (2024-06-25 01:09:54) | 849,379 | `#72,222,093` (2024-07-02 00:22:53) | 850,305 |
| 5 | **Pray For Me** | 4:07 | `#72,040,280` (2024-06-29 21:41:09) | 850,019 | `#72,222,088` (2024-07-02 00:22:53) | 850,305 |
| 6 | **I Want Her** | 2:28 | `#72,197,555` (2024-07-01 17:42:36) | 850,267 | `#72,222,083` (2024-07-02 00:22:53) | 850,305 |
| 7 | **After Dark** | 3:19 | `#72,224,064` (2024-07-02 01:08:40) | 850,308 | `#72,226,250` (2024-07-02 01:31:36) | 850,311 |
| 8 | **1976** | 3:48 | `#72,540,718` (2024-07-14 17:16:15) | 852,161 | `#72,563,648` (2024-07-15 03:15:36) | 852,241 |

</details>
