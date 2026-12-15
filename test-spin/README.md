# test-spin

Diagnostic inspection, manifest reporting, and carrier-tier verification for Bitneedle 1.0 picture records.

`test-spin` decodes and validates the `WVR1` rim descriptor (including Reed-Solomon self-healing and press or deferred commitments), the `WVA1` `FrameHeaderV2` audio stream, `WVG1` gap rings, and `WVS1` sidecar carriers (`WVD1` display headers, attestations, and `BTD1` Tape capsules), formatting flat human-readable and JSON reports.

Run the CLI inspector from the workspace with:

```sh
record-test [--verbose] <record.png> [bundle.json] [manifest]
```

## Licence

This crate is source-available under the **Wavey Artist Source Licence** (`LICENSE`). Patent pending. All patent rights are reserved except as expressly granted by the licence. Commercial licensing: `label@yl.vin`. This crate is not open-source software.
