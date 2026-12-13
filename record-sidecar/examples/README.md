# record-sidecar examples

Runnable spikes against `record-sidecar`. Build any example with `cargo run -p record-sidecar --example <name> -- <args>`.

## Inscription spikes

Three experimental examples test carrying `WVS1` sidecar bytes inside handwritten edition marks on the center label:

1. `inscription_label_spike`: Control case embedding an AVIF item through `rewrite_record_png` with `carriers: ["label"]` and verifying both the `WVA1` audio stream and the recovered `WVS1` payload.
2. `inscription_only_spike`: Restricts carrier pairs to a supplied glyph mask.
3. `pairformed_inscription_spike`: Combines visible stroke relief in pair common mode with data bits in pair differential mode.

## Production sidecar embedding

Production editions embed `WVS1` items across the five-tier carrier plan (`leadIn`, `silentGroove`, `trailer`, `intergroove`, `label`) via `rewrite_record_png` and recover them via `decode_record_png_sidecar_bytes`, using the 48-byte `WVS1` pointer in `WVR1` trailer tag `0x10`.

## Other examples

* `patch_cache_encryption`: Rotates the `WVC1` local cache-encryption secret in `WVR1` trailer tag `0x12` in place (`patch_record_png_cache_encryption_secret`).
