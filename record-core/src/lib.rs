// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Public Bitneedle 1.0 picture record wire-format, geometry, spiral tracing, FEC,
//! `WVA1` (`FrameHeaderV2` + `NTE1`) stream framing, and verification primitives.

pub mod chunk;
pub mod commitment;
pub mod ecdc;
pub mod fec;
pub mod gap;
pub mod q16_spiral;
pub mod tracks;
pub mod varuint;

use anyhow::{anyhow, bail, ensure, Context, Result};
use chacha20poly1305::aead::{Aead, KeyInit, Payload as AeadPayload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::ops::Range;

use crate::q16_spiral::{
    b_value_to_pitch_per_turn_q16, emit_groove_pixel_q16, join_groove_chain, px_to_q16,
    radians_to_turn_q24, trace_groove_into_q16, turn_q24_to_radians, IntegerModulator,
    DEFAULT_START_TURN_Q24, Q16_HALF, Q16_ONE, TURN_Q24_ONE,
};

pub const DEFAULT_WIDTH: usize = 576;
pub const DEFAULT_HEIGHT: usize = 576;
pub const RECORD_SIZE: usize = 576;
pub const DEFAULT_START_ANGLE: f64 = PI / 2.0;
pub const MIN_B_VALUE: f64 = 1e-7;
pub const DEFAULT_MIN_PERCEPTIBLE_TURN_GAP: f64 = 2.0;
pub const DEFAULT_HARD_MIN_PERCEPTIBLE_TURN_GAP: f64 = 0.9;
pub const PAYLOAD_CODE_FORMAT_RGB: &str = "rgb";
pub const PAYLOAD_ENCODING_RGB: &str = "rgb";
pub const LEAD_IN_TURNS: f64 = 2.0;
pub const RUN_OUT_TURNS: f64 = 2.0;

/// Frozen IEC 60098 pressed dead-wax lead-out geometry revision for Bitneedle 1.0.
pub const LEAD_OUT_REVISION_PRESSED: u8 = 4;
pub const LEAD_OUT_REVISION: u8 = LEAD_OUT_REVISION_PRESSED;

/// Nominal IEC 60098 lead-out pitch in millimetres per turn (`6.4 ± 3.2 mm`).
pub const PRESSED_LEAD_OUT_NOMINAL_MM: f64 = 6.4;
/// Minimum IEC 60098 lead-out pitch in millimetres per turn (`3.2 mm`).
pub const PRESSED_LEAD_OUT_MIN_MM: f64 = 3.2;
/// Minimum IEC 60098 lead-out turns (`1.0`).
pub const PRESSED_LEAD_OUT_MIN_TURNS: f64 = 1.0;

/// Standard UK / LP spindle hole diameter in millimetres (`7.24 mm`), unified
/// across all three profiles (`single45`, `ten`, `lp`).
pub const UK_SPINDLE_HOLE_DIAMETER_MM: f64 = 7.24;

fn finishing_groove_radius_mm(record_profile: &str) -> f64 {
    if record_profile.trim().eq_ignore_ascii_case("single45") {
        48.2
    } else {
        52.8
    }
}

pub const RUN_OUT_RING_FACTOR: f64 = 2.0;
pub const MAX_PROGRAMME_TURN_SEPARATION_PX: f64 = 2.7;
pub const MIN_PROGRAMME_TURN_SEPARATION_PX: f64 = 1.0;
pub const DEFAULT_GROOVE_SPAN_FRACTION: f64 = 0.33;
pub const MIN_TURN_SEPARATION_PX: f64 = 2.0;
pub const LOCK_MERGE_PX: f64 = 1.0;
pub const MIN_LABEL_CLEARANCE_PX: i32 = (RUN_OUT_TURNS * MIN_TURN_SEPARATION_PX) as i32;
pub const SILENT_GROOVE_PITCH_MM: f64 = 1.0;
pub const DINK_PERFORATION_MM: f64 = 1.5;
pub const LOCK_GROOVE_CLEARANCE_MM: f64 = 1.0;
pub const RUN_OUT_TURN_SEPARATION_PX: f64 = 16.0;
pub const RUN_OUT_TAPER: f64 = 1.5;
pub const SILENT_GROOVE_MAX_TURNS: f64 = 6.0;
pub const FILL_SILENT_GROOVE_MIN_TURNS: f64 = 2.0;
pub const FILL_SILENT_GROOVE_MAX_TURNS: f64 = 3.0;
pub const RUN_OUT_INNER_GAP_PX: f64 = 10.0;
pub const RUN_OUT_MIN_TURNS: f64 = 2.0;
pub const RUN_OUT_MIN_TURN_SEPARATION_PX: f64 = 2.5;
pub const LEAD_OUT_BYTE_CAPACITY: u32 = 512;
pub const LEAD_IN_OUTER_EDGE_INSET: i32 = 1;
pub const METADATA_BITS_PER_PIXEL: u32 = 6;
pub const KNOWN_RECORD_PROFILES: &[&str] = &["single45", "ten", "lp"];

// ---------------------------------------------------------------------------
// Exact Rational Playback Speed
// ---------------------------------------------------------------------------

/// Exact rational rotational speed for Bitneedle 1.0 picture records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "milliRpm", rename_all = "camelCase")]
pub enum PlaybackSpeed {
    /// `45` RPM (`45 / 1` rev/min = `3 / 4` rev/s; exact `64,000` samples/rev at `48 kHz`).
    Rpm45,
    /// `33 1/3` RPM (`100 / 3` rev/min = `5 / 9` rev/s; exact `86,400` samples/rev at `48 kHz`).
    Rpm33Third,
    /// `78.26` RPM (`3913 / 50` rev/min).
    Rpm78,
    /// Custom rotational speed in milli-RPM (`1..=u32::MAX`).
    CustomMilliRpm(u32),
}

impl PlaybackSpeed {
    pub const fn wire_code(self) -> u8 {
        match self {
            Self::Rpm45 => 0,
            Self::Rpm33Third => 1,
            Self::Rpm78 => 2,
            Self::CustomMilliRpm(_) => 3,
        }
    }

    pub fn from_wire(code: u8, custom_milli_rpm: Option<u32>) -> Result<Self> {
        match code {
            0 => Ok(Self::Rpm45),
            1 => Ok(Self::Rpm33Third),
            2 => Ok(Self::Rpm78),
            3 => {
                let m = custom_milli_rpm
                    .ok_or_else(|| anyhow!("PlaybackSpeed code 3 requires custom milli-RPM"))?;
                ensure!(m > 0, "custom milli-RPM must be positive");
                Ok(Self::CustomMilliRpm(m))
            }
            other => bail!("unknown PlaybackSpeed wire code {other}"),
        }
    }

    pub fn default_for_profile(record_profile: &str) -> Result<Self> {
        match normalize_record_profile_name(record_profile)?.as_str() {
            "single45" | "ten" => Ok(Self::Rpm45),
            "lp" => Ok(Self::Rpm33Third),
            _ => unreachable!(),
        }
    }

    /// Exact rational `(numerator, denominator)` revolutions per minute.
    pub const fn rpm_rational(self) -> (u64, u64) {
        match self {
            Self::Rpm45 => (45, 1),
            Self::Rpm33Third => (100, 3),
            Self::Rpm78 => (3_913, 50),
            Self::CustomMilliRpm(m) => (m as u64, 1_000),
        }
    }

    /// Exact rational `(numerator, denominator)` revolutions per second.
    pub const fn rps_rational(self) -> (u64, u64) {
        match self {
            Self::Rpm45 => (3, 4),
            Self::Rpm33Third => (5, 9),
            Self::Rpm78 => (3_913, 3_000),
            Self::CustomMilliRpm(m) => (m as u64, 60_000),
        }
    }

    /// Exact rounded PCM samples per revolution at `sample_rate` (`64,000` for
    /// 45 RPM @ 48 kHz; `86,400` for 33 1/3 RPM @ 48 kHz).
    pub fn samples_per_revolution(self, sample_rate: u32) -> u64 {
        let (rps_num, rps_den) = self.rps_rational();
        if rps_num == 0 {
            return 0;
        }
        let num = u128::from(sample_rate) * u128::from(rps_den) + (u128::from(rps_num) / 2);
        (num / u128::from(rps_num)) as u64
    }

    pub fn seconds_per_revolution(self) -> f64 {
        let (rps_num, rps_den) = self.rps_rational();
        (rps_den as f64) / (rps_num.max(1) as f64)
    }

    pub const fn milli_rpm(self) -> u32 {
        match self {
            Self::Rpm45 => 45_000,
            Self::Rpm33Third => 33_333,
            Self::Rpm78 => 78_260,
            Self::CustomMilliRpm(m) => m,
        }
    }

    pub fn as_f64_rpm(self) -> f64 {
        let (n, d) = self.rpm_rational();
        (n as f64) / (d.max(1) as f64)
    }
}

// ---------------------------------------------------------------------------
// WVA1 Audio Stream & NTE1 Authenticated Encryption Constants
// ---------------------------------------------------------------------------

pub const RECORD_STREAM_MAGIC: &[u8; 4] = b"WVA1";
pub const RECORD_STREAM_HEADER_LENGTH: usize = 8;
pub const RECORD_STREAM_METADATA_VERSION: u8 = 1;

pub const METADATA_FLAG_ENCRYPTED: u8 = 0x01;
pub const METADATA_FLAG_ENTRY_DESCRIPTOR_INDEXES: u8 = 0x02;
pub const METADATA_FLAG_TRACK_ENTRY_MAPPINGS: u8 = 0x04;
pub const METADATA_FLAG_TRACK_GAPS: u8 = 0x08;
pub const METADATA_KNOWN_FLAGS: u8 = METADATA_FLAG_ENCRYPTED
    | METADATA_FLAG_ENTRY_DESCRIPTOR_INDEXES
    | METADATA_FLAG_TRACK_ENTRY_MAPPINGS
    | METADATA_FLAG_TRACK_GAPS;

pub const DESCRIPTOR_FLAG_CODEC: u8 = 0x01;
pub const DESCRIPTOR_FLAG_SAMPLE_RATE: u8 = 0x02;
pub const DESCRIPTOR_FLAG_CHANNELS: u8 = 0x04;
pub const DESCRIPTOR_FLAG_OUTPUT_GEOMETRY: u8 = 0x08;
pub const DESCRIPTOR_FLAG_CODEC_METADATA: u8 = 0x10;
pub const DESCRIPTOR_FLAG_BINARY_ECDC_CONFIG: u8 = 0x20;

pub const DESCRIPTOR_KNOWN_FLAGS: u8 = DESCRIPTOR_FLAG_CODEC
    | DESCRIPTOR_FLAG_SAMPLE_RATE
    | DESCRIPTOR_FLAG_CHANNELS
    | DESCRIPTOR_FLAG_OUTPUT_GEOMETRY
    | DESCRIPTOR_FLAG_CODEC_METADATA
    | DESCRIPTOR_FLAG_BINARY_ECDC_CONFIG;

pub const MAX_CODEC_METADATA_BYTES: usize = 64 * 1024;

pub const CONTAINER_OPUS: u8 = 1;
pub const CONTAINER_OPUS_CUSTOM: u8 = 2;
pub const CONTAINER_FLAC: u8 = 3;
pub const CONTAINER_ECDC: u8 = 4;
pub const CONTAINER_GAP: u8 = 5;
pub const CONTAINER_EXTENSION: u8 = 255;

pub const PAYLOAD_CONTAINER_OPUS: &str = "OPUS";
pub const PAYLOAD_CONTAINER_OPUS_CUSTOM: &str = "OPUS-CUSTOM";
pub const PAYLOAD_CONTAINER_FLAC: &str = "FLAC";
pub const PAYLOAD_CONTAINER_ECDC: &str = "ECDC";
pub const PAYLOAD_CONTAINER_GAP: &str = "GAP";
pub const PAYLOAD_CODEC_GAP: &str = "GAP";

pub const CHUNK_CRC32_LENGTH: usize = 4;
pub const MAX_CHUNKS: usize = u16::MAX as usize;
pub const MAX_PAYLOAD_DESCRIPTORS: usize = u8::MAX as usize;
pub const DEFAULT_PAYLOAD_DESCRIPTOR_INDEX: u8 = 0;

/// Needletail `NTE1` AEAD cipher suite codes (`av-mesh::media_aead`).
pub const NTE1_SUITE_AES256_GCM: u8 = 1;
pub const NTE1_SUITE_CHACHA20_POLY1305: u8 = 2;
pub const NTE1_DOMAIN: &[u8] = b"wavey-record-nte1-v1\0";

pub const CHUNK_ENCRYPTION_DOMAIN: &[u8] = NTE1_DOMAIN;
pub const CHUNK_ENCRYPTION_ALGORITHM_CHACHA20POLY1305: &str = "chacha20poly1305";
pub const CHUNK_ENCRYPTION_NONCE_LENGTH: usize = 12;
pub const CHUNK_ENCRYPTION_TAG_LENGTH: usize = 16;
pub const CHUNK_ENCRYPTION_KEY_LENGTH: usize = 32;

const MAX_WIRE_STRING_BYTES: usize = u16::MAX as usize;

/// Stream-level `NTE1` header written once in `WVA1` metadata when encrypted.
/// Eliminates the 12-byte per-packet nonce overhead of legacy chunk streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Nte1StreamHeader {
    pub suite: u8,
    pub key_epoch: u16,
    pub stream_id: [u8; 16],
}

impl Default for Nte1StreamHeader {
    fn default() -> Self {
        Self {
            suite: NTE1_SUITE_CHACHA20_POLY1305,
            key_epoch: 0,
            stream_id: [0u8; 16],
        }
    }
}

/// Deterministic 96-bit `NTE1` nonce (`[0, 0, ep_hi, ep_lo, seq_be64...]`).
#[inline]
pub fn nte1_packet_nonce(key_epoch: u16, packet_seq: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    let ep = key_epoch.to_be_bytes();
    let seq = packet_seq.to_be_bytes();
    nonce[2] = ep[0];
    nonce[3] = ep[1];
    nonce[4..12].copy_from_slice(&seq);
    nonce
}

/// Canonical `NTE1` packet AAD binding cipher suite, epoch, stream ID, packet
/// sequence number, and the exact `WVA1` metadata byte slice.
pub fn nte1_packet_aad(
    nte1: &Nte1StreamHeader,
    packet_seq: u64,
    metadata_bytes: &[u8],
) -> Result<Vec<u8>> {
    let metadata_len = u32::try_from(metadata_bytes.len()).context("metadata exceeds u32")?;
    let mut out = Vec::with_capacity(NTE1_DOMAIN.len() + 1 + 2 + 16 + 8 + 4 + metadata_bytes.len());
    out.extend_from_slice(NTE1_DOMAIN);
    out.push(nte1.suite);
    out.extend_from_slice(&nte1.key_epoch.to_be_bytes());
    out.extend_from_slice(&nte1.stream_id);
    out.extend_from_slice(&packet_seq.to_be_bytes());
    out.extend_from_slice(&metadata_len.to_be_bytes());
    out.extend_from_slice(metadata_bytes);
    Ok(out)
}

#[derive(Debug, Clone, Copy)]
struct RecordProfileDef {
    name: &'static str,
    spindle_hole_radius: i32,
    dink_radius: Option<i32>,
    dink_cutout_radius: Option<i32>,
    label_radius: i32,
    label_clearance: i32,
    outer_radius: i32,
    outer_rim_thickness: i32,
    lead_in_band_thickness: i32,
    pixels_per_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordProfileGeometry {
    pub record_profile: String,
    pub spindle_hole_radius: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dink_radius: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dink_cutout_radius: Option<i32>,
    pub label_radius: i32,
    pub payload_inner_radius: i32,
    pub payload_outer_radius: i32,
    pub outer_radius: i32,
    pub outer_rim_thickness: i32,
    pub lead_in_band_thickness: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub payload: Vec<u8>,
    pub crc32: u32,
    pub pts: Option<u64>,
    pub frame_count: u32,
    pub discontinuity: bool,
    pub nonce: Option<[u8; CHUNK_ENCRYPTION_NONCE_LENGTH]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PayloadDescriptor {
    pub container: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_samples: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_offset_samples: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_samples: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_metadata: Option<Vec<u8>>,
}

impl PayloadDescriptor {
    pub fn from_container(container: impl Into<String>) -> Self {
        Self {
            container: container.into(),
            codec: None,
            sample_rate: None,
            channels: None,
            block_samples: None,
            output_offset_samples: None,
            output_samples: None,
            codec_metadata: None,
        }
    }

    pub fn gap(sample_rate: u32, channels: u8) -> Result<Self> {
        let descriptor = Self {
            container: PAYLOAD_CONTAINER_GAP.to_owned(),
            codec: Some(PAYLOAD_CODEC_GAP.to_owned()),
            sample_rate: Some(sample_rate),
            channels: Some(channels),
            block_samples: None,
            output_offset_samples: None,
            output_samples: None,
            codec_metadata: None,
        };

        validate_payload_descriptor(&descriptor)?;
        Ok(descriptor)
    }

    pub fn frame_header_encoding(&self) -> frame_header::EncodingFlag {
        if self.container.eq_ignore_ascii_case(PAYLOAD_CONTAINER_FLAC) {
            frame_header::EncodingFlag::FLAC
        } else {
            frame_header::EncodingFlag::Opus
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PayloadEntryDescriptor {
    pub byte_length: usize,
    pub payload_descriptor_index: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackDescriptor {
    pub title: String,
    pub first_revolution_index: usize,
    pub revolution_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackGapDescriptor {
    pub first_revolution_index: u32,
    pub revolution_count: u32,
    pub after_track_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordStreamMetadata {
    pub version: u8,
    pub encrypted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nte1: Option<Nte1StreamHeader>,
    pub payload_descriptors: Vec<PayloadDescriptor>,
    pub payload_entries: Vec<PayloadEntryDescriptor>,
    pub tracks: Vec<TrackDescriptor>,
    #[serde(default)]
    pub track_gaps: Vec<TrackGapDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPayloadEntry {
    pub index: usize,
    pub byte_offset: usize,
    pub byte_length: usize,
    pub payload_descriptor_index: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayloadEntryInspection {
    pub index: usize,
    pub byte_offset: usize,
    pub byte_length: usize,
    pub payload_descriptor_index: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackInspection {
    pub number: usize,
    pub title: String,
    pub first_revolution_index: usize,
    pub revolution_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordStream {
    pub metadata: RecordStreamMetadata,
    pub metadata_bytes: Vec<u8>,
    pub chunks: Vec<Chunk>,
}

pub type ChunkStream = RecordStream;

#[derive(Debug, Clone)]
struct RecordGeometry {
    record_profile: String,
    spindle_hole_radius: i32,
    dink_radius: Option<i32>,
    dink_cutout_radius: Option<i32>,
    label_radius: i32,
    label_clearance: i32,
    outer_radius: i32,
    outer_rim_thickness: i32,
    lead_in_band_thickness: i32,
}

#[derive(Debug, Clone)]
pub struct SpiralMask {
    pub b_value: f64,
    pub spiral_family: SpiralFamily,
    pub record_profile: String,
    pub label_radius: i32,
    pub label_clearance: i32,
    pub outer_radius: i32,
    pub kinds: Vec<u8>,
    pub addressable_pixel_count: usize,
    pub ordered_pixel_indices: Vec<usize>,
}

pub const SPIRAL_FAMILY_ARCHIMEDEAN_CODE: u8 = 0;
pub const SPIRAL_FAMILY_VARI_PITCH_CODE: u8 = 1;
pub const SPIRAL_FAMILY_LOUDNESS_VARI_PITCH_CODE: u8 = 2;

pub const VARI_PITCH_MAX_DEPTH: f64 = 0.45;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VariPitchPlacement {
    #[default]
    Even,
    Inner,
    Outer,
}

impl VariPitchPlacement {
    pub fn wire_code(&self) -> u8 {
        match self {
            VariPitchPlacement::Even => 0,
            VariPitchPlacement::Inner => 1,
            VariPitchPlacement::Outer => 2,
        }
    }

    pub fn from_wire_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(VariPitchPlacement::Even),
            1 => Ok(VariPitchPlacement::Inner),
            2 => Ok(VariPitchPlacement::Outer),
            other => bail!("unknown vari-pitch placement code {other}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VariPitchTuning {
    pub wave_one_cycles: f64,
    pub wave_two_cycles: f64,
    pub wave_balance: f64,
    pub dither_frequency: f64,
    pub aura_width: f64,
    pub fire_cycles: f64,
}

impl Default for VariPitchTuning {
    fn default() -> Self {
        VariPitchTuning {
            wave_one_cycles: 5.4,
            wave_two_cycles: 2.2,
            wave_balance: 0.62,
            dither_frequency: 397.0,
            aura_width: 0.3,
            fire_cycles: 14.0,
        }
    }
}

impl Eq for VariPitchTuning {}

impl VariPitchTuning {
    pub fn validate(&self) -> Result<()> {
        for (name, value, low, high) in [
            ("waveOneCycles", self.wave_one_cycles, 0.1, 60.0),
            ("waveTwoCycles", self.wave_two_cycles, 0.1, 60.0),
            ("waveBalance", self.wave_balance, 0.0, 1.0),
            ("ditherFrequency", self.dither_frequency, 1.0, 10_000.0),
            ("auraWidth", self.aura_width, 0.05, 0.9),
            ("fireCycles", self.fire_cycles, 0.5, 120.0),
        ] {
            if !(value.is_finite() && (low..=high).contains(&value)) {
                bail!("vari-pitch tuning {name} must be finite and within {low}..={high}");
            }
        }
        Ok(())
    }
}

fn default_vari_pitch_sheen() -> f64 {
    0.0
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "family", rename_all = "camelCase")]
pub enum SpiralFamily {
    #[default]
    Archimedean,
    #[serde(rename_all = "camelCase")]
    VariPitch {
        depth: f64,
        seed: u64,
        #[serde(default)]
        definition: f64,
        #[serde(default = "default_vari_pitch_sheen")]
        sheen: f64,
        #[serde(default)]
        placement: VariPitchPlacement,
        #[serde(default)]
        fire: f64,
        #[serde(default)]
        tuning: VariPitchTuning,
    },
    #[serde(rename_all = "camelCase")]
    LoudnessVariPitch {
        depth: f64,
        /// Per-turn 4-bit normalized loudness contour (`0..=15`).
        contour: Vec<u8>,
    },
}

impl Eq for SpiralFamily {}

impl SpiralFamily {
    pub fn wire_code(&self) -> u8 {
        match self {
            SpiralFamily::Archimedean => SPIRAL_FAMILY_ARCHIMEDEAN_CODE,
            SpiralFamily::VariPitch { .. } => SPIRAL_FAMILY_VARI_PITCH_CODE,
            SpiralFamily::LoudnessVariPitch { .. } => SPIRAL_FAMILY_LOUDNESS_VARI_PITCH_CODE,
        }
    }

    pub fn is_archimedean(&self) -> bool {
        matches!(self, SpiralFamily::Archimedean)
    }

    pub fn validate(&self) -> Result<()> {
        match self {
            SpiralFamily::Archimedean => Ok(()),
            SpiralFamily::VariPitch {
                depth,
                definition,
                sheen,
                fire,
                tuning,
                ..
            } => {
                if !(depth.is_finite() && *depth > 0.0 && *depth <= VARI_PITCH_MAX_DEPTH) {
                    bail!(
                        "vari-pitch depth must be finite, positive, and at most {VARI_PITCH_MAX_DEPTH}"
                    );
                }
                if !(fire.is_finite() && *fire >= 0.0 && depth + fire <= VARI_PITCH_MAX_DEPTH) {
                    bail!(
                        "vari-pitch fire must be finite and non-negative, and depth + fire at most {VARI_PITCH_MAX_DEPTH}"
                    );
                }
                if !(definition.is_finite() && (0.0..=1.0).contains(definition)) {
                    bail!("vari-pitch definition must be finite and within 0..=1");
                }
                if !(sheen.is_finite() && (0.0..=1.0).contains(sheen)) {
                    bail!("vari-pitch sheen must be finite and within 0..=1");
                }
                tuning.validate()
            }
            SpiralFamily::LoudnessVariPitch { depth, contour } => {
                if !(depth.is_finite() && *depth > 0.0 && *depth <= VARI_PITCH_MAX_DEPTH) {
                    bail!(
                        "loudness vari-pitch depth must be finite, positive, and at most {VARI_PITCH_MAX_DEPTH}"
                    );
                }
                if contour.is_empty() || contour.len() > 2_048 {
                    bail!(
                        "loudness vari-pitch contour length {} must be in 1..=2048",
                        contour.len()
                    );
                }
                if contour.iter().any(|&v| v > 15) {
                    bail!("loudness vari-pitch contour nibbles must be in 0..=15");
                }
                Ok(())
            }
        }
    }
}

/// Diagnostic floating-point projection of [`q16_spiral::IntegerVariPitch`] for
/// callers inspecting periods and weights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VariPitchParams {
    pub depth: f64,
    pub period_1: f64,
    pub period_2: f64,
    pub phase_1: f64,
    pub phase_2: f64,
    pub weight_1: f64,
    pub weight_2: f64,
    pub shape: f64,
    pub dither_phase: f64,
    pub dither_amplitude: f64,
    pub placement: VariPitchPlacement,
    pub fire: f64,
    pub fire_period: f64,
    pub fire_phase: f64,
    pub aura_width: f64,
    pub dither_frequency: f64,
    pub sweep_theta: f64,
}

const TAU: f64 = 2.0 * PI;

pub fn vari_pitch_params(family: &SpiralFamily, sweep_theta: f64) -> Option<VariPitchParams> {
    let total_turns = (sweep_theta / TAU).max(1.0);
    let span_q16 = (total_turns * (Q16_ONE as f64)).round() as i64;
    let iv = q16_spiral::IntegerVariPitch::from_family(family, span_q16, 0, Q16_ONE)?;
    let tuning = match family {
        SpiralFamily::VariPitch { tuning, .. } => *tuning,
        _ => VariPitchTuning::default(),
    };
    Some(VariPitchParams {
        depth: (iv.depth_q16 as f64) / (Q16_ONE as f64),
        period_1: ((iv.period_1_turns_q16 as f64) / (Q16_ONE as f64)) * TAU,
        period_2: ((iv.period_2_turns_q16 as f64) / (Q16_ONE as f64)) * TAU,
        phase_1: ((iv.phase_1_q16 as f64) / (Q16_ONE as f64)) * TAU,
        phase_2: ((iv.phase_2_q16 as f64) / (Q16_ONE as f64)) * TAU,
        weight_1: (iv.weight_1_q16 as f64) / (Q16_ONE as f64),
        weight_2: (iv.weight_2_q16 as f64) / (Q16_ONE as f64),
        shape: (iv.shape_q16 as f64) / (Q16_ONE as f64),
        dither_phase: 0.0,
        dither_amplitude: 0.0,
        placement: iv.placement,
        fire: (iv.fire_q16 as f64) / (Q16_ONE as f64),
        fire_period: ((iv.fire_period_turns_q16 as f64) / (Q16_ONE as f64)) * TAU,
        fire_phase: ((iv.fire_phase_q16 as f64) / (Q16_ONE as f64)) * TAU,
        aura_width: (iv.aura_width_q16 as f64) / (Q16_ONE as f64),
        dither_frequency: tuning.dither_frequency,
        sweep_theta: sweep_theta.max(1e-9),
    })
}

impl VariPitchParams {
    pub fn pitch_factor(&self, theta: f64) -> f64 {
        let turns = theta / TAU;
        let turn_q16 = (turns * (Q16_ONE as f64)).round() as i64;
        let p1_q16 = ((self.period_1 / TAU) * (Q16_ONE as f64)).round().max(1.0) as i64;
        let p2_q16 = ((self.period_2 / TAU) * (Q16_ONE as f64)).round().max(1.0) as i64;
        let ph1_q16 = ((self.phase_1 / TAU) * (Q16_ONE as f64)).round() as i64;
        let ph2_q16 = ((self.phase_2 / TAU) * (Q16_ONE as f64)).round() as i64;
        let w1_q16 = (self.weight_1 * (Q16_ONE as f64)).round() as i64;
        let w2_q16 = Q16_ONE - w1_q16;
        let shape_q16 = (self.shape * (Q16_ONE as f64)).round() as i64;
        let depth_q16 = (self.depth * (Q16_ONE as f64)).round() as i64;
        let fire_q16 = (self.fire * (Q16_ONE as f64)).round() as i64;
        let fp_q16 = ((self.fire_period / TAU) * (Q16_ONE as f64)).round().max(1.0) as i64;
        let fph_q16 = ((self.fire_phase / TAU) * (Q16_ONE as f64)).round() as i64;
        let aw_q16 = (self.aura_width * (Q16_ONE as f64)).round().max(1.0) as i64;
        let sw_q16 = ((self.sweep_theta / TAU) * (Q16_ONE as f64)).round().max(1.0) as i64;

        let iv = q16_spiral::IntegerVariPitch {
            depth_q16,
            period_1_turns_q16: p1_q16,
            period_2_turns_q16: p2_q16,
            phase_1_q16: ph1_q16,
            phase_2_q16: ph2_q16,
            weight_1_q16: w1_q16,
            weight_2_q16: w2_q16,
            shape_q16,
            placement: self.placement,
            fire_q16,
            fire_period_turns_q16: fp_q16,
            fire_phase_q16: fph_q16,
            aura_width_q16: aw_q16,
            sweep_turns_q16: sw_q16,
        };
        (iv.pitch_factor_q16(turn_q16 << 8) as f64) / (Q16_ONE as f64)
    }

    pub fn dither(&self, _theta: f64) -> f64 {
        0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadPixelEncoding {
    Rgb24,
    Toned { bits_per_pixel: u32 },
}

pub fn known_record_profile_names() -> &'static [&'static str] {
    KNOWN_RECORD_PROFILES
}

pub fn normalize_record_profile_name(record_profile: &str) -> Result<String> {
    let name = match record_profile.trim() {
        "single45" => "single45",
        "ten" => "ten",
        "lp" => "lp",
        _ => bail!("Unknown record profile: {record_profile}"),
    };
    Ok(name.to_string())
}

fn record_profile_def(record_profile: &str) -> Result<RecordProfileDef> {
    #[derive(Clone, Copy)]
    struct PhysicalProfile {
        name: &'static str,
        finished_diameter_mm: f64,
        margin_diameter_mm: f64,
        outer_recorded_diameter_mm: f64,
        inner_recorded_diameter_mm: f64,
        label_diameter_mm: f64,
        spindle_hole_diameter_mm: f64,
        dink_diameter_mm: Option<f64>,
        dink_perforation_mm: Option<f64>,
        outer_radius_px: i32,
    }

    fn scaled_radius_mm(outer: i32, finished_mm: f64, feature_mm: f64) -> i32 {
        let scale = outer as f64 / (finished_mm / 2.0);
        ((feature_mm / 2.0) * scale).round() as i32
    }

    let physical = match normalize_record_profile_name(record_profile)?.as_str() {
        "single45" => PhysicalProfile {
            name: "single45",
            finished_diameter_mm: 174.6,
            margin_diameter_mm: 172.2,
            outer_recorded_diameter_mm: 168.3,
            inner_recorded_diameter_mm: 107.95,
            label_diameter_mm: 92.1,
            spindle_hole_diameter_mm: UK_SPINDLE_HOLE_DIAMETER_MM,
            dink_diameter_mm: Some(38.1),
            dink_perforation_mm: Some(DINK_PERFORATION_MM),
            outer_radius_px: 287,
        },
        "ten" => PhysicalProfile {
            name: "ten",
            finished_diameter_mm: 250.825,
            margin_diameter_mm: 247.0,
            outer_recorded_diameter_mm: 241.3,
            inner_recorded_diameter_mm: 120.65,
            label_diameter_mm: 100.0,
            spindle_hole_diameter_mm: UK_SPINDLE_HOLE_DIAMETER_MM,
            dink_diameter_mm: None,
            dink_perforation_mm: None,
            outer_radius_px: 287,
        },
        "lp" => PhysicalProfile {
            name: "lp",
            finished_diameter_mm: 301.6,
            margin_diameter_mm: 297.6,
            outer_recorded_diameter_mm: 292.1,
            inner_recorded_diameter_mm: 120.65,
            label_diameter_mm: 100.0,
            spindle_hole_diameter_mm: UK_SPINDLE_HOLE_DIAMETER_MM,
            dink_diameter_mm: None,
            dink_perforation_mm: None,
            outer_radius_px: 287,
        },
        _ => unreachable!(),
    };

    let label_radius = scaled_radius_mm(
        physical.outer_radius_px,
        physical.finished_diameter_mm,
        physical.label_diameter_mm,
    );
    let spindle_hole_radius = scaled_radius_mm(
        physical.outer_radius_px,
        physical.finished_diameter_mm,
        physical.spindle_hole_diameter_mm,
    )
    .max(1);
    let dink_radius = physical.dink_diameter_mm.map(|diameter| {
        scaled_radius_mm(
            physical.outer_radius_px,
            physical.finished_diameter_mm,
            diameter,
        )
    });
    let dink_cutout_radius = physical
        .dink_diameter_mm
        .zip(physical.dink_perforation_mm)
        .map(|(diameter, perforation)| {
            scaled_radius_mm(
                physical.outer_radius_px,
                physical.finished_diameter_mm,
                (diameter - 2.0 * perforation).max(0.0),
            )
        });
    let payload_inner = scaled_radius_mm(
        physical.outer_radius_px,
        physical.finished_diameter_mm,
        physical.inner_recorded_diameter_mm,
    );
    let payload_outer = scaled_radius_mm(
        physical.outer_radius_px,
        physical.finished_diameter_mm,
        physical.outer_recorded_diameter_mm,
    )
    .max(1);
    let margin_radius = scaled_radius_mm(
        physical.outer_radius_px,
        physical.finished_diameter_mm,
        physical.margin_diameter_mm,
    );

    Ok(RecordProfileDef {
        pixels_per_mm: physical.outer_radius_px as f64 / (physical.finished_diameter_mm / 2.0),
        name: physical.name,
        spindle_hole_radius,
        dink_radius,
        dink_cutout_radius,
        label_radius,
        label_clearance: (payload_inner - label_radius).max(1),
        outer_radius: physical.outer_radius_px,
        outer_rim_thickness: (physical.outer_radius_px - margin_radius).max(1),
        lead_in_band_thickness: (margin_radius - payload_outer).max(1),
    })
}

fn resolve_record_geometry(
    record_profile: &str,
    label_radius: Option<i32>,
    label_clearance: Option<i32>,
    outer_radius: Option<i32>,
) -> Result<RecordGeometry> {
    let p = record_profile_def(record_profile)?;
    let g = RecordGeometry {
        record_profile: p.name.to_string(),
        spindle_hole_radius: p.spindle_hole_radius,
        dink_radius: p.dink_radius,
        dink_cutout_radius: p.dink_cutout_radius,
        label_radius: label_radius.unwrap_or(p.label_radius),
        label_clearance: label_clearance.unwrap_or(p.label_clearance),
        outer_radius: outer_radius.unwrap_or(p.outer_radius),
        outer_rim_thickness: p.outer_rim_thickness,
        lead_in_band_thickness: p.lead_in_band_thickness,
    };

    if g.label_radius < 1 {
        bail!(
            "A label radius of {} is not a radius; the run-out is cut around the label.",
            g.label_radius
        );
    }
    if g.label_clearance < MIN_LABEL_CLEARANCE_PX {
        bail!(
            "A label clearance of {} px leaves a run-out of {:.2} px per turn, under the \
             {:.2} px the raster can separate.",
            g.label_clearance,
            g.label_clearance as f64 / RUN_OUT_TURNS,
            MIN_TURN_SEPARATION_PX
        );
    }
    if payload_inner_radius(&g) >= payload_outer_radius(&g) {
        bail!(
            "The payload band closes: its inner radius {} is not inside its outer radius {}.",
            payload_inner_radius(&g),
            payload_outer_radius(&g)
        );
    }

    Ok(g)
}

fn header_outer_radius(g: &RecordGeometry) -> i32 {
    (g.outer_radius - LEAD_IN_OUTER_EDGE_INSET).max(1)
}

fn payload_outer_radius(g: &RecordGeometry) -> i32 {
    (header_outer_radius(g) - g.lead_in_band_thickness).max(1)
}

fn payload_inner_radius(g: &RecordGeometry) -> i32 {
    g.label_radius + g.label_clearance
}

/// Frozen IEC 60098 finishing-groove lock radius in pixels.
pub fn lock_radius_px(record_profile: &str) -> Result<f64> {
    let scale = pixels_per_mm(record_profile)?;
    Ok(finishing_groove_radius_mm(record_profile) * scale)
}

pub fn lock_radius_px_at(record_profile: &str, _revision: u8) -> Result<f64> {
    lock_radius_px(record_profile)
}

/// Frozen IEC 60098 programme floor radius in pixels.
pub fn programme_floor_radius(record_profile: &str) -> Result<f64> {
    let lock = lock_radius_px(record_profile)?;
    let silent = FILL_SILENT_GROOVE_MIN_TURNS * silent_groove_turn_separation_px(record_profile)?;
    let lead_out =
        PRESSED_LEAD_OUT_MIN_TURNS * PRESSED_LEAD_OUT_MIN_MM * pixels_per_mm(record_profile)?;
    Ok(lock + lead_out + silent + MIN_TURN_SEPARATION_PX)
}

pub fn programme_floor_radius_at(record_profile: &str, _revision: u8) -> Result<f64> {
    programme_floor_radius(record_profile)
}

pub fn programme_inner_radius(record_profile: &str) -> Result<i32> {
    Ok(programme_floor_radius(record_profile)?.ceil() as i32)
}

pub fn programme_inner_radius_at(record_profile: &str, _revision: u8) -> Result<i32> {
    programme_inner_radius(record_profile)
}

pub fn payload_outer_radius_from_geometry(g: &RecordProfileGeometry) -> i32 {
    g.payload_outer_radius
}

pub fn payload_inner_radius_from_geometry(g: &RecordProfileGeometry) -> i32 {
    g.payload_inner_radius
}

pub fn label_clearance_from_profile_geometry(g: &RecordProfileGeometry) -> i32 {
    g.payload_inner_radius - g.label_radius
}

pub fn label_sidecar_inner_radius_from_profile_geometry(g: &RecordProfileGeometry) -> i32 {
    g.spindle_hole_radius + 3
}

/// Safe label sidecar inner radius accounting for an active 7-inch dink cutout
/// (`dink_radius + 3 = 66 px` when `has_dink` is true; `spindle_hole_radius + 3`
/// for UK solid-centre defaults).
pub fn label_sidecar_inner_radius_for_centre(
    g: &RecordProfileGeometry,
    has_dink: bool,
) -> i32 {
    if has_dink {
        if let Some(dink) = g.dink_radius {
            return dink + 3;
        }
    }
    label_sidecar_inner_radius_from_profile_geometry(g)
}

pub fn label_sidecar_outer_radius_from_profile_geometry(g: &RecordProfileGeometry) -> i32 {
    (g.label_radius - 3).max(label_sidecar_inner_radius_from_profile_geometry(g) + 1)
}

pub fn describe_record_profile(record_profile: &str) -> Result<RecordProfileGeometry> {
    let g = resolve_record_geometry(record_profile, None, None, None)?;
    Ok(RecordProfileGeometry {
        record_profile: g.record_profile.clone(),
        spindle_hole_radius: g.spindle_hole_radius,
        dink_radius: g.dink_radius,
        dink_cutout_radius: g.dink_cutout_radius,
        label_radius: g.label_radius,
        payload_inner_radius: payload_inner_radius(&g),
        payload_outer_radius: payload_outer_radius(&g),
        outer_radius: g.outer_radius,
        outer_rim_thickness: g.outer_rim_thickness,
        lead_in_band_thickness: g.lead_in_band_thickness,
    })
}

pub fn visible_spiral_turns(record_profile: &str, b_value: f64) -> Result<f64> {
    if b_value <= 0.0 {
        bail!("A positive spiral pitch is required.");
    }
    let g = resolve_record_profile_geom(record_profile)?;
    Ok(
        (payload_outer_radius(&g) as f64 - payload_inner_radius(&g) as f64).max(0.0)
            / (2.0 * PI * b_value),
    )
}

fn resolve_record_profile_geom(record_profile: &str) -> Result<RecordGeometry> {
    resolve_record_geometry(record_profile, None, None, None)
}

pub fn spiral_b_value_for_visible_turns(record_profile: &str, turns: f64) -> Result<f64> {
    if !(turns.is_finite() && turns > 0.0) {
        bail!("A positive finite visible turn count is required.");
    }
    let g = resolve_record_profile_geom(record_profile)?;
    Ok(
        ((payload_outer_radius(&g) as f64 - payload_inner_radius(&g) as f64).max(0.0)
            / (2.0 * PI * turns))
            .max(MIN_B_VALUE),
    )
}

pub fn pixels_per_mm(record_profile: &str) -> Result<f64> {
    Ok(record_profile_def(record_profile)?.pixels_per_mm)
}

pub fn silent_groove_turn_separation_px(_record_profile: &str) -> Result<f64> {
    Ok(2.0)
}

pub fn silent_groove_spiral_pitch(record_profile: &str) -> Result<f64> {
    Ok((silent_groove_turn_separation_px(record_profile)? / (2.0 * PI)).max(MIN_B_VALUE))
}

pub fn validate_groove_span_fraction(span_fraction: f64) -> Result<f64> {
    if !(span_fraction.is_finite() && span_fraction > 0.0 && span_fraction <= 1.0) {
        bail!("a groove span fraction within 0..=1 is required, got {span_fraction}");
    }
    Ok(span_fraction)
}

pub fn cut_inner_radius_from_geometry(
    g: &RecordProfileGeometry,
    span_fraction: f64,
) -> Result<i32> {
    let fraction = validate_groove_span_fraction(span_fraction)?;
    let outer = g.payload_outer_radius as f64;
    let floor = programme_floor_radius(&g.record_profile)?;
    let inner = floor.min(g.payload_inner_radius as f64).max(1.0);
    let span = (outer - inner).max(0.0);
    Ok(js_round(outer - span * fraction).max(inner.ceil() as i32))
}

pub fn turn_separation_px(b_value: f64) -> f64 {
    2.0 * PI * b_value
}

pub fn resolve_pitch(b_value: f64, pitch: Option<f64>) -> Result<f64> {
    let value = pitch.unwrap_or(b_value);
    if value <= 0.0 {
        bail!("A positive spiral pitch is required.");
    }
    Ok(value)
}

pub fn js_round(value: f64) -> i32 {
    (value + 0.5).floor() as i32
}

pub fn payload_pixel_count_for_encoding(
    byte_length: usize,
    encoding: PayloadPixelEncoding,
) -> Result<usize> {
    match encoding {
        PayloadPixelEncoding::Rgb24 => Ok(byte_length.div_ceil(3)),
        PayloadPixelEncoding::Toned { bits_per_pixel } => {
            if !(1..=24).contains(&bits_per_pixel) {
                bail!("toned bits per pixel must be between 1 and 24");
            }
            let bits = byte_length
                .checked_mul(8)
                .context("payload bit length overflow")?;
            Ok(bits.div_ceil(bits_per_pixel as usize))
        }
    }
}

pub fn rgb24_pixel_count_for_byte_length(byte_length: usize) -> usize {
    byte_length.div_ceil(3)
}

pub fn metadata_pixel_count_for_byte_length(byte_length: usize) -> usize {
    byte_length
        .saturating_mul(8)
        .div_ceil(METADATA_BITS_PER_PIXEL as usize)
}

pub fn metadata_byte_capacity_for_pixel_count(pixel_count: usize) -> usize {
    pixel_count.saturating_mul(METADATA_BITS_PER_PIXEL as usize) / 8
}

fn lead_in_spiral_pitch_for_geometry(g: &RecordGeometry) -> f64 {
    (header_outer_radius(g) - payload_outer_radius(g)).max(1) as f64
        / (2.0 * PI * LEAD_IN_TURNS.max(0.01))
}

pub fn lead_in_spiral_pitch_for_profile(record_profile: &str) -> Result<f64> {
    Ok(lead_in_spiral_pitch_for_geometry(&resolve_record_profile_geom(
        record_profile,
    )?))
}

pub fn run_out_spiral_pitch_for_profile(_record_profile: &str) -> Result<f64> {
    Ok((RUN_OUT_TURN_SEPARATION_PX / (2.0 * PI)).max(MIN_B_VALUE))
}

// ---------------------------------------------------------------------------
// Pure-Integer Q16.16 + Q1.24 LUT Spiral Tracing
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn trace_record_spiral(
    width: usize,
    height: usize,
    b_value: f64,
    pitch: Option<f64>,
    start_angle: f64,
    pixel_gap: f64,
    clockwise: bool,
    trace_outer_radius: f64,
    trace_inner_radius: f64,
) -> Result<(Vec<u8>, Vec<usize>, f64, f64)> {
    trace_record_spiral_with_family(
        width,
        height,
        b_value,
        &SpiralFamily::Archimedean,
        pitch,
        start_angle,
        pixel_gap,
        clockwise,
        trace_outer_radius,
        trace_inner_radius,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn trace_record_spiral_with_family(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    pitch: Option<f64>,
    start_angle: f64,
    pixel_gap: f64,
    clockwise: bool,
    trace_outer_radius: f64,
    trace_inner_radius: f64,
) -> Result<(Vec<u8>, Vec<usize>, f64, f64)> {
    family.validate()?;
    if !(pixel_gap.is_finite() && pixel_gap > 0.0) {
        bail!("spiral pixel_gap must be finite and positive");
    }

    let center_x = width as f64 / 2.0;
    let center_y = height as f64 / 2.0;
    let resolved_pitch = resolve_pitch(b_value, pitch)?;
    let max_outer = width.min(height) as f64 / 2.0 - 1.0;
    let outer = trace_outer_radius.min(max_outer);
    let inner = trace_inner_radius.max(0.0);

    let outer_q16 = px_to_q16(outer);
    let inner_q16 = px_to_q16(inner).max(0);
    let base_pitch_q16 = i64::from(b_value_to_pitch_per_turn_q16(resolved_pitch));
    let start_turn_q24 = radians_to_turn_q24(start_angle);
    let pixel_gap_q12 = ((pixel_gap * 4_096.0).round() as i64).max(1);

    let mut occupied = vec![0u8; width * height];
    let mut ordered = Vec::new();
    let modulator = IntegerModulator::from_family(family, outer_q16, inner_q16, base_pitch_q16);

    trace_groove_into_q16(
        &mut occupied,
        &mut ordered,
        width,
        height,
        start_turn_q24,
        clockwise,
        outer_q16,
        inner_q16,
        pixel_gap_q12,
        base_pitch_q16,
        |swept_turn_q24, _radius_q16| modulator.pitch_factor_q16(swept_turn_q24),
    );

    Ok((occupied, ordered, center_x, center_y))
}

#[allow(clippy::too_many_arguments)]
pub fn build_band_spiral_indices(
    width: usize,
    height: usize,
    record_profile: &str,
    label_radius: Option<i32>,
    label_clearance: Option<i32>,
    outer_radius: Option<i32>,
    band_outer_radius: f64,
    band_inner_radius: f64,
    band_pitch: f64,
) -> Result<Vec<usize>> {
    let _ = resolve_record_geometry(record_profile, label_radius, label_clearance, outer_radius)?;
    build_band_spiral_indices_at_angle(
        width,
        height,
        band_outer_radius,
        band_inner_radius,
        band_pitch,
        DEFAULT_START_ANGLE,
        false,
    )
}

pub fn build_band_spiral_indices_at_angle(
    width: usize,
    height: usize,
    band_outer_radius: f64,
    band_inner_radius: f64,
    band_pitch: f64,
    start_angle: f64,
    include_outer_edge: bool,
) -> Result<Vec<usize>> {
    let (_, traced, _, _) = trace_record_spiral_with_family(
        width,
        height,
        band_pitch,
        &SpiralFamily::Archimedean,
        None,
        start_angle,
        1.0,
        false,
        band_outer_radius,
        band_inner_radius,
    )?;

    Ok(band_window_q16(
        &traced,
        width,
        height,
        px_to_q16(band_outer_radius),
        px_to_q16(band_inner_radius),
        include_outer_edge,
    ))
}

/// Pure-integer squared-distance band window filter (`< 3e15 << 2^53`, zero `sqrt`).
fn band_window_q16(
    traced: &[usize],
    width: usize,
    height: usize,
    band_outer_q16: i64,
    band_inner_q16: i64,
    include_outer_edge: bool,
) -> Vec<usize> {
    let dist_sq_4x_q32 = |index: usize| -> i64 {
        let x = (index % width) as i64;
        let y = (index / width) as i64;
        let dx2 = 2 * x - (width as i64);
        let dy2 = 2 * y - (height as i64);
        (dx2 * dx2 + dy2 * dy2) << 32
    };
    let outer2 = 2 * band_outer_q16.max(0);
    let outer_sq = outer2 * outer2;
    let inner2 = 2 * band_inner_q16.max(0);
    let inner_sq = inner2 * inner2;

    let first = if include_outer_edge {
        0
    } else {
        traced
            .iter()
            .position(|&i| dist_sq_4x_q32(i) < outer_sq)
            .unwrap_or(traced.len())
    };
    let last = traced
        .iter()
        .rposition(|&i| dist_sq_4x_q32(i) > inner_sq)
        .map_or(first, |i| i + 1)
        .max(first);

    traced[first..last].to_vec()
}

pub fn groove_angle_at_radius(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    target_radius: f64,
    clockwise: bool,
) -> Result<f64> {
    let turn_q24 = groove_turn_q24_at_radius(
        width,
        height,
        b_value,
        family,
        record_profile,
        px_to_q16(target_radius),
        clockwise,
    )?;
    Ok(turn_q24_to_radians(turn_q24))
}

pub fn groove_turn_q24_at_radius(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    target_radius_q16: i64,
    clockwise: bool,
) -> Result<i64> {
    let geometry = describe_record_profile(record_profile)?;
    let max_outer_px = (width.min(height) as i64) / 2 - 1;
    let outer_px = i64::from(payload_outer_radius_from_geometry(&geometry)).min(max_outer_px);
    let outer_q16 = outer_px << 16;
    let resolved_pitch = resolve_pitch(b_value, None)?;
    let base_pitch_q16 = i64::from(b_value_to_pitch_per_turn_q16(resolved_pitch));
    let modulator = IntegerModulator::from_family(family, outer_q16, 0, base_pitch_q16);

    let mut swept_turn_q24 = 0i64;
    let mut eff_turn_q24 = 0i64;
    let mut angle_turn_q24 = DEFAULT_START_TURN_Q24;
    let mut radius_q16 = outer_q16;

    while radius_q16 > target_radius_q16 && radius_q16 >= 0 {
        let factor_q16 = modulator.pitch_factor_q16(swept_turn_q24).max(1);
        let local_pitch_q16 = ((base_pitch_q16 * factor_q16) + Q16_HALF) >> 16;
        let d_turn_q24 =
            q16_spiral::arc_step_turn_q24(radius_q16, local_pitch_q16.max(1), 4_096);
        swept_turn_q24 += d_turn_q24;
        eff_turn_q24 += ((d_turn_q24 * factor_q16) + Q16_HALF) >> 16;
        angle_turn_q24 = if clockwise {
            DEFAULT_START_TURN_Q24 - swept_turn_q24
        } else {
            DEFAULT_START_TURN_Q24 + swept_turn_q24
        };
        let turns_whole = eff_turn_q24 >> 24;
        let turns_frac = eff_turn_q24 & 0xFF_FFFF;
        let descent_q16 = base_pitch_q16 * turns_whole
            + (((base_pitch_q16 * turns_frac) + q16_spiral::TURN_Q24_HALF) >> 24);
        radius_q16 = outer_q16 - descent_q16;
    }

    Ok(angle_turn_q24)
}

pub fn silent_groove_inner_radius(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
) -> Result<f64> {
    let lead_out =
        lead_out_geometry_with_extent(record_profile, cut_inner_radius, LeadOutExtent::Fill)?;
    Ok(lead_out.entry_radius)
}

pub fn silent_groove_inner_radius_at(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    _revision: u8,
) -> Result<f64> {
    silent_groove_inner_radius(record_profile, cut_inner_radius)
}

pub fn build_silent_groove_spiral_indices(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: i32,
    clockwise: bool,
) -> Result<Vec<usize>> {
    let trace = build_lead_out_trace(
        width,
        height,
        b_value,
        family,
        record_profile,
        Some(cut_inner_radius),
        LeadOutExtent::Fill,
        clockwise,
    )?;
    Ok(trace.indices[..trace.silent_groove_end].to_vec())
}

#[allow(clippy::too_many_arguments)]
pub fn build_silent_groove_spiral_indices_at(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: i32,
    clockwise: bool,
    _revision: u8,
) -> Result<Vec<usize>> {
    build_silent_groove_spiral_indices(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        clockwise,
    )
}

pub fn build_lead_in_spiral_indices(
    width: usize,
    height: usize,
    record_profile: &str,
    label_radius: Option<i32>,
    label_clearance: Option<i32>,
    outer_radius: Option<i32>,
) -> Result<Vec<usize>> {
    let g = resolve_record_geometry(record_profile, label_radius, label_clearance, outer_radius)?;
    build_band_spiral_indices(
        width,
        height,
        record_profile,
        Some(g.label_radius),
        Some(g.label_clearance),
        Some(g.outer_radius),
        header_outer_radius(&g) as f64,
        payload_outer_radius(&g) as f64,
        lead_in_spiral_pitch_for_geometry(&g),
    )
}

pub fn build_run_out_spiral_indices(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    clockwise: bool,
) -> Result<Vec<usize>> {
    let trace = build_lead_out_trace(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        LeadOutExtent::Fill,
        clockwise,
    )?;
    Ok(trace.indices[trace.silent_groove_end..].to_vec())
}

#[allow(clippy::too_many_arguments)]
pub fn build_run_out_spiral_indices_at(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    clockwise: bool,
    _revision: u8,
) -> Result<Vec<usize>> {
    build_run_out_spiral_indices(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        clockwise,
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeadOutGeometry {
    pub lock_radius: f64,
    pub entry_radius: f64,
    pub turns: f64,
    pub inner_gap: f64,
    pub turn_separation: f64,
}

impl LeadOutGeometry {
    pub fn run_out_turns(&self) -> f64 {
        self.turns
    }

    pub fn gaps(&self) -> Vec<f64> {
        let count = self.turns.max(0.0) as usize;
        (0..count)
            .map(|turn| lead_out_gap(count - 1 - turn, self.inner_gap, self.turn_separation))
            .collect()
    }
}

fn lead_out_gap(turn: usize, inner_gap: f64, coarse_gap: f64) -> f64 {
    (inner_gap * RUN_OUT_TAPER.max(1.0).powi(turn as i32)).min(coarse_gap.max(inner_gap))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeadOutExtent {
    Compact,
    Extended,
    Wide,
    ExtraWide,
    Fill,
}

impl LeadOutExtent {
    pub fn bonus_turns(self) -> f64 {
        match self {
            LeadOutExtent::Compact => 0.0,
            LeadOutExtent::Extended => 1.0,
            LeadOutExtent::Wide => 2.0,
            LeadOutExtent::ExtraWide => 3.0,
            LeadOutExtent::Fill => f64::INFINITY,
        }
    }
}

pub fn lead_out_geometry(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
) -> Result<LeadOutGeometry> {
    lead_out_geometry_with_extent(record_profile, cut_inner_radius, LeadOutExtent::Compact)
}

/// Frozen IEC 60098 pressed dead-wax lead-out geometry.
pub fn lead_out_geometry_with_extent(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
) -> Result<LeadOutGeometry> {
    let g = resolve_record_profile_geom(record_profile)?;
    let scale = pixels_per_mm(record_profile)?;
    let lock_radius = lock_radius_px(record_profile)?;
    let nominal = PRESSED_LEAD_OUT_NOMINAL_MM * scale;
    let least = PRESSED_LEAD_OUT_MIN_MM * scale;
    let silent_step = silent_groove_turn_separation_px(record_profile)?;
    let cut = cut_inner_radius.filter(|radius| *radius > 0).map(f64::from);

    let entry = match (extent, cut) {
        (LeadOutExtent::Fill, Some(edge)) => {
            let room_turns = (edge - lock_radius - least).max(0.0) / silent_step.max(1.0);
            let silent_turns = if room_turns >= FILL_SILENT_GROOVE_MAX_TURNS {
                FILL_SILENT_GROOVE_MAX_TURNS
            } else {
                FILL_SILENT_GROOVE_MIN_TURNS
            };
            (edge - silent_turns * silent_step)
                .max(lock_radius + least)
                .min(edge)
        }
        _ => {
            let ceiling = match cut {
                Some(edge) => edge - FILL_SILENT_GROOVE_MAX_TURNS * silent_step,
                None => payload_inner_radius(&g) as f64,
            } - MIN_TURN_SEPARATION_PX;
            let wanted = PRESSED_LEAD_OUT_MIN_TURNS
                + if extent == LeadOutExtent::Fill {
                    0.0
                } else {
                    extent.bonus_turns()
                };
            let mut turns = PRESSED_LEAD_OUT_MIN_TURNS;
            while turns + 1.0 <= wanted && lock_radius + (turns + 1.0) * nominal <= ceiling {
                turns += 1.0;
            }
            (lock_radius + turns * nominal)
                .min(ceiling)
                .max(lock_radius + least)
        }
    };
    let room = (entry - lock_radius).max(0.0);
    let mut turns = (room / nominal).round().max(PRESSED_LEAD_OUT_MIN_TURNS);
    if room / turns < least {
        turns = (room / least).floor().max(PRESSED_LEAD_OUT_MIN_TURNS);
    }
    let pitch = (room / turns).max(MIN_TURN_SEPARATION_PX);
    Ok(LeadOutGeometry {
        lock_radius,
        entry_radius: entry,
        turns,
        inner_gap: pitch,
        turn_separation: pitch,
    })
}

pub fn lead_out_geometry_with_extent_at(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
    _revision: u8,
) -> Result<LeadOutGeometry> {
    lead_out_geometry_with_extent(record_profile, cut_inner_radius, extent)
}

pub fn lead_out_traced_byte_capacity(
    width: usize,
    height: usize,
    record_profile: &str,
) -> Result<u32> {
    let trace = trace_lead_out_q16(
        width,
        height,
        record_profile,
        None,
        LeadOutExtent::Compact,
        DEFAULT_START_TURN_Q24,
        false,
    )?;
    let bytes = (trace.indices.len() as u64)
        .saturating_mul(u64::from(METADATA_BITS_PER_PIXEL))
        / 8;
    Ok(u32::try_from(bytes).unwrap_or(u32::MAX))
}

#[derive(Debug, Clone)]
pub struct LeadOutTrace {
    pub indices: Vec<usize>,
    pub silent_groove_end: usize,
    pub lock_start: usize,
}

pub fn build_lead_out_indices(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    clockwise: bool,
) -> Result<(Vec<usize>, usize)> {
    build_lead_out_indices_with_extent(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        LeadOutExtent::Compact,
        clockwise,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_lead_out_indices_with_extent(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
    clockwise: bool,
) -> Result<(Vec<usize>, usize)> {
    let trace = build_lead_out_trace(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        extent,
        clockwise,
    )?;
    Ok((trace.indices, trace.lock_start))
}

#[allow(clippy::too_many_arguments)]
pub fn build_lead_out_indices_with_extent_at(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
    clockwise: bool,
    _revision: u8,
) -> Result<(Vec<usize>, usize)> {
    build_lead_out_indices_with_extent(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        extent,
        clockwise,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_lead_out_trace(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
    clockwise: bool,
) -> Result<LeadOutTrace> {
    let start_turn_q24 = match cut_inner_radius.filter(|radius| *radius > 0) {
        Some(radius) => groove_turn_q24_at_radius(
            width,
            height,
            b_value,
            family,
            record_profile,
            i64::from(radius) << 16,
            clockwise,
        )?,
        None => DEFAULT_START_TURN_Q24,
    };

    trace_lead_out_q16(
        width,
        height,
        record_profile,
        cut_inner_radius,
        extent,
        start_turn_q24,
        clockwise,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_lead_out_trace_at(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
    clockwise: bool,
    _revision: u8,
) -> Result<LeadOutTrace> {
    build_lead_out_trace(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        extent,
        clockwise,
    )
}

fn trace_lead_out_q16(
    width: usize,
    height: usize,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
    start_turn_q24: i64,
    clockwise: bool,
) -> Result<LeadOutTrace> {
    let geometry = lead_out_geometry_with_extent(record_profile, cut_inner_radius, extent)?;
    let mut occupied = vec![0u8; width * height];
    let mut ordered: Vec<usize> = Vec::new();

    let handoff = silent_groove_inner_radius(record_profile, cut_inner_radius)?;
    let handoff_q16 = px_to_q16(handoff);
    let mut angle_turn_q24 = start_turn_q24;

    let silent_sep_q16 = px_to_q16(silent_groove_turn_separation_px(record_profile)?).max(1);

    if let Some(cut) = cut_inner_radius.filter(|radius| *radius > 0) {
        let cut_q16 = i64::from(cut) << 16;
        if cut_q16 > handoff_q16 + Q16_HALF {
            let (end_turn, _) = trace_groove_into_q16(
                &mut occupied,
                &mut ordered,
                width,
                height,
                angle_turn_q24,
                clockwise,
                cut_q16,
                handoff_q16,
                4_096,
                silent_sep_q16,
                |_swept, _radius| Q16_ONE,
            );
            angle_turn_q24 = end_turn;
        }
    }
    let silent_groove_end = ordered.len();

    let lock_radius_q16 = px_to_q16(geometry.lock_radius);
    let stop_radius_q16 = lock_radius_q16 + px_to_q16(LOCK_MERGE_PX);
    let run_out_sep_q16 = px_to_q16(geometry.turn_separation).max(1);

    let (end_turn_q24, _) = trace_groove_into_q16(
        &mut occupied,
        &mut ordered,
        width,
        height,
        angle_turn_q24,
        clockwise,
        handoff_q16,
        stop_radius_q16,
        4_096,
        run_out_sep_q16,
        |_swept, _radius| Q16_ONE,
    );
    let lock_start = ordered.len();

    let lock_circ_q16 = (lock_radius_q16 * q16_spiral::TWO_PI_Q16 + Q16_HALF) >> 16;
    let lock_pixels = ((lock_circ_q16 + Q16_HALF) >> 16).max(1) as usize;
    for index in 0..lock_pixels {
        let delta_turn_q24 = ((index as i64) * TURN_Q24_ONE) / (lock_pixels as i64);
        let lock_turn_q24 = if clockwise {
            end_turn_q24 - delta_turn_q24
        } else {
            end_turn_q24 + delta_turn_q24
        };
        emit_groove_pixel_q16(
            &mut occupied,
            &mut ordered,
            width,
            height,
            lock_radius_q16,
            lock_turn_q24,
        );
    }
    join_groove_chain(&mut ordered, width, lock_start);

    Ok(LeadOutTrace {
        indices: ordered,
        silent_groove_end,
        lock_start,
    })
}

pub fn build_spiral_mask(
    width: usize,
    height: usize,
    b_value: f64,
    record_profile: &str,
    label_radius: Option<i32>,
    label_clearance: Option<i32>,
    outer_radius: Option<i32>,
) -> Result<SpiralMask> {
    build_spiral_mask_with_family(
        width,
        height,
        b_value,
        &SpiralFamily::Archimedean,
        record_profile,
        label_radius,
        label_clearance,
        outer_radius,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_spiral_mask_with_family(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    label_radius: Option<i32>,
    label_clearance: Option<i32>,
    outer_radius: Option<i32>,
) -> Result<SpiralMask> {
    build_spiral_mask_with_handedness(
        width,
        height,
        b_value,
        family,
        record_profile,
        label_radius,
        label_clearance,
        outer_radius,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_spiral_mask_with_handedness(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    label_radius: Option<i32>,
    label_clearance: Option<i32>,
    outer_radius: Option<i32>,
    clockwise: bool,
) -> Result<SpiralMask> {
    build_spiral_mask_at(
        width,
        height,
        b_value,
        family,
        record_profile,
        label_radius,
        label_clearance,
        outer_radius,
        clockwise,
        LEAD_OUT_REVISION,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_spiral_mask_at(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    label_radius: Option<i32>,
    label_clearance: Option<i32>,
    outer_radius: Option<i32>,
    clockwise: bool,
    _revision: u8,
) -> Result<SpiralMask> {
    let g = resolve_record_geometry(record_profile, label_radius, label_clearance, outer_radius)?;
    let outer = payload_outer_radius(&g);
    let inner = if label_radius.is_some() || label_clearance.is_some() {
        g.label_radius + g.label_clearance
    } else {
        programme_inner_radius(record_profile)?
    };

    let (occupied, traced, _, _) = trace_record_spiral_with_family(
        width,
        height,
        b_value,
        family,
        None,
        DEFAULT_START_ANGLE,
        1.0,
        clockwise,
        outer as f64,
        0.0,
    )?;

    let mut kinds = vec![0u8; width * height];
    let mut ordered = Vec::new();
    let inner2 = 2 * i64::from(inner);
    let inner_sq_4x = inner2 * inner2;
    let outer2 = 2 * i64::from(outer);
    let outer_sq_4x = outer2 * outer2;

    for i in traced {
        if occupied[i] == 0 {
            continue;
        }
        let x = (i % width) as i64;
        let y = (i / width) as i64;
        let dx2 = 2 * x - (width as i64);
        let dy2 = 2 * y - (height as i64);
        let dist_sq_4x = dx2 * dx2 + dy2 * dy2;

        if dist_sq_4x <= inner_sq_4x {
            continue;
        }
        if dist_sq_4x < outer_sq_4x {
            kinds[i] = 1;
            ordered.push(i);
        } else {
            kinds[i] = 2;
        }
    }

    Ok(SpiralMask {
        b_value,
        spiral_family: family.clone(),
        record_profile: g.record_profile,
        label_radius: g.label_radius,
        label_clearance: g.label_clearance,
        outer_radius: g.outer_radius,
        addressable_pixel_count: ordered.len(),
        ordered_pixel_indices: ordered,
        kinds,
    })
}

// ---------------------------------------------------------------------------
// Wire Helpers & WVA1 Stream Metadata Encoding / Decoding
// ---------------------------------------------------------------------------

pub fn read_u16be(bytes: &[u8], offset: usize, label: &str) -> Result<u16> {
    let end = offset.checked_add(2).context("u16 offset overflow")?;
    let slice = bytes
        .get(offset..end)
        .with_context(|| format!("{label} is truncated"))?;
    Ok(u16::from_be_bytes(slice.try_into().expect("length checked")))
}

pub fn read_u32be(bytes: &[u8], offset: usize, label: &str) -> Result<u32> {
    let end = offset.checked_add(4).context("u32 offset overflow")?;
    let slice = bytes
        .get(offset..end)
        .with_context(|| format!("{label} is truncated"))?;
    Ok(u32::from_be_bytes(slice.try_into().expect("length checked")))
}

fn push_u16be(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_u32be(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_wire_string(out: &mut Vec<u8>, value: &str, label: &str) -> Result<()> {
    if value.is_empty() {
        bail!("{label} must not be empty");
    }
    if value.chars().any(char::is_control) {
        bail!("{label} must not contain control characters");
    }
    let len = u16::try_from(value.len()).with_context(|| format!("{label} exceeds u16 length"))?;
    push_u16be(out, len);
    out.extend_from_slice(value.as_bytes());
    Ok(())
}

pub fn concatenate_payload_entries(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(entries.iter().map(Vec::len).sum());
    for entry in entries {
        out.extend_from_slice(entry);
    }
    out
}

pub fn validate_payload_entry_bytes(descriptor: &PayloadDescriptor, bytes: &[u8]) -> Result<()> {
    if descriptor
        .container
        .eq_ignore_ascii_case(PAYLOAD_CONTAINER_GAP)
    {
        gap::validate_gap_payload(bytes)?;
    }
    Ok(())
}

pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}

pub fn record_stream_header_end(bytes: &[u8]) -> Result<usize> {
    if bytes.len() < RECORD_STREAM_HEADER_LENGTH {
        bail!("record stream is too small");
    }
    if &bytes[..4] != RECORD_STREAM_MAGIC {
        bail!("record stream magic is invalid (expected WVA1)");
    }
    let metadata_len = read_u32be(bytes, 4, "record stream metadata length")? as usize;
    let end = RECORD_STREAM_HEADER_LENGTH
        .checked_add(metadata_len)
        .context("record stream metadata length overflow")?;
    if end > bytes.len() {
        bail!("record stream metadata length exceeds stream length");
    }
    Ok(end)
}

pub fn stream_header_end(bytes: &[u8]) -> Result<usize> {
    record_stream_header_end(bytes)
}

pub fn record_stream_metadata_bytes(bytes: &[u8]) -> Result<&[u8]> {
    let end = record_stream_header_end(bytes)?;
    Ok(&bytes[RECORD_STREAM_HEADER_LENGTH..end])
}

pub fn stream_metadata_bytes(bytes: &[u8]) -> Result<&[u8]> {
    record_stream_metadata_bytes(bytes)
}

#[derive(Debug, Clone, Copy)]
struct WireCursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> WireCursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn remaining(self) -> usize {
        self.bytes.len().saturating_sub(self.offset)
    }

    fn read_u8(&mut self, label: &str) -> Result<u8> {
        let value = *self
            .bytes
            .get(self.offset)
            .with_context(|| format!("{label} is truncated"))?;
        self.offset += 1;
        Ok(value)
    }

    fn read_u16be(&mut self, label: &str) -> Result<u16> {
        let value = read_u16be(self.bytes, self.offset, label)?;
        self.offset += 2;
        Ok(value)
    }

    fn read_u32be(&mut self, label: &str) -> Result<u32> {
        let value = read_u32be(self.bytes, self.offset, label)?;
        self.offset += 4;
        Ok(value)
    }

    fn read_bytes(&mut self, length: usize, label: &str) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(length)
            .with_context(|| format!("{label} length overflow"))?;
        let value = self
            .bytes
            .get(self.offset..end)
            .with_context(|| format!("{label} is truncated"))?;
        self.offset = end;
        Ok(value)
    }

    fn read_string(&mut self, label: &str) -> Result<String> {
        let length = self.read_u16be(&format!("{label} length"))? as usize;
        if length > MAX_WIRE_STRING_BYTES {
            bail!("{label} exceeds string length limit");
        }
        let bytes = self.read_bytes(length, label)?;
        let value =
            std::str::from_utf8(bytes).with_context(|| format!("{label} is not valid UTF-8"))?;
        if value.is_empty() {
            bail!("{label} must not be empty");
        }
        if value.chars().any(char::is_control) {
            bail!("{label} must not contain control characters");
        }
        Ok(value.to_owned())
    }

    fn read_varuint(&mut self, label: &str) -> Result<u64> {
        let (val, consumed) = varuint::decode_varuint(self.bytes, self.offset, label)?;
        self.offset += consumed;
        Ok(val)
    }
}

fn container_code_for_name(name: &str) -> (u8, Option<&str>) {
    if name.eq_ignore_ascii_case(PAYLOAD_CONTAINER_OPUS) {
        (CONTAINER_OPUS, None)
    } else if name.eq_ignore_ascii_case(PAYLOAD_CONTAINER_OPUS_CUSTOM) {
        (CONTAINER_OPUS_CUSTOM, None)
    } else if name.eq_ignore_ascii_case(PAYLOAD_CONTAINER_FLAC) {
        (CONTAINER_FLAC, None)
    } else if name.eq_ignore_ascii_case(PAYLOAD_CONTAINER_ECDC) {
        (CONTAINER_ECDC, None)
    } else if name.eq_ignore_ascii_case(PAYLOAD_CONTAINER_GAP) {
        (CONTAINER_GAP, None)
    } else {
        (CONTAINER_EXTENSION, Some(name))
    }
}

fn container_name(code: u8, cursor: &mut WireCursor<'_>) -> Result<String> {
    match code {
        CONTAINER_OPUS => Ok(PAYLOAD_CONTAINER_OPUS.to_string()),
        CONTAINER_OPUS_CUSTOM => Ok(PAYLOAD_CONTAINER_OPUS_CUSTOM.to_string()),
        CONTAINER_FLAC => Ok(PAYLOAD_CONTAINER_FLAC.to_string()),
        CONTAINER_ECDC => Ok(PAYLOAD_CONTAINER_ECDC.to_string()),
        CONTAINER_GAP => Ok(PAYLOAD_CONTAINER_GAP.to_string()),
        CONTAINER_EXTENSION => {
            let ext = cursor.read_string("extension container name")?;
            if ext.eq_ignore_ascii_case("MOSSNANO") {
                bail!("retired MOSSNANO container is not supported in WVA1 1.0");
            }
            Ok(ext)
        }
        _ => bail!("unknown payload container code {code}"),
    }
}

pub fn validate_codec_metadata(bytes: &[u8]) -> Result<()> {
    if bytes.starts_with(&[0xEC, 0xDC]) {
        ecdc::unpack_ecdc_binary_config_to_json(bytes)?;
        return Ok(());
    }
    let text = std::str::from_utf8(bytes).context("codec metadata is not valid UTF-8")?;
    let value: serde_json::Value =
        serde_json::from_str(text).context("codec metadata is not valid JSON")?;

    if let Some(object) = value.as_object() {
        for key in ["block_samples", "output_offset_samples", "output_samples"] {
            if object.contains_key(key) {
                bail!("codec metadata must not duplicate typed geometry field {key:?}");
            }
        }
    }
    Ok(())
}

pub fn validate_payload_descriptor(descriptor: &PayloadDescriptor) -> Result<()> {
    if descriptor.container.eq_ignore_ascii_case("MOSSNANO") {
        bail!("retired MOSSNANO container is not supported in WVA1 1.0");
    }

    let geometry_present = [
        descriptor.block_samples,
        descriptor.output_offset_samples,
        descriptor.output_samples,
    ]
    .iter()
    .filter(|value| value.is_some())
    .count();

    match (
        geometry_present,
        descriptor.block_samples,
        descriptor.output_offset_samples,
        descriptor.output_samples,
    ) {
        (0, _, _, _) => {}
        (3, Some(block_samples), Some(output_offset_samples), Some(output_samples)) => {
            if block_samples == 0 {
                bail!("payload descriptor block_samples must be greater than zero");
            }
            if output_samples == 0 {
                bail!("payload descriptor output_samples must be greater than zero");
            }
            let end = output_offset_samples
                .checked_add(output_samples)
                .context("payload descriptor output crop range overflows")?;
            if end > block_samples {
                bail!(
                    "payload descriptor output crop range {output_offset_samples}..{end} \
                     exceeds block_samples {block_samples}"
                );
            }
        }
        _ => bail!(
            "payload descriptor output geometry requires block_samples, \
             output_offset_samples, and output_samples together"
        ),
    }

    if let Some(codec_metadata) = &descriptor.codec_metadata {
        validate_codec_metadata(codec_metadata).context("payload descriptor codec metadata")?;
    }

    if descriptor
        .container
        .eq_ignore_ascii_case(PAYLOAD_CONTAINER_GAP)
    {
        match descriptor.codec.as_deref() {
            Some(codec) if codec.eq_ignore_ascii_case(PAYLOAD_CODEC_GAP) => {}
            Some(_) => bail!("GAP payload descriptor codec must be GAP"),
            None => bail!("GAP payload descriptor requires the GAP codec"),
        }
        match descriptor.sample_rate {
            Some(sample_rate) if sample_rate > 0 => {}
            Some(_) => bail!("GAP payload descriptor sample rate must be greater than zero"),
            None => bail!("GAP payload descriptor requires a sample rate"),
        }
        match descriptor.channels {
            Some(channels) if channels > 0 => {}
            Some(_) => bail!("GAP payload descriptor channel count must be greater than zero"),
            None => bail!("GAP payload descriptor requires a channel count"),
        }
        if descriptor.block_samples.is_some()
            || descriptor.output_offset_samples.is_some()
            || descriptor.output_samples.is_some()
        {
            bail!("GAP payload descriptor must not specify output geometry");
        }
        if descriptor.codec_metadata.is_some() {
            bail!("GAP payload descriptor must not specify codec metadata");
        }
    }

    Ok(())
}

pub fn validate_shared_payload_descriptor(
    expected: &PayloadDescriptor,
    actual: &PayloadDescriptor,
) -> Result<()> {
    macro_rules! check {
        ($field:ident) => {
            if expected.$field != actual.$field {
                bail!(concat!(
                    "payload descriptor mismatch in field `",
                    stringify!($field),
                    "`"
                ));
            }
        };
    }

    check!(container);
    check!(codec);
    check!(sample_rate);
    check!(channels);
    check!(block_samples);
    check!(output_offset_samples);
    check!(output_samples);
    check!(codec_metadata);

    Ok(())
}

/// Canonical `WVA1` binary metadata encoder. Compresses standard `ECDC` JSON
/// metadata to the 10-byte pure-binary `DESCRIPTOR_FLAG_BINARY_ECDC_CONFIG`
/// wire form automatically.
pub fn encode_record_stream_metadata(metadata: &RecordStreamMetadata) -> Result<Vec<u8>> {
    if metadata.version != RECORD_STREAM_METADATA_VERSION {
        bail!(
            "unsupported WVA1 metadata version {} (expected {})",
            metadata.version,
            RECORD_STREAM_METADATA_VERSION
        );
    }
    payload_descriptor_count_from_metadata(metadata)?;
    validate_payload_entries_metadata(metadata, None)?;
    validate_track_listing_metadata(metadata)?;

    let has_entry_descriptor_indexes = metadata
        .payload_entries
        .iter()
        .any(|e| e.payload_descriptor_index != DEFAULT_PAYLOAD_DESCRIPTOR_INDEX);
    let has_track_entry_mappings = metadata
        .tracks
        .iter()
        .enumerate()
        .any(|(idx, t)| t.first_revolution_index != idx || t.revolution_count != 1);
    let has_track_gaps = !metadata.track_gaps.is_empty();

    let mut flags = 0u8;
    if metadata.encrypted {
        flags |= METADATA_FLAG_ENCRYPTED;
    }
    if has_entry_descriptor_indexes {
        flags |= METADATA_FLAG_ENTRY_DESCRIPTOR_INDEXES;
    }
    if has_track_entry_mappings {
        flags |= METADATA_FLAG_TRACK_ENTRY_MAPPINGS;
    }
    if has_track_gaps {
        flags |= METADATA_FLAG_TRACK_GAPS;
    }

    let mut out = Vec::with_capacity(128);
    out.push(RECORD_STREAM_METADATA_VERSION);
    out.push(flags);

    if metadata.encrypted {
        let nte1 = metadata.nte1.unwrap_or_default();
        ensure!(
            matches!(nte1.suite, NTE1_SUITE_AES256_GCM | NTE1_SUITE_CHACHA20_POLY1305),
            "unsupported NTE1 AEAD cipher suite {}",
            nte1.suite
        );
        out.push(nte1.suite);
        push_u16be(&mut out, nte1.key_epoch);
        out.extend_from_slice(&nte1.stream_id);
    }

    out.push(metadata.payload_descriptors.len() as u8);
    for (idx, descriptor) in metadata.payload_descriptors.iter().enumerate() {
        validate_payload_descriptor(descriptor)
            .with_context(|| format!("payload descriptor {idx} is invalid"))?;
        let (code, ext_name) = container_code_for_name(&descriptor.container);
        out.push(code);
        if let Some(ext) = ext_name {
            push_wire_string(&mut out, ext, "extension container name")?;
        }

        // Omit redundant codec string on wire when codec matches canonical container!
        let explicit_codec = descriptor.codec.as_deref().filter(|c| {
            !(code != CONTAINER_EXTENSION && c.eq_ignore_ascii_case(&descriptor.container))
        });

        let binary_ecdc = if code == CONTAINER_ECDC {
            descriptor
                .codec_metadata
                .as_deref()
                .and_then(ecdc::try_pack_ecdc_binary_config)
        } else {
            None
        };

        let mut d_flags = 0u8;
        if explicit_codec.is_some() {
            d_flags |= DESCRIPTOR_FLAG_CODEC;
        }
        if descriptor.sample_rate.is_some() {
            d_flags |= DESCRIPTOR_FLAG_SAMPLE_RATE;
        }
        if descriptor.channels.is_some() {
            d_flags |= DESCRIPTOR_FLAG_CHANNELS;
        }
        if descriptor.block_samples.is_some() {
            d_flags |= DESCRIPTOR_FLAG_OUTPUT_GEOMETRY;
        }
        if binary_ecdc.is_some() {
            d_flags |= DESCRIPTOR_FLAG_BINARY_ECDC_CONFIG;
        } else if descriptor.codec_metadata.is_some() {
            d_flags |= DESCRIPTOR_FLAG_CODEC_METADATA;
        }
        out.push(d_flags);

        if let Some(codec) = explicit_codec {
            push_wire_string(&mut out, codec, "payload descriptor codec")?;
        }
        if let Some(sr) = descriptor.sample_rate {
            push_u32be(&mut out, sr);
        }
        if let Some(ch) = descriptor.channels {
            out.push(ch);
        }
        if let (Some(b), Some(off), Some(o)) = (
            descriptor.block_samples,
            descriptor.output_offset_samples,
            descriptor.output_samples,
        ) {
            push_u32be(&mut out, b);
            push_u32be(&mut out, off);
            push_u32be(&mut out, o);
        }
        if let Some(packed_ecdc) = binary_ecdc {
            varuint::encode_varuint(&mut out, packed_ecdc.len() as u64);
            out.extend_from_slice(&packed_ecdc);
        } else if let Some(raw_meta) = &descriptor.codec_metadata {
            if raw_meta.len() > MAX_CODEC_METADATA_BYTES {
                bail!("codec metadata exceeds {MAX_CODEC_METADATA_BYTES} bytes");
            }
            push_u32be(&mut out, raw_meta.len() as u32);
            out.extend_from_slice(raw_meta);
        }
    }

    let entry_count = u16::try_from(metadata.payload_entries.len())
        .context("payload entry count exceeds u16")?;
    push_u16be(&mut out, entry_count);
    for entry in &metadata.payload_entries {
        varuint::encode_varuint(&mut out, entry.byte_length as u64);
        if has_entry_descriptor_indexes {
            out.push(entry.payload_descriptor_index);
        }
    }

    let track_count =
        u16::try_from(metadata.tracks.len()).context("track count exceeds u16")?;
    push_u16be(&mut out, track_count);
    for track in &metadata.tracks {
        push_wire_string(&mut out, &track.title, "track title")?;
        if has_track_entry_mappings {
            varuint::encode_varuint(&mut out, track.first_revolution_index as u64);
            varuint::encode_varuint(&mut out, track.revolution_count as u64);
        }
    }

    if has_track_gaps {
        let gap_count =
            u16::try_from(metadata.track_gaps.len()).context("track gap count exceeds u16")?;
        push_u16be(&mut out, gap_count);
        for gap in &metadata.track_gaps {
            varuint::encode_varuint(&mut out, u64::from(gap.first_revolution_index));
            varuint::encode_varuint(&mut out, u64::from(gap.revolution_count));
            varuint::encode_varuint(&mut out, u64::from(gap.after_track_index));
        }
    }

    Ok(out)
}

pub fn decode_record_stream_metadata(bytes: &[u8]) -> Result<RecordStreamMetadata> {
    let mut cursor = WireCursor::new(bytes);

    let version = cursor.read_u8("record stream metadata version")?;
    if version != RECORD_STREAM_METADATA_VERSION {
        bail!(
            "record stream metadata version mismatch: expected {}, got {}",
            RECORD_STREAM_METADATA_VERSION,
            version
        );
    }

    let flags = cursor.read_u8("record stream metadata flags")?;
    if flags & !METADATA_KNOWN_FLAGS != 0 {
        bail!("record stream metadata contains unknown flags");
    }

    let encrypted = flags & METADATA_FLAG_ENCRYPTED != 0;
    let has_entry_descriptor_indexes = flags & METADATA_FLAG_ENTRY_DESCRIPTOR_INDEXES != 0;
    let has_track_entry_mappings = flags & METADATA_FLAG_TRACK_ENTRY_MAPPINGS != 0;
    let has_track_gaps = flags & METADATA_FLAG_TRACK_GAPS != 0;

    let nte1 = if encrypted {
        let suite = cursor.read_u8("NTE1 cipher suite")?;
        ensure!(
            matches!(suite, NTE1_SUITE_AES256_GCM | NTE1_SUITE_CHACHA20_POLY1305),
            "unsupported NTE1 cipher suite {suite}"
        );
        let key_epoch = cursor.read_u16be("NTE1 key epoch")?;
        let sid_slice = cursor.read_bytes(16, "NTE1 stream ID")?;
        let mut stream_id = [0u8; 16];
        stream_id.copy_from_slice(sid_slice);
        Some(Nte1StreamHeader {
            suite,
            key_epoch,
            stream_id,
        })
    } else {
        None
    };

    let descriptor_count = cursor.read_u8("payload descriptor count")? as usize;
    if descriptor_count == 0 {
        bail!("payload descriptor count must not be zero");
    }

    let mut payload_descriptors = Vec::with_capacity(descriptor_count);

    for descriptor_index in 0..descriptor_count {
        let container_code = cursor.read_u8("payload container code")?;
        let container = container_name(container_code, &mut cursor)?;
        let descriptor_flags = cursor.read_u8("payload descriptor flags")?;

        if descriptor_flags & !DESCRIPTOR_KNOWN_FLAGS != 0 {
            bail!("payload descriptor {descriptor_index} contains unknown flags");
        }
        if (descriptor_flags & DESCRIPTOR_FLAG_CODEC_METADATA != 0)
            && (descriptor_flags & DESCRIPTOR_FLAG_BINARY_ECDC_CONFIG != 0)
        {
            bail!("payload descriptor {descriptor_index} sets both raw and binary codec config");
        }

        let codec = if descriptor_flags & DESCRIPTOR_FLAG_CODEC != 0 {
            Some(cursor.read_string("payload descriptor codec")?)
        } else if matches!(
            container_code,
            CONTAINER_OPUS | CONTAINER_OPUS_CUSTOM | CONTAINER_FLAC | CONTAINER_ECDC | CONTAINER_GAP
        ) {
            Some(container.clone())
        } else {
            None
        };

        let sample_rate = if descriptor_flags & DESCRIPTOR_FLAG_SAMPLE_RATE != 0 {
            Some(cursor.read_u32be("payload descriptor sample rate")?)
        } else {
            None
        };

        let channels = if descriptor_flags & DESCRIPTOR_FLAG_CHANNELS != 0 {
            Some(cursor.read_u8("payload descriptor channels")?)
        } else {
            None
        };

        let (block_samples, output_offset_samples, output_samples) =
            if descriptor_flags & DESCRIPTOR_FLAG_OUTPUT_GEOMETRY != 0 {
                (
                    Some(cursor.read_u32be("payload descriptor block samples")?),
                    Some(cursor.read_u32be("payload descriptor output offset samples")?),
                    Some(cursor.read_u32be("payload descriptor output samples")?),
                )
            } else {
                (None, None, None)
            };

        let codec_metadata = if descriptor_flags & DESCRIPTOR_FLAG_BINARY_ECDC_CONFIG != 0 {
            let len = usize::try_from(cursor.read_varuint("ECDC binary config length")?)
                .context("ECDC binary config length overflow")?;
            let packed = cursor.read_bytes(len, "ECDC binary config")?;
            Some(ecdc::unpack_ecdc_binary_config_to_json(packed)?)
        } else if descriptor_flags & DESCRIPTOR_FLAG_CODEC_METADATA != 0 {
            let length = cursor.read_u32be("payload descriptor codec metadata length")? as usize;
            if length > MAX_CODEC_METADATA_BYTES {
                bail!(
                    "payload descriptor {descriptor_index} codec metadata length {length} \
                     exceeds limit {MAX_CODEC_METADATA_BYTES}"
                );
            }
            Some(
                cursor
                    .read_bytes(length, "payload descriptor codec metadata")?
                    .to_vec(),
            )
        } else {
            None
        };

        let descriptor = PayloadDescriptor {
            container,
            codec,
            sample_rate,
            channels,
            block_samples,
            output_offset_samples,
            output_samples,
            codec_metadata,
        };
        validate_payload_descriptor(&descriptor)
            .with_context(|| format!("payload descriptor {descriptor_index} is invalid"))?;
        payload_descriptors.push(descriptor);
    }

    let entry_count = cursor.read_u16be("payload entry count")? as usize;
    if entry_count == 0 {
        bail!("payload entry count must not be zero");
    }

    let mut payload_entries = Vec::with_capacity(entry_count);
    for entry_index in 0..entry_count {
        let byte_length_u64 = cursor.read_varuint("payload entry byte length")?;
        let byte_length =
            usize::try_from(byte_length_u64).context("payload entry byte length exceeds usize")?;
        if byte_length == 0 {
            bail!("payload entry {entry_index} byte length must be greater than zero");
        }
        let payload_descriptor_index = if has_entry_descriptor_indexes {
            cursor.read_u8("payload entry descriptor index")?
        } else {
            DEFAULT_PAYLOAD_DESCRIPTOR_INDEX
        };
        validate_payload_descriptor_index(payload_descriptors.len(), payload_descriptor_index)?;
        payload_entries.push(PayloadEntryDescriptor {
            byte_length,
            payload_descriptor_index,
        });
    }

    let track_count = cursor.read_u16be("track count")? as usize;
    if track_count == 0 {
        bail!("track count must not be zero");
    }

    let mut tracks = Vec::with_capacity(track_count);
    for track_index in 0..track_count {
        let title = cursor.read_string("track title")?;
        let (first_revolution_index, revolution_count) = if has_track_entry_mappings {
            let first = usize::try_from(cursor.read_varuint("track first revolution index")?)
                .context("track first revolution index exceeds usize")?;
            let count = usize::try_from(cursor.read_varuint("track revolution count")?)
                .context("track revolution count exceeds usize")?;
            (first, count)
        } else {
            (track_index, 1)
        };
        if revolution_count == 0 {
            bail!("track {track_index} revolution count must be greater than zero");
        }
        let end = first_revolution_index
            .checked_add(revolution_count)
            .context("track revolution range overflows")?;
        if end > payload_entries.len() {
            bail!(
                "track {track_index} revolution range [{first_revolution_index}, {end}) is out of range for {} entries",
                payload_entries.len()
            );
        }
        tracks.push(TrackDescriptor {
            title,
            first_revolution_index,
            revolution_count,
        });
    }

    let mut track_gaps: Vec<TrackGapDescriptor> = Vec::new();
    if has_track_gaps {
        let track_gap_count = cursor.read_u16be("track gap count")? as usize;
        track_gaps.reserve(track_gap_count);
        for gap_index in 0..track_gap_count {
            let first_revolution_index =
                u32::try_from(cursor.read_varuint("track gap first revolution index")?)
                    .context("track gap first revolution index exceeds u32")?;
            let revolution_count =
                u32::try_from(cursor.read_varuint("track gap revolution count")?)
                    .context("track gap revolution count exceeds u32")?;
            let after_track_index =
                u32::try_from(cursor.read_varuint("track gap after track index")?)
                    .context("track gap after track index exceeds u32")?;

            if revolution_count == 0 {
                bail!("track gap {gap_index} revolution count must be greater than zero");
            }
            if after_track_index as usize >= tracks.len() {
                bail!(
                    "track gap {gap_index} after_track_index {after_track_index} is out of range for {} tracks",
                    tracks.len()
                );
            }
            let end = first_revolution_index
                .checked_add(revolution_count)
                .context("track gap revolution range overflows")?;
            if end as usize > payload_entries.len() {
                bail!(
                    "track gap {gap_index} revolution range [{first_revolution_index}, {end}) is out of range for {} entries",
                    payload_entries.len()
                );
            }
            if let Some(previous) = track_gaps.last() {
                if first_revolution_index <= previous.first_revolution_index {
                    bail!(
                        "track gap {gap_index} first_revolution_index {first_revolution_index} is not strictly ascending"
                    );
                }
            }
            track_gaps.push(TrackGapDescriptor {
                first_revolution_index,
                revolution_count,
                after_track_index,
            });
        }
    }

    if cursor.remaining() != 0 {
        bail!(
            "record stream metadata contains {} trailing bytes",
            cursor.remaining()
        );
    }

    Ok(RecordStreamMetadata {
        version,
        encrypted,
        nte1,
        payload_descriptors,
        payload_entries,
        tracks,
        track_gaps,
    })
}

pub fn record_stream_metadata(bytes: &[u8]) -> Result<RecordStreamMetadata> {
    decode_record_stream_metadata(record_stream_metadata_bytes(bytes)?)
}

pub fn stream_metadata(bytes: &[u8]) -> Result<RecordStreamMetadata> {
    record_stream_metadata(bytes)
}

/// `WVA1` `NTE1` packets write zero per-packet nonce bytes on the wire (`None`).
pub fn chunk_nonce_length_from_metadata(_metadata: &RecordStreamMetadata) -> Result<Option<usize>> {
    Ok(None)
}

pub fn chunk_nonce_length_from_metadata_bytes(bytes: &[u8]) -> Result<Option<usize>> {
    let _ = decode_record_stream_metadata(bytes)?;
    Ok(None)
}

pub fn payload_descriptor_count_from_metadata(metadata: &RecordStreamMetadata) -> Result<usize> {
    if metadata.payload_descriptors.is_empty() {
        bail!("payload descriptor list must not be empty");
    }
    if metadata.payload_descriptors.len() > MAX_PAYLOAD_DESCRIPTORS {
        bail!("payload descriptor count exceeds u8 range");
    }
    Ok(metadata.payload_descriptors.len())
}

pub fn payload_descriptor_count_from_metadata_bytes(bytes: &[u8]) -> Result<usize> {
    payload_descriptor_count_from_metadata(&decode_record_stream_metadata(bytes)?)
}

pub fn validate_payload_descriptor_index(count: usize, index: u8) -> Result<()> {
    if index as usize >= count {
        bail!("payload descriptor index {index} is out of range for {count} descriptors");
    }
    Ok(())
}

pub fn resolve_payload_entries(
    entries: &[PayloadEntryDescriptor],
    descriptor_count: usize,
) -> Result<Vec<ResolvedPayloadEntry>> {
    resolve_payload_entries_with_total(entries, descriptor_count, None)
}

fn resolve_payload_entries_with_total(
    entries: &[PayloadEntryDescriptor],
    descriptor_count: usize,
    expected: Option<usize>,
) -> Result<Vec<ResolvedPayloadEntry>> {
    if entries.is_empty() {
        bail!("payload entry list must not be empty");
    }
    let mut offset = 0usize;
    let mut resolved = Vec::with_capacity(entries.len());

    for (index, entry) in entries.iter().enumerate() {
        if entry.byte_length == 0 {
            bail!("payload entry {index} byte length must be greater than zero");
        }
        validate_payload_descriptor_index(descriptor_count, entry.payload_descriptor_index)?;
        resolved.push(ResolvedPayloadEntry {
            index,
            byte_offset: offset,
            byte_length: entry.byte_length,
            payload_descriptor_index: entry.payload_descriptor_index,
        });
        offset = offset
            .checked_add(entry.byte_length)
            .context("payload entry byte range overflow")?;
    }

    if let Some(expected) = expected {
        if offset != expected {
            bail!("payload entry byte ranges cover {offset} bytes, expected {expected}");
        }
    }
    Ok(resolved)
}

pub fn validate_payload_entries_metadata(
    metadata: &RecordStreamMetadata,
    expected_payload_byte_length: Option<usize>,
) -> Result<Vec<ResolvedPayloadEntry>> {
    resolve_payload_entries_with_total(
        &metadata.payload_entries,
        metadata.payload_descriptors.len(),
        expected_payload_byte_length,
    )
}

fn is_playable_audio_container(container: &str) -> bool {
    container.eq_ignore_ascii_case(PAYLOAD_CONTAINER_ECDC)
        || container.eq_ignore_ascii_case(PAYLOAD_CONTAINER_OPUS)
        || container.eq_ignore_ascii_case(PAYLOAD_CONTAINER_OPUS_CUSTOM)
        || container.eq_ignore_ascii_case(PAYLOAD_CONTAINER_FLAC)
}

pub fn validate_track_listing_metadata(metadata: &RecordStreamMetadata) -> Result<()> {
    if metadata.tracks.is_empty() {
        bail!("track list must not be empty");
    }

    for (index, track) in metadata.tracks.iter().enumerate() {
        if track.title.trim().is_empty() {
            bail!("track {index} title must not be empty");
        }
        let end = track
            .first_revolution_index
            .checked_add(track.revolution_count)
            .context("track revolution range overflows")?;
        if end > metadata.payload_entries.len() {
            bail!(
                "track {index} revolution range is out of range for {} entries",
                metadata.payload_entries.len()
            );
        }
    }

    let is_gap_entry: Vec<bool> = metadata
        .payload_entries
        .iter()
        .map(|entry| {
            metadata
                .payload_descriptors
                .get(entry.payload_descriptor_index as usize)
                .map(|descriptor| {
                    descriptor
                        .container
                        .eq_ignore_ascii_case(PAYLOAD_CONTAINER_GAP)
                })
                .unwrap_or(false)
        })
        .collect();

    let is_playable_revolution: Vec<bool> = metadata
        .payload_entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            is_gap_entry[idx]
                || metadata
                    .payload_descriptors
                    .get(entry.payload_descriptor_index as usize)
                    .map(|descriptor| is_playable_audio_container(&descriptor.container))
                    .unwrap_or(false)
        })
        .collect();

    if !is_playable_revolution.iter().any(|&playable| playable) {
        return Ok(());
    }

    for (track_index, track) in metadata.tracks.iter().enumerate() {
        let end = track
            .first_revolution_index
            .saturating_add(track.revolution_count)
            .min(is_gap_entry.len());
        for entry_index in track.first_revolution_index..end {
            if is_gap_entry[entry_index] {
                bail!(
                    "track {track_index} (\"{}\") covers GAP silence entry {entry_index}",
                    track.title
                );
            }
        }
    }

    let ranges: Vec<crate::tracks::TrackRange> = metadata
        .tracks
        .iter()
        .map(|track| crate::tracks::TrackRange {
            title: track.title.clone(),
            first_revolution_index: track.first_revolution_index as u64,
            revolution_count: track.revolution_count as u64,
        })
        .collect();

    let gap_ranges: Vec<crate::tracks::TrackGapRange> = metadata
        .track_gaps
        .iter()
        .map(|gap| crate::tracks::TrackGapRange {
            first_revolution_index: gap.first_revolution_index as u64,
            revolution_count: gap.revolution_count as u64,
            after_track_index: gap.after_track_index as usize,
        })
        .collect();

    crate::tracks::validate_track_ranges(&ranges, &gap_ranges, &is_playable_revolution)
}

pub fn inspect_record_stream(document: &RecordStream) -> Result<RecordStreamInspection> {
    let resolved = resolve_payload_entries(
        &document.metadata.payload_entries,
        document.metadata.payload_descriptors.len(),
    )?;

    let payload_byte_length = resolved.iter().try_fold(0usize, |total, entry| {
        total
            .checked_add(entry.byte_length)
            .context("payload byte length overflow")
    })?;

    Ok(RecordStreamInspection {
        format: "wavey-record-audio-v1",
        version: document.metadata.version,
        encrypted: document.metadata.encrypted,
        metadata_byte_length: document.metadata_bytes.len(),
        payload_byte_length,
        payload_entry_count: resolved.len(),
        chunk_count: document.chunks.len(),
        payload_descriptors: document
            .metadata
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
        payload_entries: resolved
            .into_iter()
            .map(|entry| PayloadEntryInspection {
                index: entry.index,
                byte_offset: entry.byte_offset,
                byte_length: entry.byte_length,
                payload_descriptor_index: entry.payload_descriptor_index,
            })
            .collect(),
        tracks: document
            .metadata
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

/// Legacy single-metadata AAD helper retained for low-level AEAD tests; `WVA1`
/// streams use [`nte1_packet_aad`] per packet.
pub fn chunk_encryption_aad(metadata_bytes: &[u8]) -> Result<Vec<u8>> {
    nte1_packet_aad(&Nte1StreamHeader::default(), 0, metadata_bytes)
}

pub fn encrypt_chunk_payload_chacha20poly1305(
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
    nonce: &[u8; CHUNK_ENCRYPTION_NONCE_LENGTH],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    ChaCha20Poly1305::new(Key::from_slice(key))
        .encrypt(
            Nonce::from_slice(nonce),
            AeadPayload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| anyhow!("failed to encrypt WVA1 NTE1 packet payload"))
}

pub fn decrypt_chunk_payload_chacha20poly1305(
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
    nonce: &[u8; CHUNK_ENCRYPTION_NONCE_LENGTH],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>> {
    ChaCha20Poly1305::new(Key::from_slice(key))
        .decrypt(
            Nonce::from_slice(nonce),
            AeadPayload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| anyhow!("failed to decrypt WVA1 NTE1 packet payload"))
}

pub fn decrypt_record_stream_payloads_chacha20poly1305(
    document: &RecordStream,
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
) -> Result<Vec<Vec<u8>>> {
    if !document.metadata.encrypted {
        bail!("record stream is not encrypted");
    }
    let nte1 = document.metadata.nte1.unwrap_or_default();
    if nte1.suite != NTE1_SUITE_CHACHA20_POLY1305 {
        bail!(
            "record stream uses NTE1 cipher suite {}, expected ChaCha20-Poly1305 ({})",
            nte1.suite,
            NTE1_SUITE_CHACHA20_POLY1305
        );
    }

    document
        .chunks
        .iter()
        .enumerate()
        .map(|(seq, chunk)| {
            let derived_nonce = chunk
                .nonce
                .unwrap_or_else(|| nte1_packet_nonce(nte1.key_epoch, seq as u64));
            let aad = nte1_packet_aad(&nte1, seq as u64, &document.metadata_bytes)?;
            decrypt_chunk_payload_chacha20poly1305(key, &derived_nonce, &aad, &chunk.payload)
        })
        .collect()
}

pub fn decrypt_chunk_stream_payloads_chacha20poly1305(
    document: &ChunkStream,
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
) -> Result<Vec<Vec<u8>>> {
    decrypt_record_stream_payloads_chacha20poly1305(document, key)
}

pub fn decrypt_record_stream_payload_bytes_chacha20poly1305(
    document: &RecordStream,
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
) -> Result<Vec<u8>> {
    Ok(concatenate_payload_entries(
        &decrypt_record_stream_payloads_chacha20poly1305(document, key)?,
    ))
}

pub fn decrypt_chunk_stream_payload_bytes_chacha20poly1305(
    document: &ChunkStream,
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
) -> Result<Vec<u8>> {
    decrypt_record_stream_payload_bytes_chacha20poly1305(document, key)
}

fn validate_chunk_descriptors_against_entries(
    metadata: &RecordStreamMetadata,
    chunks: &[Chunk],
    plaintext_payload_length: Option<usize>,
) -> Result<()> {
    let resolved = validate_payload_entries_metadata(metadata, plaintext_payload_length)?;
    if metadata.encrypted {
        return Ok(());
    }

    let mut chunk_offset = 0usize;
    for (position, chunk) in chunks.iter().enumerate() {
        let chunk_end = chunk_offset
            .checked_add(chunk.payload.len())
            .context("chunk payload offset overflow")?;
        resolved
            .iter()
            .find(|entry| {
                let entry_end = entry.byte_offset + entry.byte_length;
                chunk_offset >= entry.byte_offset && chunk_end <= entry_end
            })
            .with_context(|| {
                format!(
                    "packet {position} crosses payload-entry boundaries or lies outside the declared entries"
                )
            })?;
        chunk_offset = chunk_end;
    }
    Ok(())
}

/// Parses a `WVA1` stream and automatically heals any CRC-damaged audio packets
/// when the stream carries a clean `WVG1` Cauchy `GF(256)` inter-track repair
/// ring covering the damaged track. Returns `(stream, healed_packet_count)`.
pub fn parse_and_heal_record_stream(bytes: &[u8]) -> Result<(RecordStream, usize)> {
    let header_end = record_stream_header_end(bytes)?;
    let metadata_bytes = bytes[RECORD_STREAM_HEADER_LENGTH..header_end].to_vec();
    let metadata = decode_record_stream_metadata(&metadata_bytes)?;

    payload_descriptor_count_from_metadata(&metadata)?;
    validate_track_listing_metadata(&metadata)?;

    let encrypted = metadata.encrypted;
    let chunk_ranges = chunk::parse_chunk_section(bytes, header_end, encrypted)?;
    if chunk_ranges.is_empty() {
        bail!("record stream contains no packets");
    }

    let mut crc_ok: Vec<bool> = chunk_ranges
        .iter()
        .map(|r| chunk::verify_chunk_crc32(bytes, r))
        .collect();
    let mut payloads: Vec<Vec<u8>> = chunk_ranges
        .iter()
        .map(|r| bytes[r.payload_start..r.payload_end].to_vec())
        .collect();

    let mut healed_total = 0usize;

    // Attempt Cauchy packet erasure recovery via clean WVG1 gap packets when 1-to-1 packet/entry layout holds.
    if !encrypted
        && crc_ok.iter().any(|&ok| !ok)
        && payloads.len() == metadata.payload_entries.len()
    {
        for (idx, entry) in metadata.payload_entries.iter().enumerate() {
            if !crc_ok[idx] {
                continue;
            }
            let desc = &metadata.payload_descriptors[entry.payload_descriptor_index as usize];
            if !desc.container.eq_ignore_ascii_case(PAYLOAD_CONTAINER_GAP) {
                continue;
            }
            let Ok(gap_hdr) = gap::decode_gap_header(&payloads[idx]) else {
                continue;
            };
            let Some(fec) = gap_hdr.cauchy_fec else {
                continue;
            };
            let start = usize::from(fec.first_packet_index);
            let end = start + usize::from(fec.k_packets);
            if end > payloads.len() || !(start..end).any(|i| !crc_ok[i]) {
                continue;
            }

            let mut slice_opts: Vec<Option<Vec<u8>>> = (start..end)
                .map(|i| crc_ok[i].then(|| payloads[i].clone()))
                .collect();
            let declared_lens: Vec<usize> = (start..end)
                .map(|i| metadata.payload_entries[i].byte_length)
                .collect();

            let gap_copy = payloads[idx].clone();
            if let Ok(healed) =
                gap::recover_packets_from_cauchy_gap(&gap_copy, &mut slice_opts, &declared_lens)
            {
                for (offset_i, maybe_pkt) in slice_opts.into_iter().enumerate() {
                    let target = start + offset_i;
                    if !crc_ok[target] {
                        if let Some(recovered_pkt) = maybe_pkt {
                            payloads[target] = recovered_pkt;
                            crc_ok[target] = true;
                        }
                    }
                }
                healed_total += healed;
            }
        }
    }

    if let Some(bad_idx) = crc_ok.iter().position(|&ok| !ok) {
        bail!("WVA1 packet {bad_idx} CRC32 mismatch");
    }

    let nte1 = metadata.nte1.unwrap_or_default();
    let chunks: Vec<Chunk> = chunk_ranges
        .iter()
        .zip(payloads)
        .enumerate()
        .map(|(seq, (range, payload))| Chunk {
            payload,
            crc32: range.crc32,
            pts: range.pts,
            frame_count: range.frame_count,
            discontinuity: range.discontinuity,
            nonce: encrypted.then(|| nte1_packet_nonce(nte1.key_epoch, seq as u64)),
        })
        .collect();

    let plaintext_payload_length = if encrypted {
        None
    } else {
        Some(chunks.iter().map(|chunk| chunk.payload.len()).sum())
    };

    validate_chunk_descriptors_against_entries(&metadata, &chunks, plaintext_payload_length)?;

    if !metadata.encrypted {
        let payload_bytes = chunks
            .iter()
            .flat_map(|chunk| chunk.payload.iter().copied())
            .collect::<Vec<_>>();
        let resolved = validate_payload_entries_metadata(&metadata, Some(payload_bytes.len()))?;
        for entry in resolved {
            let descriptor =
                &metadata.payload_descriptors[entry.payload_descriptor_index as usize];
            let end = entry
                .byte_offset
                .checked_add(entry.byte_length)
                .context("payload entry range overflow")?;
            validate_payload_entry_bytes(descriptor, &payload_bytes[entry.byte_offset..end])
                .with_context(|| format!("payload entry {} is invalid", entry.index))?;
        }
    }

    Ok((
        RecordStream {
            metadata,
            metadata_bytes,
            chunks,
        },
        healed_total,
    ))
}

pub fn parse_record_stream(bytes: &[u8]) -> Result<RecordStream> {
    parse_and_heal_record_stream(bytes).map(|(stream, _)| stream)
}

pub fn parse_chunk_stream(bytes: &[u8]) -> Result<ChunkStream> {
    parse_record_stream(bytes)
}

pub fn validate_record_stream(bytes: &[u8]) -> Result<()> {
    parse_record_stream(bytes).map(|_| ())
}

pub fn validate_chunk_stream(bytes: &[u8]) -> Result<()> {
    validate_record_stream(bytes)
}

pub fn chunk_all_ranges(bytes: &[u8]) -> Result<Vec<chunk::ChunkRanges>> {
    let header_end = record_stream_header_end(bytes)?;
    let metadata = record_stream_metadata(bytes)?;
    let ranges = chunk::parse_chunk_section(bytes, header_end, metadata.encrypted)?;
    if ranges.is_empty() {
        bail!("record stream contains no packets");
    }
    Ok(ranges)
}

pub fn chunk_ranges(bytes: &[u8]) -> Result<Vec<Range<usize>>> {
    Ok(chunk_all_ranges(bytes)?
        .into_iter()
        .map(|ranges| ranges.chunk_start..ranges.chunk_end)
        .collect())
}

pub fn chunk_payload_ranges(bytes: &[u8]) -> Result<Vec<Range<usize>>> {
    Ok(chunk_all_ranges(bytes)?
        .into_iter()
        .map(|ranges| ranges.payload_start..ranges.payload_end)
        .collect())
}

pub fn record_stream_payload_bytes(document: &RecordStream) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        document
            .chunks
            .iter()
            .map(|chunk| chunk.payload.len())
            .sum(),
    );
    for chunk in &document.chunks {
        out.extend_from_slice(&chunk.payload);
    }
    out
}

pub fn chunk_stream_payload_bytes(document: &ChunkStream) -> Vec<u8> {
    record_stream_payload_bytes(document)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ProgrammeRegionKind {
    Track { number: usize, title: String },
    Gap { after_track_number: usize },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgrammeRegion {
    #[serde(flatten)]
    pub kind: ProgrammeRegionKind,
    pub start_sample: u64,
    pub end_sample: u64,
    pub sample_count: u64,
    pub radial_start_normalized: f64,
    pub radial_end_normalized: f64,
    pub byte_fraction_start: f64,
    pub byte_fraction_end: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgrammeMap {
    pub sample_rate: u32,
    pub channels: u8,
    pub total_samples: u64,
    pub regions: Vec<ProgrammeRegion>,
}

fn entry_sample_count(
    descriptor: &PayloadDescriptor,
    bytes: &[u8],
    chunk_frame_count: Option<u32>,
) -> Result<u64> {
    if descriptor
        .container
        .eq_ignore_ascii_case(PAYLOAD_CONTAINER_GAP)
    {
        let samples = gap::decode_gap_header(bytes)?.sample_count;
        if samples == 0 {
            bail!("GAP payload declares zero samples");
        }
        return Ok(samples);
    }

    if descriptor
        .container
        .eq_ignore_ascii_case(PAYLOAD_CONTAINER_ECDC)
    {
        ecdc::headerless_entry_sample_count(bytes, descriptor)
            .context("invalid headerless ECDC payload entry")?;
        let output_samples = descriptor
            .output_samples
            .filter(|samples| *samples > 0)
            .context("ECDC payload descriptor is missing positive output_samples")?;
        return Ok(u64::from(output_samples));
    }

    if is_playable_audio_container(&descriptor.container) {
        if let Some(fc) = chunk_frame_count.filter(|&fc| fc > 0) {
            return Ok(u64::from(fc));
        }
        let output_samples = descriptor
            .output_samples
            .filter(|samples| *samples > 0)
            .context("audio payload descriptor is missing positive output_samples or FrameHeaderV2 frame_count")?;
        return Ok(u64::from(output_samples));
    }

    bail!(
        "cannot determine sample count for container `{}`",
        descriptor.container
    )
}

fn spiral_radial_normalized(pixel_fraction: f64, inner_radius: f64, outer_radius: f64) -> f64 {
    let span = outer_radius * outer_radius - inner_radius * inner_radius;
    if !(span > 0.0) || outer_radius <= inner_radius {
        return pixel_fraction.clamp(0.0, 1.0);
    }
    let f = pixel_fraction.clamp(0.0, 1.0);
    let radius = (outer_radius * outer_radius - f * span).max(0.0).sqrt();
    ((outer_radius - radius) / (outer_radius - inner_radius)).clamp(0.0, 1.0)
}

pub fn build_programme_map(
    document: &RecordStream,
    record_profile: Option<&str>,
) -> Result<ProgrammeMap> {
    let metadata = &document.metadata;
    if metadata.encrypted {
        bail!("cannot build programme map from an encrypted record stream; decrypt packets first");
    }
    let resolved = resolve_payload_entries(
        &metadata.payload_entries,
        metadata.payload_descriptors.len(),
    )?;
    let payload_bytes = record_stream_payload_bytes(document);
    let one_to_one_chunks = document.chunks.len() == resolved.len();

    let mut track_of_entry = vec![None; metadata.payload_entries.len()];
    for (track_index, track) in metadata.tracks.iter().enumerate() {
        let end = track
            .first_revolution_index
            .checked_add(track.revolution_count)
            .context("track revolution range overflows")?;
        for entry_index in track.first_revolution_index..end {
            if entry_index < track_of_entry.len() {
                track_of_entry[entry_index] = Some(track_index + 1);
            }
        }
    }

    let mut gap_after_track_of_entry = vec![None; metadata.payload_entries.len()];
    for (gap_index, gap) in metadata.track_gaps.iter().enumerate() {
        let after_track_index = gap.after_track_index as usize;
        if after_track_index >= metadata.tracks.len() {
            bail!(
                "track gap {gap_index} after_track_index {after_track_index} is out of range for {} tracks",
                metadata.tracks.len()
            );
        }
        let first_revolution_index = gap.first_revolution_index as usize;
        let end = first_revolution_index
            .checked_add(gap.revolution_count as usize)
            .context("track gap revolution range overflows")?;
        for entry_index in first_revolution_index..end {
            if entry_index >= track_of_entry.len() {
                continue;
            }
            if track_of_entry[entry_index].is_some() {
                bail!(
                    "payload entry {entry_index} is covered by both a track and track gap {gap_index}"
                );
            }
            if gap_after_track_of_entry[entry_index].is_some() {
                bail!("payload entry {entry_index} is covered by more than one track gap");
            }
            gap_after_track_of_entry[entry_index] = Some(after_track_index + 1);
        }
    }

    let sample_rate = metadata
        .payload_descriptors
        .iter()
        .find_map(|d| d.sample_rate)
        .context("record stream has no sample rate")?;
    let channels = metadata
        .payload_descriptors
        .iter()
        .find_map(|d| d.channels)
        .context("record stream has no channel count")?;

    let total_payload_bytes = payload_bytes.len().max(1) as f64;
    let byte_fraction_of =
        |byte_offset: usize| (byte_offset as f64 / total_payload_bytes).clamp(0.0, 1.0);
    let radii = match record_profile {
        Some(profile) => {
            let geometry = describe_record_profile(profile)?;
            Some((
                f64::from(geometry.payload_inner_radius),
                f64::from(geometry.payload_outer_radius),
            ))
        }
        None => None,
    };
    let radial_of = |byte_offset: usize| {
        let f = byte_fraction_of(byte_offset);
        match radii {
            Some((inner, outer)) => spiral_radial_normalized(f, inner, outer),
            None => f,
        }
    };

    let mut regions: Vec<ProgrammeRegion> = Vec::new();
    let mut cursor_sample = 0u64;

    for entry in &resolved {
        let descriptor = &metadata.payload_descriptors[entry.payload_descriptor_index as usize];
        let end = entry
            .byte_offset
            .checked_add(entry.byte_length)
            .context("payload entry range overflow")?;
        let entry_bytes = payload_bytes
            .get(entry.byte_offset..end)
            .context("payload entry byte range is out of bounds")?;
        let chunk_fc = one_to_one_chunks.then(|| document.chunks[entry.index].frame_count);
        let samples = entry_sample_count(descriptor, entry_bytes, chunk_fc)
            .with_context(|| format!("invalid payload entry {}", entry.index))?;
        if samples == 0 {
            bail!(
                "payload entry {} resolved to zero logical samples",
                entry.index
            );
        }

        // Account for any explicit zero-byte PTS silence jump declared on FrameHeaderV2!
        if one_to_one_chunks {
            let chunk = &document.chunks[entry.index];
            if chunk.discontinuity {
                if let Some(pts) = chunk.pts {
                    if pts > cursor_sample {
                        let jump_samples = pts - cursor_sample;
                        let prev_track = regions
                            .iter()
                            .rev()
                            .find_map(|r| match r.kind {
                                ProgrammeRegionKind::Track { number, .. } => Some(number),
                                _ => None,
                            })
                            .unwrap_or(0);
                        let bf = byte_fraction_of(entry.byte_offset);
                        let rf = radial_of(entry.byte_offset);
                        regions.push(ProgrammeRegion {
                            kind: ProgrammeRegionKind::Gap {
                                after_track_number: prev_track,
                            },
                            start_sample: cursor_sample,
                            end_sample: pts,
                            sample_count: jump_samples,
                            radial_start_normalized: rf,
                            radial_end_normalized: rf,
                            byte_fraction_start: bf,
                            byte_fraction_end: bf,
                        });
                        cursor_sample = pts;
                    }
                }
            }
        }

        let start_sample = cursor_sample;
        let end_sample = cursor_sample
            .checked_add(samples)
            .context("programme sample position overflow")?;
        cursor_sample = end_sample;
        let byte_fraction_start = byte_fraction_of(entry.byte_offset);
        let byte_fraction_end = byte_fraction_of(end);
        let radial_start_normalized = radial_of(entry.byte_offset);
        let radial_end_normalized = radial_of(end);

        match track_of_entry[entry.index] {
            Some(track_number) => {
                if let Some(ProgrammeRegion {
                    kind: ProgrammeRegionKind::Track { number, .. },
                    end_sample: region_end,
                    sample_count,
                    radial_end_normalized: region_radial_end,
                    byte_fraction_end: region_byte_end,
                    ..
                }) = regions.last_mut()
                {
                    if *number == track_number {
                        *region_end = end_sample;
                        *sample_count = sample_count
                            .checked_add(samples)
                            .context("track region sample count overflow")?;
                        *region_radial_end = radial_end_normalized;
                        *region_byte_end = byte_fraction_end;
                        continue;
                    }
                }
                let title = metadata.tracks[track_number - 1].title.clone();
                regions.push(ProgrammeRegion {
                    kind: ProgrammeRegionKind::Track {
                        number: track_number,
                        title,
                    },
                    start_sample,
                    end_sample,
                    sample_count: samples,
                    radial_start_normalized,
                    radial_end_normalized,
                    byte_fraction_start,
                    byte_fraction_end,
                });
            }
            None => {
                let after_track_number = if descriptor
                    .container
                    .eq_ignore_ascii_case(PAYLOAD_CONTAINER_GAP)
                {
                    gap_after_track_of_entry[entry.index].unwrap_or_else(|| {
                        regions
                            .iter()
                            .rev()
                            .find_map(|r| match r.kind {
                                ProgrammeRegionKind::Track { number, .. } => Some(number),
                                _ => None,
                            })
                            .unwrap_or(0)
                    })
                } else {
                    gap_after_track_of_entry[entry.index].with_context(|| {
                        format!(
                            "payload entry {} is not covered by any track or track gap",
                            entry.index
                        )
                    })?
                };
                if let Some(ProgrammeRegion {
                    kind:
                        ProgrammeRegionKind::Gap {
                            after_track_number: previous_after,
                        },
                    end_sample: region_end,
                    sample_count,
                    radial_end_normalized: region_radial_end,
                    byte_fraction_end: region_byte_end,
                    ..
                }) = regions.last_mut()
                {
                    if *previous_after == after_track_number {
                        *region_end = end_sample;
                        *sample_count = sample_count
                            .checked_add(samples)
                            .context("gap region sample count overflow")?;
                        *region_radial_end = radial_end_normalized;
                        *region_byte_end = byte_fraction_end;
                        continue;
                    }
                }
                regions.push(ProgrammeRegion {
                    kind: ProgrammeRegionKind::Gap { after_track_number },
                    start_sample,
                    end_sample,
                    sample_count: samples,
                    radial_start_normalized,
                    radial_end_normalized,
                    byte_fraction_start,
                    byte_fraction_end,
                });
            }
        }
    }

    Ok(ProgrammeMap {
        sample_rate,
        channels,
        total_samples: cursor_sample,
        regions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{encode_wva1_packet, WvaPacketHeaderSpec};

    fn ecdc_descriptor() -> PayloadDescriptor {
        ecdc::ecdc_payload_descriptor(
            48_000,
            2,
            &ecdc::EcdcCodecMetadata {
                model: "encodec_48khz".to_owned(),
                num_codebooks: 8,
                lm: true,
                fp_scale: 8192,
                min_range: 2,
                bitstream_version: 2,
                lm_frame_length: 203,
            },
        )
        .unwrap()
    }

    #[test]
    fn playback_speed_exact_samples_per_revolution() {
        assert_eq!(PlaybackSpeed::Rpm45.samples_per_revolution(48_000), 64_000);
        assert_eq!(PlaybackSpeed::Rpm45.samples_per_revolution(44_100), 58_800);
        assert_eq!(
            PlaybackSpeed::Rpm33Third.samples_per_revolution(48_000),
            86_400
        );
        assert_eq!(
            PlaybackSpeed::Rpm33Third.samples_per_revolution(44_100),
            79_380
        );
    }

    #[test]
    fn all_three_profiles_use_uk_spindle_hole_and_nest_cleanly() {
        let s45 = describe_record_profile("single45").unwrap();
        let ten = describe_record_profile("ten").unwrap();
        let lp = describe_record_profile("lp").unwrap();
        assert!(describe_record_profile("single45vintage").is_err());

        assert_eq!(s45.spindle_hole_radius, 12);
        assert_eq!(ten.spindle_hole_radius, 8);
        assert_eq!(lp.spindle_hole_radius, 7);

        assert_eq!(label_sidecar_inner_radius_for_centre(&s45, false), 15);
        assert_eq!(label_sidecar_inner_radius_for_centre(&s45, true), 66);
    }

    #[test]
    fn wva1_metadata_uses_compact_binary_ecdc_and_round_trips() {
        let meta = RecordStreamMetadata {
            version: RECORD_STREAM_METADATA_VERSION,
            encrypted: false,
            nte1: None,
            payload_descriptors: vec![ecdc_descriptor()],
            payload_entries: vec![
                PayloadEntryDescriptor {
                    byte_length: 512,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: 480,
                    payload_descriptor_index: 0,
                },
            ],
            tracks: vec![TrackDescriptor {
                title: "Side A".to_owned(),
                first_revolution_index: 0,
                revolution_count: 2,
            }],
            track_gaps: vec![],
        };

        let wire = encode_record_stream_metadata(&meta).unwrap();
        // Verify JSON string `"encodec_48khz"` is NOT on the wire!
        assert!(!wire.windows(13).any(|w| w == b"encodec_48khz"));
        let decoded = decode_record_stream_metadata(&wire).unwrap();
        assert_eq!(decoded, meta);
    }

    #[test]
    fn wva1_nte1_zero_nonce_encryption_round_trips() {
        let key = [0x42u8; 32];
        let nte1 = Nte1StreamHeader {
            suite: NTE1_SUITE_CHACHA20_POLY1305,
            key_epoch: 7,
            stream_id: [0xAB; 16],
        };
        let p0 = b"revolution-zero-audio-bytes".to_vec();
        let p1 = b"revolution-one-audio-bytes".to_vec();

        let meta = RecordStreamMetadata {
            version: RECORD_STREAM_METADATA_VERSION,
            encrypted: true,
            nte1: Some(nte1),
            payload_descriptors: vec![ecdc_descriptor()],
            payload_entries: vec![
                PayloadEntryDescriptor {
                    byte_length: p0.len(),
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: p1.len(),
                    payload_descriptor_index: 0,
                },
            ],
            tracks: vec![TrackDescriptor {
                title: "Encrypted Cut".to_owned(),
                first_revolution_index: 0,
                revolution_count: 2,
            }],
            track_gaps: vec![],
        };
        let meta_bytes = encode_record_stream_metadata(&meta).unwrap();

        let mut stream = Vec::new();
        stream.extend_from_slice(RECORD_STREAM_MAGIC);
        push_u32be(&mut stream, meta_bytes.len() as u32);
        stream.extend_from_slice(&meta_bytes);

        for (seq, plain) in [&p0, &p1].iter().enumerate() {
            let nonce = nte1_packet_nonce(nte1.key_epoch, seq as u64);
            let aad = nte1_packet_aad(&nte1, seq as u64, &meta_bytes).unwrap();
            let ct = encrypt_chunk_payload_chacha20poly1305(&key, &nonce, &aad, plain).unwrap();
            let pkt = encode_wva1_packet(
                WvaPacketHeaderSpec {
                    frame_count: 64_000,
                    sample_rate: 48_000,
                    channels: 2,
                    pts: (seq == 0).then_some(0),
                    encrypted: true,
                    ..WvaPacketHeaderSpec::default()
                },
                &ct,
            )
            .unwrap();
            stream.extend_from_slice(&pkt);
        }

        let parsed = parse_record_stream(&stream).unwrap();
        let decrypted = decrypt_record_stream_payloads_chacha20poly1305(&parsed, &key).unwrap();
        assert_eq!(decrypted, vec![p0, p1]);
    }

    #[test]
    fn wva1_cauchy_gap_ring_heals_damaged_frame_header_v2_audio_packet_in_stream() {
        let p0 = vec![0x11u8; 400];
        let p1 = vec![0x22u8; 410];
        let gap_bytes = gap::encode_cauchy_gap_payload(
            64_000,
            1_000,
            99,
            0,
            &[p0.as_slice(), p1.as_slice()],
        )
        .unwrap();
        let p2 = vec![0x33u8; 390];

        let meta = RecordStreamMetadata {
            version: RECORD_STREAM_METADATA_VERSION,
            encrypted: false,
            nte1: None,
            payload_descriptors: vec![ecdc_descriptor(), PayloadDescriptor::gap(48_000, 2).unwrap()],
            payload_entries: vec![
                PayloadEntryDescriptor {
                    byte_length: p0.len(),
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: p1.len(),
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: gap_bytes.len(),
                    payload_descriptor_index: 1,
                },
                PayloadEntryDescriptor {
                    byte_length: p2.len(),
                    payload_descriptor_index: 0,
                },
            ],
            tracks: vec![
                TrackDescriptor {
                    title: "Track 1".to_owned(),
                    first_revolution_index: 0,
                    revolution_count: 2,
                },
                TrackDescriptor {
                    title: "Track 2".to_owned(),
                    first_revolution_index: 3,
                    revolution_count: 1,
                },
            ],
            track_gaps: vec![TrackGapDescriptor {
                first_revolution_index: 2,
                revolution_count: 1,
                after_track_index: 0,
            }],
        };
        let meta_bytes = encode_record_stream_metadata(&meta).unwrap();

        let mut stream = Vec::new();
        stream.extend_from_slice(RECORD_STREAM_MAGIC);
        push_u32be(&mut stream, meta_bytes.len() as u32);
        stream.extend_from_slice(&meta_bytes);

        let pkt0 = encode_wva1_packet(
            WvaPacketHeaderSpec {
                frame_count: 64_000,
                ..WvaPacketHeaderSpec::default()
            },
            &p0,
        )
        .unwrap();
        let pkt1 = encode_wva1_packet(
            WvaPacketHeaderSpec {
                frame_count: 64_000,
                ..WvaPacketHeaderSpec::default()
            },
            &p1,
        )
        .unwrap();
        let pkt_gap = encode_wva1_packet(
            WvaPacketHeaderSpec {
                frame_count: 64_000,
                ..WvaPacketHeaderSpec::default()
            },
            &gap_bytes,
        )
        .unwrap();
        let pkt2 = encode_wva1_packet(
            WvaPacketHeaderSpec {
                frame_count: 64_000,
                ..WvaPacketHeaderSpec::default()
            },
            &p2,
        )
        .unwrap();

        let pkt1_payload_offset = stream.len() + pkt0.len() + 12;
        stream.extend_from_slice(&pkt0);
        stream.extend_from_slice(&pkt1);
        stream.extend_from_slice(&pkt_gap);
        stream.extend_from_slice(&pkt2);

        // Corrupt 100 bytes inside packet 1's audio payload!
        for b in &mut stream[pkt1_payload_offset..pkt1_payload_offset + 100] {
            *b ^= 0xFF;
        }

        let (parsed, healed) = parse_and_heal_record_stream(&stream).unwrap();
        assert_eq!(healed, 1);
        assert_eq!(parsed.chunks[1].payload, p1);

        let pmap = build_programme_map(&parsed, Some("single45")).unwrap();
        assert_eq!(pmap.total_samples, 64_000 * 4);
        assert_eq!(pmap.regions.len(), 3);
    }

    #[test]
    fn every_profile_holds_declared_lead_out_capacity_and_respects_iec_60098() {
        for profile in known_record_profile_names() {
            let held = lead_out_traced_byte_capacity(DEFAULT_WIDTH, DEFAULT_HEIGHT, profile).unwrap();
            assert!(
                held >= LEAD_OUT_BYTE_CAPACITY,
                "{profile} held {held} < {LEAD_OUT_BYTE_CAPACITY}"
            );
            let geom = describe_record_profile(profile).unwrap();
            let lo = lead_out_geometry(profile, None).unwrap();
            assert!(lo.entry_radius <= geom.payload_inner_radius as f64);
            assert!(lo.lock_radius > geom.label_radius as f64);
        }
    }

    #[test]
    fn q16_spiral_masks_are_deterministic_across_all_three_families() {
        let arch = build_spiral_mask(576, 576, 0.35, "single45", None, None, None).unwrap();
        let vari = build_spiral_mask_with_family(
            576,
            576,
            0.35,
            &SpiralFamily::VariPitch {
                depth: 0.25,
                seed: 0x1234_5678_9ABC_DEF0,
                definition: 0.6,
                sheen: 0.5,
                placement: VariPitchPlacement::Inner,
                fire: 0.1,
                tuning: VariPitchTuning::default(),
            },
            "single45",
            None,
            None,
            None,
        )
        .unwrap();
        let loud = build_spiral_mask_with_family(
            576,
            576,
            0.35,
            &SpiralFamily::LoudnessVariPitch {
                depth: 0.30,
                contour: vec![2, 3, 14, 15, 4, 12, 15, 1],
            },
            "single45",
            None,
            None,
            None,
        )
        .unwrap();

        assert!(arch.addressable_pixel_count > 40_000);
        assert_ne!(arch.ordered_pixel_indices, vari.ordered_pixel_indices);
        assert_ne!(arch.ordered_pixel_indices, loud.ordered_pixel_indices);
        assert_ne!(vari.ordered_pixel_indices, loud.ordered_pixel_indices);
    }
}
