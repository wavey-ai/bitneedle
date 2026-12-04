# bytes2rgb

Color and tone-field decoding utilities for Bitneedle.

This crate recovers byte streams from the RGBA pixel data of Bitneedle
picture-record objects, including RGB byte recovery, grayscale metadata
recovery, toned-palette and continuous tone-field (`toned-v3`) blind recovery,
`2-2-2` RGB-LSB recovery, and PNG decoding.

## Licence

This crate is source-available under the **Wavey Artist Source Licence**
(`LICENSE`). Individual artists and artist-controlled entities may use it free
of charge to create and sell records containing their own work. Record labels,
platforms, hosted services, technology providers, and other commercial users
require a separate licence from Wavey Inc.

Patent pending. All patent rights are reserved except as expressly granted by
the licence. Commercial licensing: `licence@yl.vin`

This crate is not open-source software.
