// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! `WVA1` packet framing built on Wavey `frame_header::FrameHeaderV2`.
//!
//! Every audio or repair-gap packet on the groove carries a binary
//! [`FrameHeaderV2`] prefix with IEEE CRC-32 protection covering both the
//! header and payload bytes, optional sample-exact `pts`, `FLAG_DISCONTINUITY`
//! across silent inter-track gaps, and `FLAG_ENCRYPTED` for zero-nonce-overhead
//! `NTE1` authenticated encryption.

use anyhow::{anyhow, bail, ensure, Result};
pub use frame_header::{EncodingFlag, Endianness, FrameHeaderV2};
use std::io::Cursor;

/// Compatibility constant retained for callers sizing legacy buffer estimates;
/// `WVA1` (`NTE1`) derives deterministic nonces and writes 0 nonce bytes per packet.
pub const ENCRYPTED_CHUNK_NONCE_LENGTH: usize = 12;

/// Packet framing parameters for one `WVA1` `FrameHeaderV2` packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WvaPacketHeaderSpec {
    pub encoding: EncodingFlag,
    pub frame_count: u32,
    pub sample_rate: u32,
    pub channels: u8,
    pub pts: Option<u64>,
    pub discontinuity: bool,
    pub encrypted: bool,
}

impl Default for WvaPacketHeaderSpec {
    fn default() -> Self {
        Self {
            encoding: EncodingFlag::Opus,
            frame_count: 0,
            sample_rate: 48_000,
            channels: 2,
            pts: None,
            discontinuity: false,
            encrypted: false,
        }
    }
}

/// Snaps an arbitrary `u32` sample rate to a valid [`FrameHeaderV2`] code rate
/// (`8000..=192000`), preserving exact rates for all standard audio clocks.
pub fn canonical_frame_header_sample_rate(sample_rate: u32) -> u32 {
    if FrameHeaderV2::VALID_SAMPLE_RATES.contains(&sample_rate) {
        return sample_rate;
    }
    if sample_rate == 0 {
        return 48_000;
    }
    *FrameHeaderV2::VALID_SAMPLE_RATES
        .iter()
        .min_by_key(|&&valid| valid.abs_diff(sample_rate))
        .unwrap_or(&48_000)
}

/// Decoded byte ranges and `FrameHeaderV2` fields of one `WVA1` packet within
/// the stream buffer it was parsed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkRanges {
    pub chunk_start: usize,
    pub chunk_end: usize,
    pub header: FrameHeaderV2,
    pub crc32: u32,
    pub pts: Option<u64>,
    pub frame_count: u32,
    pub discontinuity: bool,
    pub encrypted: bool,
    pub payload_start: usize,
    pub payload_end: usize,
}

/// Encode one `WVA1` packet prefixed by a CRC-protected [`FrameHeaderV2`].
pub fn encode_wva1_packet(spec: WvaPacketHeaderSpec, payload: &[u8]) -> Result<Vec<u8>> {
    if payload.is_empty() {
        bail!("WVA1 packet payload must not be empty");
    }
    let payload_size =
        u32::try_from(payload.len()).map_err(|_| anyhow!("WVA1 packet payload exceeds u32"))?;
    let sample_rate = canonical_frame_header_sample_rate(spec.sample_rate);
    let channels = spec.channels.clamp(1, 32);
    let mut packet_flags = 0u8;
    if spec.discontinuity {
        packet_flags |= FrameHeaderV2::FLAG_DISCONTINUITY;
    }
    if spec.encrypted {
        packet_flags |= FrameHeaderV2::FLAG_ENCRYPTED;
    }

    let bits_per_sample = match spec.encoding {
        EncodingFlag::PCMSigned | EncodingFlag::PCMFloat => 16,
        _ => 0,
    };

    let header = FrameHeaderV2::new(
        spec.encoding,
        payload_size,
        spec.frame_count,
        sample_rate,
        channels,
        bits_per_sample,
        Endianness::BigEndian,
        None,
        spec.pts,
        None,
    )
    .map_err(|e| anyhow!("invalid FrameHeaderV2 fields: {e}"))?
    .with_packet_flags(packet_flags)
    .map_err(|e| anyhow!("invalid FrameHeaderV2 flags: {e}"))?
    .with_packet_crc32(payload)
    .map_err(|e| anyhow!("failed to compute FrameHeaderV2 CRC-32: {e}"))?;

    let mut out = Vec::with_capacity(header.size() + payload.len());
    header
        .encode(&mut out)
        .map_err(|e| anyhow!("failed to encode FrameHeaderV2: {e}"))?;
    out.extend_from_slice(payload);
    Ok(out)
}

/// Encode one unencrypted `WVA1` packet with default audio header parameters.
pub fn encode_unencrypted_chunk(payload: &[u8]) -> Result<Vec<u8>> {
    encode_wva1_packet(WvaPacketHeaderSpec::default(), payload)
}

/// Encode one `NTE1`-encrypted `WVA1` packet (`FrameHeaderV2::FLAG_ENCRYPTED`,
/// zero wire nonce overhead).
pub fn encode_encrypted_chunk(ciphertext: &[u8]) -> Result<Vec<u8>> {
    encode_wva1_packet(
        WvaPacketHeaderSpec {
            encrypted: true,
            ..WvaPacketHeaderSpec::default()
        },
        ciphertext,
    )
}

/// Parse every `FrameHeaderV2` packet in `bytes[offset..]`, requiring packets
/// to consume `bytes` cleanly to the end.
pub fn parse_chunk_section(
    bytes: &[u8],
    offset: usize,
    expected_encrypted: bool,
) -> Result<Vec<ChunkRanges>> {
    let mut ranges = Vec::new();
    let mut cursor = offset;

    while cursor < bytes.len() {
        let rem = &bytes[cursor..];
        let header_size = FrameHeaderV2::header_size(rem)
            .map_err(|e| anyhow!("WVA1 packet at byte {cursor} has invalid FrameHeaderV2: {e}"))?;
        ensure!(
            rem.len() >= header_size,
            "WVA1 packet at byte {cursor} FrameHeaderV2 is truncated"
        );
        let mut reader = Cursor::new(&rem[..header_size]);
        let header = FrameHeaderV2::decode(&mut reader)
            .map_err(|e| anyhow!("WVA1 packet at byte {cursor} FrameHeaderV2 decode failed: {e}"))?;

        if header.payload_size() == 0 {
            bail!("WVA1 packet at byte {cursor} has zero payload length");
        }
        let crc32 = header
            .packet_crc32_value()
            .ok_or_else(|| anyhow!("WVA1 packet at byte {cursor} is missing mandatory packet CRC32"))?;
        if header.is_encrypted() != expected_encrypted {
            bail!(
                "WVA1 packet at byte {cursor} encrypted flag ({}) mismatches stream header ({expected_encrypted})",
                header.is_encrypted()
            );
        }

        let payload_start = cursor + header_size;
        let payload_len = header.payload_size() as usize;
        let payload_end = payload_start
            .checked_add(payload_len)
            .ok_or_else(|| anyhow!("WVA1 packet at byte {cursor} length overflows"))?;
        if payload_end > bytes.len() {
            bail!("WVA1 packet at byte {cursor} payload is truncated");
        }

        ranges.push(ChunkRanges {
            chunk_start: cursor,
            chunk_end: payload_end,
            crc32,
            pts: header.pts(),
            frame_count: header.frame_count(),
            discontinuity: (header.packet_flags() & FrameHeaderV2::FLAG_DISCONTINUITY) != 0,
            encrypted: header.is_encrypted(),
            header,
            payload_start,
            payload_end,
        });

        cursor = payload_end;
    }

    Ok(ranges)
}

/// Verify a parsed `FrameHeaderV2` packet's IEEE CRC-32 over both its header
/// and payload bytes.
pub fn verify_chunk_crc32(bytes: &[u8], chunk: &ChunkRanges) -> bool {
    let Some(header_slice) = bytes.get(chunk.chunk_start..chunk.payload_start) else {
        return false;
    };
    let Some(payload_slice) = bytes.get(chunk.payload_start..chunk.payload_end) else {
        return false;
    };
    chunk
        .header
        .verify_packet_crc32(header_slice, payload_slice)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_unencrypted_frame_header_v2_packet_uses_twelve_byte_header() {
        let payload = b"hello revolution";
        let encoded = encode_wva1_packet(
            WvaPacketHeaderSpec {
                encoding: EncodingFlag::Opus,
                frame_count: 64_000,
                sample_rate: 48_000,
                channels: 2,
                pts: None,
                discontinuity: false,
                encrypted: false,
            },
            payload,
        )
        .unwrap();
        // 8-byte FrameHeaderV2 base + 4-byte packet_crc32 = 12-byte header!
        assert_eq!(encoded.len(), 12 + payload.len());
    }

    #[test]
    fn packet_order_pts_and_discontinuity_round_trip() {
        let a = encode_wva1_packet(
            WvaPacketHeaderSpec {
                frame_count: 64_000,
                pts: Some(0),
                ..WvaPacketHeaderSpec::default()
            },
            b"first",
        )
        .unwrap();
        let b = encode_wva1_packet(
            WvaPacketHeaderSpec {
                frame_count: 86_400,
                pts: Some(160_000),
                discontinuity: true,
                ..WvaPacketHeaderSpec::default()
            },
            b"second",
        )
        .unwrap();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&a);
        bytes.extend_from_slice(&b);

        let chunks = parse_chunk_section(&bytes, 0, false).unwrap();
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].pts, Some(0));
        assert_eq!(chunks[0].frame_count, 64_000);
        assert!(!chunks[0].discontinuity);
        assert_eq!(&bytes[chunks[0].payload_start..chunks[0].payload_end], b"first");
        assert_eq!(chunks[1].pts, Some(160_000));
        assert_eq!(chunks[1].frame_count, 86_400);
        assert!(chunks[1].discontinuity);
        assert_eq!(&bytes[chunks[1].payload_start..chunks[1].payload_end], b"second");
        assert!(verify_chunk_crc32(&bytes, &chunks[0]));
        assert!(verify_chunk_crc32(&bytes, &chunks[1]));
    }

    #[test]
    fn crc_detects_modified_header_or_payload_and_encrypted_carries_zero_nonce_bytes() {
        let mut bytes = encode_encrypted_chunk(b"opaque nte1 ciphertext").unwrap();
        // 8-byte base + 4-byte CRC-32 = 12 bytes (0 wire nonce bytes!)
        assert_eq!(bytes.len(), 12 + b"opaque nte1 ciphertext".len());
        let chunks = parse_chunk_section(&bytes, 0, true).unwrap();
        assert!(chunks[0].encrypted);
        assert!(verify_chunk_crc32(&bytes, &chunks[0]));

        let payload_start = chunks[0].payload_start;
        bytes[payload_start] ^= 0xff;
        let chunks = parse_chunk_section(&bytes, 0, true).unwrap();
        assert!(!verify_chunk_crc32(&bytes, &chunks[0]));
    }

    #[test]
    fn parser_rejects_truncated_and_empty_packets() {
        assert!(encode_unencrypted_chunk(b"").is_err());
        let mut bytes = encode_unencrypted_chunk(b"original payload").unwrap();
        bytes.truncate(bytes.len() - 2);
        assert!(parse_chunk_section(&bytes, 0, false).is_err());
    }
}
