# Bitneedle Picture Record Format (draft-07) — Remaining Items

## Completed in draft-07
- [x] Defined `toned-v1` exact reversible Rec. 709 iso-luma palette construction & symbol ordering in-document (Section 8.2.1)
- [x] Defined `toned-v2` (multi-ring Tone Clock v1/v2, `pixel_angle`, `pixel_radius`, frozen splitmix64 blenders) in-document (Section 8.3)
- [x] Specified groove handedness, `join_groove_chain` thinning, Lead-Out Geometry Revision 4, and real-world vinyl segments 36–41

## Open — for draft-08 / interoperability test suite
- [ ] Add concrete binary test vectors — Appendix A is currently structural summaries only, no bytes:
  - [ ] One complete BRD1 stream with expected CRC-32
  - [ ] One BRS1 metadata header + chunk set with CRC (+ optional signature)
  - [ ] `splitmix64` (`blend_unit` / `blend_unit_across`) first-N outputs; Mulberry32 first-N outputs (carrier shuffle)
  - [ ] GAP1 xorshift32 filler keystream for a declared seed
  - [ ] Short worked spiral: first ~10 traced pixel coordinates (Archimedean + one vari-pitch set, post-`join_groove_chain`)
- [ ] Make exact-digital guarantee determinable across libm implementations: pin correctly-rounded `cos`/`sin`/`atan2`/`hypot`/`tanh` (e.g. `libm` / CORE-MATH) or specify integer-fixed-point equivalents, rounding mode, and FMA policy
- [ ] Scope or reference ECDC/MOSSNANO wire specifications (Section 12.2 hashes "ECDC entry bytes")
