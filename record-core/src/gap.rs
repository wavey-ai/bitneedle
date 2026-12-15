// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Inter-track silence and audio repair rings: the `WVG1` payload format.
//!
//! In Bitneedle 1.0, silent inter-track gaps can either use zero stream bytes via
//! a `FrameHeaderV2` PTS jump + `FLAG_DISCONTINUITY`, or cut a visible dark
//! inter-track band (`WVG1`) onto the disc. When radial headroom permits,
//! `WVG1` sets [`GAP_FLAG_CAUCHY_FEC`] (`0x01`) and fills the dark gap band
//! with systematic Cauchy `GF(256)` Reed-Solomon parity shards computed over
//! the preceding track's `WVA1` audio packets, allowing the decoder to heal
//! damaged audio revolutions completely.

use crate::fec::{encode_cauchy_erasure_shards, recover_cauchy_erasure_shards};
use anyhow::{bail, ensure, Context, Result};

/// Four-byte payload magic identifying a Bitneedle 1.0 inter-track gap ring.
pub const GAP_MAGIC: &[u8; 4] = b"WVG1";
/// Current `WVG1` payload version.
pub const GAP_VERSION: u8 = 1;

/// Flag indicating that the `WVG1` body carries systematic Cauchy `GF(256)`
/// erasure-repair shards over `first_packet_index..first_packet_index + k_packets`.
pub const GAP_FLAG_CAUCHY_FEC: u8 = 0x01;
const GAP_KNOWN_FLAGS: u8 = GAP_FLAG_CAUCHY_FEC;

/// Byte length of the fixed 28-byte `WVG1` header.
pub const GAP_HEADER_LENGTH: usize = 28;

pub const GAP_BYTES_PER_PIXEL: f64 = 3.0;
pub const MAX_GAP_REVOLUTIONS: f64 = 8.0;
pub const MIN_GAP_REVOLUTIONS: f64 = 0.25;
pub const GAP_QUIET_TONE: u8 = 128;
pub const GAP_QUIET_VARIATION: u8 = 6;
pub const MAX_GAP_SAMPLE_COUNT: u64 = 192_000 * 3_600;

/// Metadata for a Cauchy `GF(256)` audio-repair block embedded in a `WVG1` gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GapCauchyFecMeta {
    pub first_packet_index: u16,
    pub k_packets: u8,
    pub m_shards: u8,
    pub shard_len: u16,
}

/// Parsed `WVG1` header fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GapHeader {
    pub sample_count: u64,
    pub payload_byte_length: u64,
    pub seed: u32,
    pub flags: u8,
    pub cauchy_fec: Option<GapCauchyFecMeta>,
}

#[derive(Debug, Clone, Copy)]
pub struct GapRenderContext {
    pub seconds_per_revolution: f64,
    pub pixels_per_revolution: f64,
}

impl GapRenderContext {
    pub fn for_profile(record_profile: &str) -> Result<Self> {
        let geometry = crate::describe_record_profile(record_profile)?;
        let r_mid = (f64::from(geometry.payload_inner_radius)
            + f64::from(geometry.payload_outer_radius))
            / 2.0;
        Ok(Self {
            seconds_per_revolution: seconds_per_revolution(record_profile)?,
            pixels_per_revolution: 2.0 * std::f64::consts::PI * r_mid,
        })
    }
}

pub fn seconds_per_revolution(record_profile: &str) -> Result<f64> {
    match record_profile {
        "single45" | "ten" => Ok(4.0 / 3.0),
        "lp" => Ok(9.0 / 5.0),
        other => bail!("unknown record profile: {other}"),
    }
}

pub fn gap_sample_count_from_seconds(duration_seconds: f64, sample_rate: u32) -> Result<u64> {
    ensure!(
        duration_seconds.is_finite(),
        "GAP duration must be a finite number of seconds"
    );
    ensure!(
        duration_seconds > 0.0,
        "GAP duration must be greater than zero seconds"
    );
    ensure!(
        sample_rate > 0,
        "record sample rate must be greater than zero"
    );

    let exact = duration_seconds * f64::from(sample_rate);
    let rounded = (exact + 0.5).floor();

    ensure!(
        rounded.is_finite() && rounded >= 1.0,
        "GAP duration rounds to zero samples"
    );
    ensure!(
        rounded <= MAX_GAP_SAMPLE_COUNT as f64,
        "GAP duration exceeds the maximum supported sample count"
    );

    Ok(rounded as u64)
}

pub fn gap_revolutions(duration_seconds: f64, render_context: &GapRenderContext) -> Result<f64> {
    ensure!(
        duration_seconds.is_finite() && duration_seconds > 0.0,
        "GAP duration must be a positive finite number of seconds"
    );
    ensure!(
        render_context.seconds_per_revolution > 0.0,
        "render context has a non-positive revolution duration"
    );

    let revolutions = duration_seconds / render_context.seconds_per_revolution;
    Ok(revolutions.clamp(MIN_GAP_REVOLUTIONS, MAX_GAP_REVOLUTIONS))
}

pub fn gap_payload_byte_length(
    duration_seconds: f64,
    _record_profile: &str,
    render_context: &GapRenderContext,
) -> Result<usize> {
    let revolutions = gap_revolutions(duration_seconds, render_context)?;
    let pixels = (revolutions * render_context.pixels_per_revolution).round();
    let budget = (pixels * GAP_BYTES_PER_PIXEL).round();

    ensure!(
        budget.is_finite() && budget >= 0.0,
        "GAP payload budget is not representable"
    );

    Ok((budget as usize).max(GAP_HEADER_LENGTH))
}

struct XorShift32 {
    state: u32,
}

impl XorShift32 {
    fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9 } else { seed },
        }
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    fn fill_quiet(&mut self, out: &mut [u8]) {
        let span = u32::from(GAP_QUIET_VARIATION) * 2 + 1;
        for byte in out.iter_mut() {
            let delta = (self.next_u32() % span) as i32 - i32::from(GAP_QUIET_VARIATION);
            *byte = (i32::from(GAP_QUIET_TONE) + delta).clamp(0, 255) as u8;
        }
    }
}

pub fn fill_gap_quiet_filler(seed: u32, out: &mut [u8]) {
    XorShift32::new(seed).fill_quiet(out);
}

/// Encodes a `WVG1` inter-track gap carrying systematic Cauchy `GF(256)` parity
/// shards over `source_packets` (`first_packet_index..first_packet_index + k`)
/// when `payload_byte_length` fits at least one parity shard (`<= 65,535 B`).
/// Falls back to a deterministic quiet filler if `source_packets` is empty or
/// no shard fits in `payload_byte_length`.
pub fn encode_cauchy_gap_payload(
    sample_count: u64,
    payload_byte_length: usize,
    seed: u32,
    first_packet_index: u16,
    source_packets: &[&[u8]],
) -> Result<Vec<u8>> {
    ensure!(sample_count > 0, "GAP sample count must be greater than zero");
    ensure!(
        payload_byte_length >= GAP_HEADER_LENGTH,
        "GAP payload byte length must be at least {GAP_HEADER_LENGTH}"
    );

    let max_pkt_len = source_packets.iter().map(|p| p.len()).max().unwrap_or(0);
    let body_budget = payload_byte_length - GAP_HEADER_LENGTH;
    let k = source_packets.len();
    let max_m = if k > 0 && k < 255 && max_pkt_len > 0 && max_pkt_len <= u16::MAX as usize {
        (body_budget / max_pkt_len).min(256 - k).min(u8::MAX as usize)
    } else {
        0
    };

    let mut out = Vec::with_capacity(payload_byte_length);
    out.extend_from_slice(GAP_MAGIC);
    out.push(GAP_VERSION);

    if max_m > 0 && k <= u8::MAX as usize {
        let shard_len = max_pkt_len;
        let m = max_m;
        let padded_sources: Vec<Vec<u8>> = source_packets
            .iter()
            .map(|pkt| {
                let mut v = vec![0u8; shard_len];
                v[..pkt.len()].copy_from_slice(pkt);
                v
            })
            .collect();
        let refs: Vec<&[u8]> = padded_sources.iter().map(Vec::as_slice).collect();
        let parity_shards = encode_cauchy_erasure_shards(&refs, shard_len, m)?;

        out.push(GAP_FLAG_CAUCHY_FEC);
        out.extend_from_slice(&first_packet_index.to_be_bytes());
        out.extend_from_slice(&sample_count.to_be_bytes());
        out.extend_from_slice(&(payload_byte_length as u64).to_be_bytes());
        let meta_seed_bytes = [
            k as u8,
            m as u8,
            ((shard_len >> 8) & 0xFF) as u8,
            (shard_len & 0xFF) as u8,
        ];
        out.extend_from_slice(&meta_seed_bytes);
        for shard in &parity_shards {
            out.extend_from_slice(shard);
        }
        if out.len() < payload_byte_length {
            let tail_start = out.len();
            out.resize(payload_byte_length, 0);
            fill_gap_quiet_filler(u32::from_be_bytes(meta_seed_bytes), &mut out[tail_start..]);
        }
    } else {
        out.push(0);
        out.extend_from_slice(&[0u8, 0u8]);
        out.extend_from_slice(&sample_count.to_be_bytes());
        out.extend_from_slice(&(payload_byte_length as u64).to_be_bytes());
        out.extend_from_slice(&seed.to_be_bytes());
        out.resize(payload_byte_length, 0);
        fill_gap_quiet_filler(seed, &mut out[GAP_HEADER_LENGTH..]);
    }

    Ok(out)
}

/// Recovers erased packets (`None` entries in `track_packets`, paired with their
/// declared lengths in `declared_lengths`) using a `WVG1` Cauchy FEC gap payload.
/// Returns the number of healed audio packets.
pub fn recover_packets_from_cauchy_gap(
    gap_bytes: &[u8],
    track_packets: &mut [Option<Vec<u8>>],
    declared_lengths: &[usize],
) -> Result<usize> {
    let header = validate_gap_payload(gap_bytes)?;
    let Some(fec) = header.cauchy_fec else {
        return Ok(0);
    };
    let k = usize::from(fec.k_packets);
    let m = usize::from(fec.m_shards);
    let shard_len = usize::from(fec.shard_len);
    ensure!(
        track_packets.len() == k && declared_lengths.len() == k,
        "track packet slice length {} != Cauchy k ({k})",
        track_packets.len()
    );

    let mut shards: Vec<Option<Vec<u8>>> = Vec::with_capacity(k + m);
    for i in 0..k {
        ensure!(
            declared_lengths[i] <= shard_len,
            "declared packet {i} length {} exceeds Cauchy shard_len {shard_len}",
            declared_lengths[i]
        );
        if let Some(pkt) = &track_packets[i] {
            let mut padded = vec![0u8; shard_len];
            let copy_len = pkt.len().min(shard_len);
            padded[..copy_len].copy_from_slice(&pkt[..copy_len]);
            shards.push(Some(padded));
        } else {
            shards.push(None);
        }
    }

    for r in 0..m {
        let start = GAP_HEADER_LENGTH + r * shard_len;
        let end = start + shard_len;
        shards.push(Some(gap_bytes[start..end].to_vec()));
    }

    let healed = recover_cauchy_erasure_shards(&mut shards, k, shard_len)?;
    if healed > 0 {
        for i in 0..k {
            if track_packets[i].is_none() {
                if let Some(mut padded) = shards[i].take() {
                    padded.truncate(declared_lengths[i]);
                    track_packets[i] = Some(padded);
                }
            }
        }
    }
    Ok(healed)
}

pub fn decode_gap_header(bytes: &[u8]) -> Result<GapHeader> {
    ensure!(
        bytes.len() >= GAP_HEADER_LENGTH,
        "GAP payload is shorter than the WVG1 header"
    );
    ensure!(&bytes[0..4] == GAP_MAGIC, "GAP payload magic is invalid");

    let version = bytes[4];
    ensure!(
        version == GAP_VERSION,
        "unsupported GAP payload version {version}"
    );

    let flags = bytes[5];
    ensure!(
        flags & !GAP_KNOWN_FLAGS == 0,
        "GAP payload flags has unsupported bits set: {flags:#04x}"
    );

    let sample_count = u64::from_be_bytes(bytes[8..16].try_into().expect("length checked"));
    ensure!(
        sample_count > 0,
        "GAP sample count must be greater than zero"
    );

    let payload_byte_length = u64::from_be_bytes(bytes[16..24].try_into().expect("length checked"));
    let seed = u32::from_be_bytes(bytes[24..28].try_into().expect("length checked"));

    let cauchy_fec = if flags & GAP_FLAG_CAUCHY_FEC != 0 {
        let first_packet_index = u16::from_be_bytes([bytes[6], bytes[7]]);
        let k_packets = bytes[24];
        let m_shards = bytes[25];
        let shard_len = u16::from_be_bytes([bytes[26], bytes[27]]);
        ensure!(
            k_packets > 0 && m_shards > 0 && shard_len > 0,
            "WVG1 Cauchy FEC metadata fields must be non-zero"
        );
        ensure!(
            usize::from(k_packets) + usize::from(m_shards) <= 256,
            "WVG1 Cauchy FEC shard total exceeds 256"
        );
        let parity_bytes = (usize::from(m_shards))
            .checked_mul(usize::from(shard_len))
            .context("WVG1 Cauchy parity byte overflow")?;
        ensure!(
            (GAP_HEADER_LENGTH + parity_bytes) as u64 <= payload_byte_length,
            "WVG1 Cauchy parity exceeds declared payload_byte_length"
        );
        Some(GapCauchyFecMeta {
            first_packet_index,
            k_packets,
            m_shards,
            shard_len,
        })
    } else {
        ensure!(
            bytes[6] == 0 && bytes[7] == 0,
            "GAP payload reserved bytes must be zero"
        );
        None
    };

    Ok(GapHeader {
        sample_count,
        payload_byte_length,
        seed,
        flags,
        cauchy_fec,
    })
}

pub fn validate_gap_payload(bytes: &[u8]) -> Result<GapHeader> {
    let header = decode_gap_header(bytes)?;

    ensure!(
        header.payload_byte_length == bytes.len() as u64,
        "GAP declared payload length {} does not match entry length {}",
        header.payload_byte_length,
        bytes.len()
    );

    let filler_start = if let Some(fec) = header.cauchy_fec {
        GAP_HEADER_LENGTH + usize::from(fec.m_shards) * usize::from(fec.shard_len)
    } else {
        GAP_HEADER_LENGTH
    };

    if filler_start < bytes.len() {
        let mut generator = XorShift32::new(header.seed);
        let mut expected = vec![0u8; bytes.len() - filler_start];
        generator.fill_quiet(&mut expected);
        ensure!(
            &bytes[filler_start..] == expected.as_slice(),
            "GAP deterministic filler does not match the declared seed"
        );
    }

    Ok(header)
}

pub fn gap_sample_count(bytes: &[u8]) -> Result<u64> {
    Ok(decode_gap_header(bytes)
        .context("invalid GAP payload")?
        .sample_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_encode_gap_payload(
        sample_count: u64,
        payload_byte_length: usize,
        seed: u32,
    ) -> Vec<u8> {
        encode_cauchy_gap_payload(sample_count, payload_byte_length, seed, 0, &[]).unwrap()
    }

    #[test]
    fn encode_decode_quiet_wvg1_round_trip() {
        let payload = test_encode_gap_payload(96_000, 3_000, 0xABCD_1234);
        assert_eq!(payload.len(), 3_000);
        assert_eq!(&payload[0..4], b"WVG1");

        let header = validate_gap_payload(&payload).unwrap();
        assert_eq!(header.sample_count, 96_000);
        assert_eq!(header.payload_byte_length, 3_000);
        assert_eq!(header.seed, 0xABCD_1234);
        assert!(header.cauchy_fec.is_none());
    }

    #[test]
    fn cauchy_wvg1_gap_ring_heals_multiple_destroyed_audio_packets() {
        let p0: Vec<u8> = (0..600).map(|i| ((i * 37 + 11) & 0xFF) as u8).collect();
        let p1: Vec<u8> = (0..580).map(|i| ((i * 91 + 5) & 0xFF) as u8).collect();
        let p2: Vec<u8> = (0..620).map(|i| ((i * 53 + 29) & 0xFF) as u8).collect();
        let p3: Vec<u8> = (0..610).map(|i| ((i * 17 + 71) & 0xFF) as u8).collect();

        // 28 B header + 2 * 620 B = 1,268 B needed for 2 parity shards; allocate 1,500 B gap ring.
        let gap_bytes = encode_cauchy_gap_payload(
            96_000,
            1_500,
            42,
            0,
            &[p0.as_slice(), p1.as_slice(), p2.as_slice(), p3.as_slice()],
        )
        .unwrap();
        let header = validate_gap_payload(&gap_bytes).unwrap();
        let fec = header.cauchy_fec.unwrap();
        assert_eq!(fec.k_packets, 4);
        assert_eq!(fec.m_shards, 2);
        assert_eq!(fec.shard_len, 620);

        // Destroy p1 and p3 completely!
        let mut received = vec![Some(p0.clone()), None, Some(p2.clone()), None];
        let lengths = [600, 580, 620, 610];
        let healed =
            recover_packets_from_cauchy_gap(&gap_bytes, &mut received, &lengths).unwrap();
        assert_eq!(healed, 2);
        assert_eq!(received[1].as_deref(), Some(p1.as_slice()));
        assert_eq!(received[3].as_deref(), Some(p3.as_slice()));
    }
}
