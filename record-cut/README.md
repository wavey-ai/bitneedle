# record-cut

Canonical Bitneedle 1.0 `WVA1` groove audio stream authoring, `WVG1` Cauchy `GF(256)` inter-track repair-ring authoring, and `WVR1` rim descriptor construction.

This crate builds valid `WVA1` record streams (`FrameHeaderV2` packets with IEEE CRC-32, compact 11-byte binary `ECDC` wire configs, track revolution mappings, explicit track-gap ranges, and zero-nonce `NTE1` authenticated encryption).

* `descriptor`: Authoring facade converting `RecordDescriptorInput` (including press-time ISO 3901 ISRCs, ISO 15707 ISWCs, GS1 GTIN/UPC/EAN barcodes, release dates, and editorial metadata) into self-healing `WVR1` rim bytes.
* `gap`: Authoring helpers for `WVG1` silent inter-track bands and systematic Cauchy `GF(256)` audio-packet parity shards.

## License

This crate is source-available under the Wavey Artist Source Licence. Individual artists and artist-controlled entities may use it free of charge to create and sell records containing their own work. Record labels, platforms, hosted services, technology providers, and other commercial users require a separate license from Wavey Inc. Commercial licensing: `label@yl.vin`. This crate is not open-source software.
