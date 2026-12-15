// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

#![doc = include_str!("../README.md")]

//! Canonical Bitneedle 1.0 `WVA1` (`FrameHeaderV2` + `NTE1`) record-stream creation
//! and `WVR1` descriptor authoring.

use anyhow::{bail, Context, Result};
pub use record_core::{
    chunk_encryption_aad, crc32_ieee, encrypt_chunk_payload_chacha20poly1305, nte1_packet_aad,
    nte1_packet_nonce, Nte1StreamHeader,
};
use record_core::chunk::{encode_wva1_packet, WvaPacketHeaderSpec};
use record_core::{
    encode_record_stream_metadata, validate_payload_descriptor, PayloadDescriptor,
    PayloadEntryDescriptor, RecordStreamMetadata, TrackDescriptor, TrackGapDescriptor,
    CHUNK_ENCRYPTION_KEY_LENGTH, CHUNK_ENCRYPTION_NONCE_LENGTH, CHUNK_ENCRYPTION_TAG_LENGTH,
    MAX_CHUNKS, PAYLOAD_CONTAINER_ECDC, PAYLOAD_CONTAINER_GAP, RECORD_STREAM_MAGIC,
    RECORD_STREAM_METADATA_VERSION,
};

pub mod descriptor;
pub mod gap;

const DEFAULT_EXTENSION_PAYLOAD_CHUNK_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecordStreamInput {
    pub payload_descriptors: Vec<PayloadDescriptorInput>,
    pub tracks: Vec<TrackInput>,
    pub track_gaps: Vec<TrackGapInput>,
    pub nte1: Option<Nte1StreamHeader>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PayloadDescriptorInput {
    pub container: String,
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
    pub block_samples: Option<u32>,
    pub output_offset_samples: Option<u32>,
    pub output_samples: Option<u32>,
    pub codec_metadata: Option<Vec<u8>>,
}

impl PayloadDescriptorInput {
    pub fn from_container(container: impl Into<String>) -> Self {
        Self {
            container: container.into(),
            ..Self::default()
        }
    }

    pub fn ecdc(
        sample_rate: u32,
        channels: u8,
        codec_metadata: &record_core::ecdc::EcdcCodecMetadata,
    ) -> Result<Self> {
        Ok(Self::from(record_core::ecdc::ecdc_payload_descriptor(
            sample_rate,
            channels,
            codec_metadata,
        )?))
    }

    fn to_descriptor(&self) -> PayloadDescriptor {
        let container = self.container.trim().to_owned();
        let codec = self.codec.as_ref().map(|c| c.trim().to_owned()).or_else(|| {
            if matches!(
                container.to_ascii_uppercase().as_str(),
                "OPUS" | "OPUS-CUSTOM" | "FLAC" | "ECDC" | "GAP"
            ) {
                Some(container.to_ascii_uppercase())
            } else {
                None
            }
        });
        PayloadDescriptor {
            container,
            codec,
            sample_rate: self.sample_rate,
            channels: self.channels,
            block_samples: self.block_samples,
            output_offset_samples: self.output_offset_samples,
            output_samples: self.output_samples,
            codec_metadata: self.codec_metadata.clone(),
        }
    }
}

impl From<PayloadDescriptor> for PayloadDescriptorInput {
    fn from(descriptor: PayloadDescriptor) -> Self {
        Self {
            container: descriptor.container,
            codec: descriptor.codec,
            sample_rate: descriptor.sample_rate,
            channels: descriptor.channels,
            block_samples: descriptor.block_samples,
            output_offset_samples: descriptor.output_offset_samples,
            output_samples: descriptor.output_samples,
            codec_metadata: descriptor.codec_metadata,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInput {
    pub title: String,
    pub first_revolution_index: Option<usize>,
    pub revolution_count: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackGapInput {
    pub first_revolution_index: usize,
    pub revolution_count: usize,
    pub after_track_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadEntryInput {
    pub payload_descriptor_index: u8,
    pub bytes: Vec<u8>,
}

impl PayloadEntryInput {
    pub fn new(payload_descriptor_index: u8, bytes: Vec<u8>) -> Self {
        Self {
            payload_descriptor_index,
            bytes,
        }
    }

    pub fn container_default(payload_descriptor_index: u8, bytes: Vec<u8>) -> Self {
        Self::new(payload_descriptor_index, bytes)
    }

    pub fn already_chunked(payload_descriptor_index: u8, bytes: Vec<u8>) -> Self {
        Self::new(payload_descriptor_index, bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedRecordStream {
    pub metadata: RecordStreamMetadata,
    pub metadata_bytes: Vec<u8>,
    pub payloads: Vec<Vec<u8>>,
    pub payload_descriptor_indexes: Vec<u8>,
    pub inspection: RecordStreamInspection,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordStreamInspection {
    pub format: &'static str,
    pub version: u8,
    pub encrypted: bool,
    pub metadata_byte_length: usize,
    pub payload_byte_length: usize,
    pub payload_entry_count: usize,
    pub chunk_count: usize,
    pub payload_descriptors: Vec<PayloadDescriptorInspection>,
    pub payload_entries: Vec<PayloadEntryInspection>,
    pub tracks: Vec<TrackInspection>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayloadDescriptorInspection {
    pub index: usize,
    pub container: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_samples: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_offset_samples: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_samples: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec_metadata_byte_length: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayloadEntryInspection {
    pub index: usize,
    pub byte_offset: usize,
    pub byte_length: usize,
    pub payload_descriptor_index: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackInspection {
    pub number: usize,
    pub title: String,
    pub first_revolution_index: usize,
    pub revolution_count: usize,
}

fn normalized_required_text(value: &str, label: &str) -> Result<String> {
    let normalized = value.trim();
    if normalized.is_empty() {
        bail!("{label} must not be empty");
    }
    if normalized.chars().any(char::is_control) {
        bail!("{label} must not contain control characters");
    }
    Ok(normalized.to_owned())
}

fn payload_total(entries: &[PayloadEntryInput]) -> Result<usize> {
    entries.iter().try_fold(0usize, |total, entry| {
        total
            .checked_add(entry.bytes.len())
            .context("payload byte length overflow")
    })
}

fn build_stream_metadata(
    input: &RecordStreamInput,
    entries: &[PayloadEntryInput],
    encrypted: bool,
) -> Result<RecordStreamMetadata> {
    if input.payload_descriptors.is_empty() {
        bail!("record stream must contain at least one payload descriptor");
    }
    if input.payload_descriptors.len() > u8::MAX as usize {
        bail!("payload descriptor count exceeds u8 index range");
    }
    if entries.is_empty() {
        bail!("record stream must contain at least one payload entry");
    }
    if input.tracks.is_empty() {
        bail!("record stream must contain at least one track");
    }

    let mut payload_descriptors = Vec::with_capacity(input.payload_descriptors.len());
    for (index, descriptor) in input.payload_descriptors.iter().enumerate() {
        normalized_required_text(
            &descriptor.container,
            &format!("payload descriptor {index} container"),
        )?;
        let d = descriptor.to_descriptor();
        validate_payload_descriptor(&d)
            .with_context(|| format!("payload descriptor {index} is invalid"))?;
        payload_descriptors.push(d);
    }

    let mut payload_entries = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        if entry.bytes.is_empty() {
            bail!("payload entry {index} is empty");
        }
        if entry.payload_descriptor_index as usize >= payload_descriptors.len() {
            bail!(
                "payload entry {index} descriptor index {} is out of range for {} descriptors",
                entry.payload_descriptor_index,
                payload_descriptors.len()
            );
        }
        payload_entries.push(PayloadEntryDescriptor {
            byte_length: entry.bytes.len(),
            payload_descriptor_index: entry.payload_descriptor_index,
        });
    }

    let mut tracks = Vec::with_capacity(input.tracks.len());
    let mut track_ranges = Vec::with_capacity(input.tracks.len());
    for (index, track) in input.tracks.iter().enumerate() {
        let title = normalized_required_text(&track.title, &format!("track {index} title"))?;
        let first = track.first_revolution_index.unwrap_or(index);
        let count = track.revolution_count.unwrap_or(1);
        if count == 0 {
            bail!("track {index} revolution count must be greater than zero");
        }
        let end = first
            .checked_add(count)
            .context("track revolution range overflows")?;
        if end > entries.len() {
            bail!(
                "track {index} revolution range [{first}, {end}) is out of range for {} entries",
                entries.len()
            );
        }
        tracks.push(TrackDescriptor {
            title: title.clone(),
            first_revolution_index: first,
            revolution_count: count,
        });
        track_ranges.push(record_core::tracks::TrackRange {
            title,
            first_revolution_index: first as u64,
            revolution_count: count as u64,
        });
    }

    let mut track_gaps = Vec::with_capacity(input.track_gaps.len());
    let mut gap_ranges = Vec::with_capacity(input.track_gaps.len());
    for (index, gap) in input.track_gaps.iter().enumerate() {
        if gap.revolution_count == 0 {
            bail!("track gap {index} revolution count must be greater than zero");
        }
        if gap.after_track_index >= tracks.len() {
            bail!(
                "track gap {index} after_track_index {} is out of range for {} tracks",
                gap.after_track_index,
                tracks.len()
            );
        }
        let end = gap
            .first_revolution_index
            .checked_add(gap.revolution_count)
            .context("track gap revolution range overflows")?;
        if end > entries.len() {
            bail!(
                "track gap {index} revolution range [{}, {end}) is out of range for {} entries",
                gap.first_revolution_index,
                entries.len()
            );
        }
        track_gaps.push(TrackGapDescriptor {
            first_revolution_index: u32::try_from(gap.first_revolution_index)?,
            revolution_count: u32::try_from(gap.revolution_count)?,
            after_track_index: u32::try_from(gap.after_track_index)?,
        });
        gap_ranges.push(record_core::tracks::TrackGapRange {
            first_revolution_index: gap.first_revolution_index as u64,
            revolution_count: gap.revolution_count as u64,
            after_track_index: gap.after_track_index,
        });
    }

    let is_playable_revolution = vec![true; entries.len()];
    record_core::tracks::validate_track_ranges(
        &track_ranges,
        &gap_ranges,
        &is_playable_revolution,
    )?;

    Ok(RecordStreamMetadata {
        version: RECORD_STREAM_METADATA_VERSION,
        encrypted,
        nte1: encrypted.then(|| input.nte1.unwrap_or_default()),
        payload_descriptors,
        payload_entries,
        tracks,
        track_gaps,
    })
}

fn build_inspection(
    metadata: &RecordStreamMetadata,
    entries: &[PayloadEntryInput],
    payloads: &[Vec<u8>],
    metadata_byte_length: usize,
) -> Result<RecordStreamInspection> {
    let mut byte_offset = 0usize;
    let mut payload_entries = Vec::with_capacity(entries.len());

    for (index, entry) in entries.iter().enumerate() {
        payload_entries.push(PayloadEntryInspection {
            index,
            byte_offset,
            byte_length: entry.bytes.len(),
            payload_descriptor_index: entry.payload_descriptor_index,
        });
        byte_offset = byte_offset
            .checked_add(entry.bytes.len())
            .context("payload entry byte offset overflow")?;
    }

    Ok(RecordStreamInspection {
        format: "wavey-record-audio-v1",
        version: metadata.version,
        encrypted: metadata.encrypted,
        metadata_byte_length,
        payload_byte_length: payload_total(entries)?,
        payload_entry_count: entries.len(),
        chunk_count: payloads.len(),
        payload_descriptors: metadata
            .payload_descriptors
            .iter()
            .enumerate()
            .map(|(index, descriptor)| PayloadDescriptorInspection {
                index,
                container: descriptor.container.clone(),
                codec: descriptor.codec.clone(),
                sample_rate: descriptor.sample_rate,
                channels: descriptor.channels,
                block_samples: descriptor.block_samples,
                output_offset_samples: descriptor.output_offset_samples,
                output_samples: descriptor.output_samples,
                codec_metadata_byte_length: descriptor.codec_metadata.as_ref().map(Vec::len),
            })
            .collect(),
        payload_entries,
        tracks: metadata
            .tracks
            .iter()
            .enumerate()
            .map(|(index, track)| TrackInspection {
                number: index + 1,
                title: track.title.clone(),
                first_revolution_index: track.first_revolution_index,
                revolution_count: track.revolution_count,
            })
            .collect(),
    })
}

pub fn plan_record_stream(
    input: &RecordStreamInput,
    entries: &[PayloadEntryInput],
) -> Result<PlannedRecordStream> {
    plan_record_stream_internal(input, entries, false)
}

pub fn plan_encrypted_record_stream(
    input: &RecordStreamInput,
    entries: &[PayloadEntryInput],
) -> Result<PlannedRecordStream> {
    plan_record_stream_internal(input, entries, true)
}

fn plan_record_stream_internal(
    input: &RecordStreamInput,
    entries: &[PayloadEntryInput],
    encrypted: bool,
) -> Result<PlannedRecordStream> {
    let metadata = build_stream_metadata(input, entries, encrypted)?;
    let metadata_bytes = encode_record_stream_metadata(&metadata)?;
    let mut payloads = Vec::new();
    let mut payload_descriptor_indexes = Vec::new();

    for entry in entries {
        let descriptor = &metadata.payload_descriptors[entry.payload_descriptor_index as usize];
        let chunks = payload_chunks_for_container(&descriptor.container, &entry.bytes)?;
        for chunk in chunks {
            payloads.push(chunk);
            payload_descriptor_indexes.push(entry.payload_descriptor_index);
        }
    }

    if payloads.len() > MAX_CHUNKS {
        bail!("packet count exceeds u16 range");
    }

    let inspection = build_inspection(&metadata, entries, &payloads, metadata_bytes.len())?;

    Ok(PlannedRecordStream {
        metadata,
        metadata_bytes,
        payloads,
        payload_descriptor_indexes,
        inspection,
    })
}

fn frame_header_v2_overhead(payload_len: usize, frame_count: u32, with_pts: bool) -> usize {
    let extended =
        payload_len > (record_core::chunk::FrameHeaderV2::SHORT_SIZE_MAX as usize)
            || frame_count > record_core::chunk::FrameHeaderV2::SHORT_SIZE_MAX;
    8 + if extended { 8 } else { 0 } + if with_pts { 8 } else { 0 } + 4
}

pub fn signed_chunk_section_byte_length(payloads: &[Vec<u8>]) -> Result<usize> {
    payloads.iter().try_fold(0usize, |total, payload| {
        let hdr = frame_header_v2_overhead(payload.len(), 0, false);
        total
            .checked_add(hdr)
            .and_then(|v| v.checked_add(payload.len()))
            .context("signed WVA1 packet section length overflow")
    })
}

pub fn encrypted_chunk_section_byte_length(payloads: &[Vec<u8>]) -> Result<usize> {
    payloads.iter().try_fold(0usize, |total, payload| {
        let ct_len = payload.len() + CHUNK_ENCRYPTION_TAG_LENGTH;
        let hdr = frame_header_v2_overhead(ct_len, 0, false);
        total
            .checked_add(hdr)
            .and_then(|v| v.checked_add(ct_len))
            .context("encrypted WVA1 packet section length overflow")
    })
}

pub fn encode_record_stream(
    input: &RecordStreamInput,
    entries: &[PayloadEntryInput],
) -> Result<Vec<u8>> {
    let plan = plan_record_stream(input, entries)?;
    encode_signed_plan(&plan)
}

/// Encodes an `NTE1`-encrypted `WVA1` stream using deterministic 96-bit nonces
/// (`[0, 0, ep_hi, ep_lo, seq_be64...]`), requiring zero wire nonce overhead.
pub fn encode_nte1_encrypted_record_stream(
    input: &RecordStreamInput,
    entries: &[PayloadEntryInput],
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
) -> Result<Vec<u8>> {
    let plan = plan_encrypted_record_stream(input, entries)?;
    encode_nte1_encrypted_plan(&plan, key)
}

/// Compatibility wrapper around [`encode_nte1_encrypted_record_stream`] (validates
/// caller-supplied `nonces` slice length and uniqueness before emitting deterministic
/// zero-overhead `NTE1` packets).
pub fn encode_encrypted_record_stream(
    input: &RecordStreamInput,
    entries: &[PayloadEntryInput],
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
    nonces: &[[u8; CHUNK_ENCRYPTION_NONCE_LENGTH]],
) -> Result<Vec<u8>> {
    let plan = plan_encrypted_record_stream(input, entries)?;
    encode_encrypted_plan(&plan, key, nonces)
}

fn packet_spec_for_chunk(
    plan: &PlannedRecordStream,
    position: usize,
    payload: &[u8],
    encrypted: bool,
) -> WvaPacketHeaderSpec {
    let desc_idx = plan.payload_descriptor_indexes[position] as usize;
    let desc = &plan.metadata.payload_descriptors[desc_idx];
    let frame_count = if !encrypted && desc.container.eq_ignore_ascii_case(PAYLOAD_CONTAINER_GAP) {
        record_core::gap::decode_gap_header(payload)
            .ok()
            .and_then(|g| u32::try_from(g.sample_count).ok())
            .unwrap_or(0)
    } else {
        desc.output_samples.unwrap_or(0)
    };
    WvaPacketHeaderSpec {
        encoding: desc.frame_header_encoding(),
        frame_count,
        sample_rate: desc.sample_rate.unwrap_or(48_000),
        channels: desc.channels.unwrap_or(2),
        pts: None,
        discontinuity: false,
        encrypted,
    }
}

pub fn encode_signed_plan(plan: &PlannedRecordStream) -> Result<Vec<u8>> {
    validate_plan(plan)?;
    if plan.inspection.encrypted {
        bail!("cannot encode an encrypted WVA1 plan with encode_signed_plan");
    }

    let metadata_len = u32::try_from(plan.metadata_bytes.len()).context("metadata exceeds u32")?;
    let mut out = Vec::new();
    out.extend_from_slice(RECORD_STREAM_MAGIC);
    out.extend_from_slice(&metadata_len.to_be_bytes());
    out.extend_from_slice(&plan.metadata_bytes);

    for (pos, payload) in plan.payloads.iter().enumerate() {
        let spec = packet_spec_for_chunk(plan, pos, payload, false);
        out.extend_from_slice(&encode_wva1_packet(spec, payload)?);
    }

    Ok(out)
}

pub fn encode_nte1_encrypted_plan(
    plan: &PlannedRecordStream,
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
) -> Result<Vec<u8>> {
    validate_plan(plan)?;
    if !plan.inspection.encrypted {
        bail!("record stream plan is not marked encrypted");
    }

    let nte1 = plan.metadata.nte1.unwrap_or_default();
    let metadata_len = u32::try_from(plan.metadata_bytes.len()).context("metadata exceeds u32")?;
    let mut out = Vec::new();
    out.extend_from_slice(RECORD_STREAM_MAGIC);
    out.extend_from_slice(&metadata_len.to_be_bytes());
    out.extend_from_slice(&plan.metadata_bytes);

    for (seq, payload) in plan.payloads.iter().enumerate() {
        let nonce = nte1_packet_nonce(nte1.key_epoch, seq as u64);
        let aad = nte1_packet_aad(&nte1, seq as u64, &plan.metadata_bytes)?;
        let ciphertext = encrypt_chunk_payload_chacha20poly1305(key, &nonce, &aad, payload)?;
        let spec = packet_spec_for_chunk(plan, seq, payload, true);
        out.extend_from_slice(&encode_wva1_packet(spec, &ciphertext)?);
    }

    Ok(out)
}

pub fn encode_encrypted_plan(
    plan: &PlannedRecordStream,
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
    nonces: &[[u8; CHUNK_ENCRYPTION_NONCE_LENGTH]],
) -> Result<Vec<u8>> {
    if nonces.len() != plan.payloads.len() {
        bail!("nonce count must match payload packet count");
    }
    let mut seen_nonces = std::collections::HashSet::with_capacity(nonces.len());
    for (index, nonce) in nonces.iter().enumerate() {
        if !seen_nonces.insert(*nonce) {
            bail!("duplicate encryption nonce at packet {index}");
        }
    }
    encode_nte1_encrypted_plan(plan, key)
}

fn validate_plan(plan: &PlannedRecordStream) -> Result<()> {
    if plan.payloads.is_empty() {
        bail!("record stream plan contains no packets");
    }
    if plan.payloads.len() > MAX_CHUNKS {
        bail!("packet count exceeds u16 range");
    }
    if plan.payload_descriptor_indexes.len() != plan.payloads.len() {
        bail!("descriptor index count does not match packet count");
    }
    Ok(())
}

pub fn payload_chunks_for_container(
    payload_container: &str,
    payload: &[u8],
) -> Result<Vec<Vec<u8>>> {
    if payload_container.eq_ignore_ascii_case(PAYLOAD_CONTAINER_ECDC)
        || payload_container.eq_ignore_ascii_case(PAYLOAD_CONTAINER_GAP)
    {
        return Ok(vec![payload.to_vec()]);
    }
    Ok(payload
        .chunks(DEFAULT_EXTENSION_PAYLOAD_CHUNK_SIZE)
        .map(ToOwned::to_owned)
        .collect())
}

pub fn ecdc_frame_aligned_payload_chunks(ecdc: &[u8]) -> Result<Vec<Vec<u8>>> {
    if ecdc.is_empty() {
        bail!("ECDC payload is empty");
    }
    Ok(vec![ecdc.to_vec()])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ecdc_meta() -> record_core::ecdc::EcdcCodecMetadata {
        record_core::ecdc::EcdcCodecMetadata {
            model: "encodec_48khz".to_owned(),
            num_codebooks: 8,
            lm: true,
            fp_scale: 8192,
            min_range: 2,
            bitstream_version: 2,
            lm_frame_length: 203,
        }
    }

    #[test]
    fn encodes_and_parses_wva1_signed_and_nte1_encrypted_streams() {
        let input = RecordStreamInput {
            payload_descriptors: vec![PayloadDescriptorInput::ecdc(48_000, 2, &ecdc_meta()).unwrap()],
            tracks: vec![TrackInput {
                title: "Side A".to_owned(),
                first_revolution_index: Some(0),
                revolution_count: Some(2),
            }],
            track_gaps: vec![],
            nte1: Some(Nte1StreamHeader {
                suite: record_core::NTE1_SUITE_CHACHA20_POLY1305,
                key_epoch: 3,
                stream_id: [0x55; 16],
            }),
        };
        let entries = vec![
            PayloadEntryInput::new(0, b"rev-0-ecdc".to_vec()),
            PayloadEntryInput::new(0, b"rev-1-ecdc".to_vec()),
        ];

        let signed = encode_record_stream(&input, &entries).unwrap();
        assert_eq!(&signed[0..4], b"WVA1");
        let parsed = record_core::parse_record_stream(&signed).unwrap();
        assert_eq!(parsed.chunks.len(), 2);
        assert_eq!(parsed.chunks[0].frame_count, 64_000);

        let key = [0x99u8; 32];
        let encrypted = encode_nte1_encrypted_record_stream(&input, &entries, &key).unwrap();
        assert_eq!(&encrypted[0..4], b"WVA1");
        let enc_parsed = record_core::parse_record_stream(&encrypted).unwrap();
        let decrypted =
            record_core::decrypt_record_stream_payloads_chacha20poly1305(&enc_parsed, &key)
                .unwrap();
        assert_eq!(decrypted, vec![b"rev-0-ecdc".to_vec(), b"rev-1-ecdc".to_vec()]);
    }
}
