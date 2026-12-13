// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Authoring-side construction of `WVG1` inter-track silence and Cauchy `GF(256)`
//! audio-repair payloads.

use anyhow::Result;
use record_core::gap::{
    encode_cauchy_gap_payload, gap_payload_byte_length, gap_sample_count_from_seconds,
    GapRenderContext,
};

pub fn derive_gap_seed(
    record_identity: &[u8],
    musical_boundary_index: u64,
    gap_ordinal: u64,
    record_profile: &str,
    sample_count: u64,
) -> u32 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

    let mut hash = FNV_OFFSET;
    let mut mix = |bytes: &[u8]| {
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    };

    mix(record_identity);
    mix(&musical_boundary_index.to_be_bytes());
    mix(&gap_ordinal.to_be_bytes());
    mix(record_profile.as_bytes());
    mix(&sample_count.to_be_bytes());

    let folded = (hash ^ (hash >> 32)) as u32;
    if folded == 0 {
        0x9E37_79B9
    } else {
        folded
    }
}

/// Encode a `WVG1` quiet-filler inter-track gap payload of `payload_byte_length`.
pub fn encode_gap_payload(
    sample_count: u64,
    payload_byte_length: usize,
    seed: u32,
) -> Result<Vec<u8>> {
    encode_cauchy_gap_payload(sample_count, payload_byte_length, seed, 0, &[])
}

/// Encode a `WVG1` inter-track gap carrying systematic Cauchy `GF(256)` parity
/// shards over `preceding_track_packets` (`first_packet_index..`).
pub fn encode_gap_payload_with_cauchy_fec(
    sample_count: u64,
    payload_byte_length: usize,
    seed: u32,
    first_packet_index: u16,
    preceding_track_packets: &[&[u8]],
) -> Result<Vec<u8>> {
    encode_cauchy_gap_payload(
        sample_count,
        payload_byte_length,
        seed,
        first_packet_index,
        preceding_track_packets,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_gap_payload(
    duration_seconds: f64,
    sample_rate: u32,
    record_profile: &str,
    render_context: &GapRenderContext,
    record_identity: &[u8],
    musical_boundary_index: u64,
    gap_ordinal: u64,
) -> Result<Vec<u8>> {
    let sample_count = gap_sample_count_from_seconds(duration_seconds, sample_rate)?;
    let payload_byte_length =
        gap_payload_byte_length(duration_seconds, record_profile, render_context)?;
    let seed = derive_gap_seed(
        record_identity,
        musical_boundary_index,
        gap_ordinal,
        record_profile,
        sample_count,
    );
    encode_gap_payload(sample_count, payload_byte_length, seed)
}

#[allow(clippy::too_many_arguments)]
pub fn build_cauchy_gap_payload(
    duration_seconds: f64,
    sample_rate: u32,
    record_profile: &str,
    render_context: &GapRenderContext,
    record_identity: &[u8],
    musical_boundary_index: u64,
    gap_ordinal: u64,
    first_packet_index: u16,
    preceding_track_packets: &[&[u8]],
) -> Result<Vec<u8>> {
    let sample_count = gap_sample_count_from_seconds(duration_seconds, sample_rate)?;
    let payload_byte_length =
        gap_payload_byte_length(duration_seconds, record_profile, render_context)?;
    let seed = derive_gap_seed(
        record_identity,
        musical_boundary_index,
        gap_ordinal,
        record_profile,
        sample_count,
    );
    encode_gap_payload_with_cauchy_fec(
        sample_count,
        payload_byte_length,
        seed,
        first_packet_index,
        preceding_track_packets,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use record_core::gap::validate_gap_payload;

    fn ctx() -> GapRenderContext {
        GapRenderContext::for_profile("single45").unwrap()
    }

    #[test]
    fn build_gap_payload_and_cauchy_gap_payload_validate() {
        let payload =
            build_gap_payload(2.0, 48_000, "single45", &ctx(), b"release-xyz", 0, 0).unwrap();
        let header = validate_gap_payload(&payload).unwrap();
        assert_eq!(header.sample_count, 96_000);
        assert!(header.cauchy_fec.is_none());

        let p0 = vec![0xAA; 500];
        let p1 = vec![0xBB; 500];
        let fec_payload = build_cauchy_gap_payload(
            2.0,
            48_000,
            "single45",
            &ctx(),
            b"release-xyz",
            0,
            0,
            0,
            &[p0.as_slice(), p1.as_slice()],
        )
        .unwrap();
        let fec_hdr = validate_gap_payload(&fec_payload).unwrap();
        assert!(fec_hdr.cauchy_fec.is_some());
    }
}
