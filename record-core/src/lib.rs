// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: licence@yl.vin

//! Public Bitneedle record wire-format, geometry, decoding, and verification primitives.
//!
//! This crate is the authoritative implementation of the public BRD1/BRS1 wire
//! contract. It holds the wire contract alone. Application workflow
//! identifiers, record-creation policy, placeholder signing, JSON stream
//! metadata and presentation masking live outside this crate.

pub mod chunk;
pub mod commitment;
pub mod ecdc;
pub mod gap;
pub mod tracks;
pub mod varuint;

use anyhow::{anyhow, bail, Context, Result};
use chacha20poly1305::aead::{Aead, KeyInit, Payload as AeadPayload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::ops::Range;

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

/// The turns that the label clearance of a profile must have room for.
///
/// [`lead_out_geometry`] derives the turn count of a run-out per record, as
/// one to four rings, whichever count fits above the cut. That count follows
/// from the part of the side that the record used.
///
/// This constant is the floor that the clearance is checked against. A pressed
/// record needs two turns. The press stamps the matrix marks and the stamper
/// marks into the smooth annulus inside the last groove. A clearance that holds
/// fewer than two resolvable turns therefore reads as groove up to the paper.
/// [`MIN_LABEL_CLEARANCE_PX`] is the one use of this constant.
pub const RUN_OUT_TURNS: f64 = 2.0;

/// The lead-out geometry revisions that this build cuts and traces
/// (`record_descriptor::SEGMENT_LEAD_OUT_GEOMETRY`). Revision 3 and the
/// revisions before it share one geometry here.
pub const LEAD_OUT_REVISION_MERGED: u8 = 3;
/// The pressed dead wax: the locked groove at the smallest finishing-groove
/// diameter of IEC 60098, bare land from the lock to the label, and at least
/// one lead-out turn at one constant pitch. The programme can cut down to the
/// lead-out.
pub const LEAD_OUT_REVISION_PRESSED: u8 = 4;
/// The revision that this build cuts.
pub const LEAD_OUT_REVISION: u8 = LEAD_OUT_REVISION_PRESSED;

/// The lead-out pitch that the pressed dead wax aims for, in millimetres a
/// turn: the nominal pitch of IEC 60098 (6.4 ± 3.2 mm).
pub const PRESSED_LEAD_OUT_NOMINAL_MM: f64 = 6.4;
/// The least lead-out pitch of the pressed dead wax, in millimetres a turn:
/// the lower limit of IEC 60098. The land between two turns stays wide enough
/// for an etched mark.
pub const PRESSED_LEAD_OUT_MIN_MM: f64 = 3.2;
/// The fewest lead-out turns that a pressed dead wax keeps. IEC 60098 asks for
/// at least one.
pub const PRESSED_LEAD_OUT_MIN_TURNS: f64 = 1.0;

/// The radius of the finishing (locked) groove, in millimetres. IEC 60098
/// gives 97.4 ± 1.0 mm across on a 7", and 106.4 ± 0.8 mm across on a 10" or
/// a 12". The lock is at the lower limit, so the land is as narrow as the
/// standard permits.
fn finishing_groove_radius_mm(record_profile: &str) -> f64 {
    if record_profile.trim().to_ascii_lowercase().starts_with("single45") {
        48.2
    } else {
        52.8
    }
}

/// How many rings the run-out lays across the descent it resolves.
///
/// The geometry picks the descent from the room the cut left; this factor
/// decides how many wide rings are drawn across it. Two doubles the ring count
/// without moving the entry or the lock, so the run-out keeps its band and the
/// rings sit closer together. The inner gap still clears
/// [`MIN_TURN_SEPARATION_PX`], so the ladder stays legible.
pub const RUN_OUT_RING_FACTOR: f64 = 2.0;

/// The widest a programme turn may sit, centre to centre, in pixels.
///
/// The floor ([`MIN_TURN_SEPARATION_PX`]) is where turns start to merge; this is
/// the other end, where a short programme would otherwise be spread so thin
/// that it reads as a handful of rings rather than a groove. A programme that
/// would exceed it stops at this pitch and leaves the room it did not use to
/// the silent groove and the run-out, so the cut keeps a realistic look instead of
/// ballooning to fill the side.
pub const MAX_PROGRAMME_TURN_SEPARATION_PX: f64 = 2.7;

/// The closest the programme's turns may sit, centre to centre, in pixels.
///
/// One pixel: the thin groove is allowed to abut the turn beside it. The raster
/// cannot resolve two turns closer than this, so it is the hard floor of the
/// fit — a programme that cannot be held above it does not fit the side.
pub const MIN_PROGRAMME_TURN_SEPARATION_PX: f64 = 1.0;

/// How much of the payload band a cut may use, measured inward from
/// `payload_outer_radius`. A lathe cuts at a set pitch from the rim and stops
/// at the end of the programme. The band below that point stays silent groove `1.0`
/// restores the historical fit-to-fill cut, whose spiral terminated on
/// `payload_inner_radius` at every payload size.
pub const DEFAULT_GROOVE_SPAN_FRACTION: f64 = 0.33;

/// The closest that adjacent turns of a cut may sit in the rendered PNG,
/// centre to centre, in pixels. Below this separation the turns merge, and the
/// band becomes flat noise over the artwork. This constant is the density
/// ceiling. [`MIN_B_VALUE`] is a divide-by-zero guard, and it carries no
/// legibility limit.
///
/// Two pixels is the limit of the raster. `trace_record_spiral_with_family`
/// rounds every point to an integer pixel and skips a pixel that is already
/// taken. Turns closer than the grid resolves therefore land on the same pixels
/// and merge. Measured on the ten at 576: a request for 1.75 draws at 2.33, a
/// request for 1.50 draws at 3.00, and a request for 1.30 draws at 4.25. Each
/// result is wider than the request, and the spacing is irregular, because the
/// merge beats against the grid. At 2.00 and above, the tracer draws the
/// requested separation. A finer cut needs a larger canvas.
pub const MIN_TURN_SEPARATION_PX: f64 = 2.0;

/// The radial distance at which the run-out's descent has merged into the
/// locked groove, in pixels.
///
/// The descent ends one pixel above the lock radius, so its last row and the
/// lock ring share an edge or a corner: the groove is continuous into the lock
/// rather than arriving a pixel short of it. The distance is one pixel because
/// that is what keeps the two rows touching on the grid while still leaving the
/// lock as its own ring; a larger distance opens a gap the eye reads as a break
/// in the groove.
pub const LOCK_MERGE_PX: f64 = 1.0;

/// The narrowest label clearance that still cuts a readable run-out, in
/// pixels: [`RUN_OUT_TURNS`] turns at [`MIN_TURN_SEPARATION_PX`] apart.
///
/// The run-out is the band between the label and the payload inner radius. Its
/// pitch is the clearance divided by a fixed turn count, so a narrower
/// clearance draws the same four turns closer together. That band carries the
/// second half of the BRD1 stream, so a merge stops the descriptor reading
/// back.
///
/// Every profile clears this floor. Each profile derives its clearance from the
/// minimum inside diameter of recording, which gives 26 px on `single45`, 24 px
/// on `ten` and 20 px on `lp`. Each figure clears two turns, and the remaining
/// space is the smooth band that the presser marks are stamped into. This floor
/// checks the caller-supplied override in `resolve_record_geometry`.
pub const MIN_LABEL_CLEARANCE_PX: i32 = (RUN_OUT_TURNS * MIN_TURN_SEPARATION_PX) as i32;

/// The lathe's fine feed through the silent groove, in millimetres per turn.
///
/// The rendered band does not use this value. The silent groove is cut to a
/// flat one-pixel gap on every profile (`silent_groove_turn_separation_px`),
/// because a physical feed is under two pixels on a 12" and would merge the
/// turns. The value stays as the physical reference the band approximates.
pub const SILENT_GROOVE_PITCH_MM: f64 = 1.0;
/// The width of the perforated ring that holds a 45's knockout centre in
/// place, in millimetres, measured radially.
///
/// A dinked single carries three features: the 38.1 mm dink for a jukebox
/// spindle, the 7.5 mm spindle hole for a normal deck, and between them a disc
/// of vinyl that stays attached until someone removes it. The perforation is
/// the ring that joins that disc to the record, and the plant specifies it. A
/// caliper laid across the knockout reads a molded edge, so a measurement of it
/// gives 35 mm against the 35.1 mm that the gap gives.
pub const DINK_PERFORATION_MM: f64 = 1.5;

/// The label edge to the locked groove, in millimetres.
///
/// One millimetre: the lock sits just outside the label, close enough to read
/// as the end of the groove and far enough to leave a hair of vinyl. The
/// plant's matrix and stamper marks live in the run-out land itself, between
/// its turns, so they need no reserved band here — this is only the clearance
/// that keeps the groove off the paper.
pub const LOCK_GROOVE_CLEARANCE_MM: f64 = 1.0;

/// Centre to centre between run-out turns, in rendered pixels.
///
/// Stated in pixels rather than millimetres so every profile draws the same
/// ring pattern. The 7", the 10" and the 12" render to one canvas at three
/// scales, and a physical feed draws the 12" rings at about 60% of the 7" ring
/// spacing — a dense band that reads as fat deadwax rather than as a lead-out.
/// The run-out is the elastic band: it opens toward this spacing when the
/// programme stops early, and closes toward [`MIN_TURN_SEPARATION_PX`] when the
/// side is full.
pub const RUN_OUT_TURN_SEPARATION_PX: f64 = 16.0;

/// How much wider each run-out turn sits than the one inside it.
///
/// One gives a constant feed: every turn sits the same distance from the last
/// turn, as a lathe cuts. Above one, each ring stands wider than the ring
/// inside it, so the band opens outward.
///
/// One and a half, not two. The run-out is the last few wide rings before the
/// lock, and above it the silent groove is still cutting fine at
/// [`SILENT_GROOVE_PITCH_MM`] — four bands, rim to label: programme, silent groove
/// run-out, lock. At two the fourth ring alone is 25 mm and the run-out eats
/// the silent groove whole, leaving an album with one and a half turns of fine
/// groove where it should have twenty. At one and a half a four-ring band
/// spans 26 mm rather than 48, the rings still open out visibly, and the
/// silent groove keeps the room it is supposed to have.
///
/// This format is a picture record. A wide outer turn draws a lead-out of a few
/// separate rings. A constant feed draws a ladder across the artwork. The taper
/// gives the wide outer turn, and it holds the lock groove at its radius and
/// spends no further travel on the side.
///
/// The taper applies between turns. Each revolution falls at its own constant
/// pitch, so the groove descends at full rate when it reaches the lock radius,
/// and the lock groove alone draws the lock ring. An eased arrival flattens onto
/// that radius part way through its last revolution and draws the ring itself.
/// The lock groove then lands on taken pixels and disappears. A lathe also cuts
/// at pitch up to the lock groove, and then it switches the feed off.
pub const RUN_OUT_TAPER: f64 = 1.5;

/// The most turns of fine silent groove a cut leaves behind it.
///
/// [`SILENT_GROOVE_PITCH_MM`] is a feed rate, so the turn count follows from the
/// remaining travel. A side that carries one short track left forty turns at one
/// millimetre apart across the artwork. The run-out takes the rest of the travel
/// at [`RUN_OUT_TURN_SEPARATION_PX`].
///
/// This constant is a turn count. Six turns is 6 mm on every profile.
pub const SILENT_GROOVE_MAX_TURNS: f64 = 6.0;

/// How many turns of silent groove a filled lead-out keeps for the sidecar carriers.
///
/// The count is flat at every programme pitch. A record that fills its side
/// still leaves two turns behind the programme: the silent groove is a carrier, and a
/// cut with none has nowhere for sidecar bytes. A cut that stopped early has
/// room for a third turn; [`FILL_SILENT_GROOVE_MAX_TURNS`] is that ceiling, and the
/// programme pitch does not choose between the two.
pub const FILL_SILENT_GROOVE_MIN_TURNS: f64 = 2.0;

/// The most silent groove a filled lead-out keeps.
///
/// A cut that stopped well short of the label has room to spare, and a third
/// turn of fine groove costs the picture almost nothing. The count never rises
/// above this: every further turn is a line across the artwork, and the run-out
/// is the band that is meant to spend the surplus.
pub const FILL_SILENT_GROOVE_MAX_TURNS: f64 = 3.0;

/// The gap between the innermost run-out turn and the lock groove, in pixels.
///
/// Stated in pixels so the run-out is the same band on every profile. The
/// value holds the innermost turn clear of the lock; each turn outside it is
/// [`RUN_OUT_TAPER`] times wider, up to [`RUN_OUT_TURN_SEPARATION_PX`], so a
/// wider extent grows outward into the space the programme leaves rather than
/// squeezing the turns below it.
pub const RUN_OUT_INNER_GAP_PX: f64 = 10.0;

/// What the lead-out carries, in bytes, on every record ever pressed.
///
/// The lead-in fills first, and the trailer takes the remainder. A header that
/// exceeds the lead-in gets at least this much space below it on every profile.
///
/// The band is one groove of fixed geometry. The pixel count of a groove is its
/// circumference, and the four profiles put their labels at four radii. An LP
/// holds 1493 lead-out pixels, and a vintage single holds 2512. A capacity that
/// followed those counts would give four capacities under one name, and a writer
/// would need the profile before it wrote a byte.
///
/// The format therefore declares the capacity as 512 bytes. Every profile clears
/// that figure, and the tightest profile, `lp`, holds 746 bytes. Each profile
/// cuts the space beyond 512 bytes and leaves it unaddressed, as a lathe cuts a
/// wider silent groove than the programme needs. A writer can therefore use 512 bytes
/// on every profile.
///
/// The margin is deliberate. Pixel counts follow from rounding a spiral onto an
/// integer grid, so they move by one or two percent when a radius is retuned. A
/// capacity set at the measured floor would fail after a change that moved no
/// band.
pub const LEAD_OUT_BYTE_CAPACITY: u32 = 512;

pub const LEAD_IN_OUTER_EDGE_INSET: i32 = 1;
/// Mirrors `record_descriptor::METADATA_BITS_PER_PIXEL`, which owns the
/// 6-bit 2-2-2 RGB-LSB metadata encoding. This crate sits below that crate, so
/// it declares its own copy. The two values must agree.
pub const METADATA_BITS_PER_PIXEL: u32 = 6;
pub const KNOWN_RECORD_PROFILES: &[&str] = &["single45", "single45vintage", "ten", "lp"];

pub const RECORD_STREAM_MAGIC: &[u8; 4] = b"BRS1";
pub const RECORD_STREAM_HEADER_LENGTH: usize = 8;
// Previously-reserved per-descriptor flag bits signal the optional typed
// PayloadDescriptor fields: codec, sample rate, channels, decoded-block output
// geometry, and the length-prefixed `codec_metadata` blob. DESCRIPTOR_KNOWN_FLAGS
// now holds those bits. A descriptor that leaves the new bits clear encodes and
// decodes as it did before, so the metadata version holds its value.
pub const RECORD_STREAM_METADATA_VERSION: u8 = 2;

pub const METADATA_FLAG_ENCRYPTED: u8 = 0x01;
pub const METADATA_FLAG_ENTRY_DESCRIPTOR_INDEXES: u8 = 0x02;
pub const METADATA_FLAG_TRACK_ENTRY_MAPPINGS: u8 = 0x04;
/// Presence of the explicit track-gap section, which holds a count and, per gap,
/// `first_revolution_index`, `revolution_count` and `after_track_index`. The
/// writer puts this section after the track section. Older streams carry track
/// gaps in another form and leave this flag clear.
pub const METADATA_FLAG_TRACK_GAPS: u8 = 0x08;
pub const METADATA_KNOWN_FLAGS: u8 = METADATA_FLAG_ENCRYPTED
    | METADATA_FLAG_ENTRY_DESCRIPTOR_INDEXES
    | METADATA_FLAG_TRACK_ENTRY_MAPPINGS
    | METADATA_FLAG_TRACK_GAPS;

/// Per-descriptor presence flags for the optional typed fields. Each set bit is
/// followed, in this fixed order, by the corresponding field in the descriptor
/// body (see `decode_record_stream_metadata`).
pub const DESCRIPTOR_FLAG_CODEC: u8 = 0x01;
pub const DESCRIPTOR_FLAG_SAMPLE_RATE: u8 = 0x02;
pub const DESCRIPTOR_FLAG_CHANNELS: u8 = 0x04;
/// The three decoded-block output-geometry fields are signalled together by a
/// single bit: `block_samples`, `output_offset_samples`, `output_samples`.
pub const DESCRIPTOR_FLAG_OUTPUT_GEOMETRY: u8 = 0x08;
pub const DESCRIPTOR_FLAG_CODEC_METADATA: u8 = 0x10;

pub const DESCRIPTOR_KNOWN_FLAGS: u8 = DESCRIPTOR_FLAG_CODEC
    | DESCRIPTOR_FLAG_SAMPLE_RATE
    | DESCRIPTOR_FLAG_CHANNELS
    | DESCRIPTOR_FLAG_OUTPUT_GEOMETRY
    | DESCRIPTOR_FLAG_CODEC_METADATA;

/// Upper bound on the length-prefixed `codec_metadata` JSON blob.
pub const MAX_CODEC_METADATA_BYTES: usize = 64 * 1024;

pub const CONTAINER_ECDC: u8 = 1;
pub const CONTAINER_MOSS_NANO: u8 = 2;
pub const CONTAINER_EXTENSION: u8 = 255;

pub const CHUNK_CRC32_LENGTH: usize = 4;

pub const MAX_CHUNKS: usize = u16::MAX as usize;
pub const MAX_PAYLOAD_DESCRIPTORS: usize = u8::MAX as usize;
pub const DEFAULT_PAYLOAD_DESCRIPTOR_INDEX: u8 = 0;

pub const CHUNK_ENCRYPTION_DOMAIN: &[u8] = b"bitneedle.record-stream.chunk-encryption.v1";
pub const CHUNK_ENCRYPTION_ALGORITHM_CHACHA20POLY1305: &str = "chacha20poly1305";
pub const CHUNK_ENCRYPTION_NONCE_LENGTH: usize = 12;
pub const CHUNK_ENCRYPTION_TAG_LENGTH: usize = 16;
pub const CHUNK_ENCRYPTION_KEY_LENGTH: usize = 32;

pub const PAYLOAD_CONTAINER_ECDC: &str = "ECDC";
pub const PAYLOAD_CONTAINER_MOSS_NANO: &str = "MOSSNANO";
/// Intentional PCM silence in the playable record timeline.
///
/// Each GAP payload entry is a canonical, versioned `GAP1` payload (see the
/// [`gap`] module). The payload is authoritative for its own sample count, total
/// byte length, and deterministic filler seed; the descriptor supplies only the
/// sample rate and channel count.
///
/// GAP entries occupy timeline positions. Keep them outside every
/// `TrackDescriptor` range, because a GAP entry is silence rather than a track.
pub const PAYLOAD_CONTAINER_GAP: &str = "GAP";
pub const PAYLOAD_CODEC_GAP: &str = "GAP";

const MAX_WIRE_STRING_BYTES: usize = u16::MAX as usize;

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
    /// The knockout centre inside the dink: the disc a listener pops out to
    /// leave the large hole behind. `None` where the profile has no dink.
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
    /// Number of PCM samples per channel produced by decoding one complete
    /// codec block before any logical-output crop is applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_samples: Option<u32>,
    /// PCM sample offset per channel into the decoded block where the logical
    /// Bitneedle payload begins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_offset_samples: Option<u32>,
    /// Number of PCM samples per channel retained as the logical Bitneedle
    /// payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_samples: Option<u32>,
    /// UTF-8 JSON bytes containing codec/container-specific metadata that does
    /// not have a generic typed representation in `PayloadDescriptor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_metadata: Option<Vec<u8>>,
}

impl PayloadDescriptor {
    /// A bare descriptor that carries only a container name (no codec, sample
    /// rate, channels, output geometry, or codec metadata).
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

/// An explicit inter-track programme gap: real, independently decodable
/// audio (typically ambient near-silence) that is intentionally not part of
/// any track. `after_track_index` is the 0-based index into `tracks` this
/// gap immediately follows. See [`crate::tracks`] for the coverage rule this
/// is validated against: every playable revolution is covered by exactly one
/// track or track gap.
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
    /// Byte length of the codec metadata blob, if present. The blob itself is
    /// not dumped here (it may contain long hashes); verbose inspectors can
    /// parse it separately.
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
    /// Parsed semantic metadata.
    pub metadata: RecordStreamMetadata,

    /// Exact signed metadata bytes from the wire.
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

/// The strongest vari-pitch modulation the format admits. Above this the
/// tightest groove spacing falls below ~55% of the base pitch and adjacent
/// turns start to shear visually.
pub const VARI_PITCH_MAX_DEPTH: f64 = 0.45;

/// The groove geometry family a record is cut with.
///
/// `Archimedean` is the strict constant-pitch cut every v2 record uses:
/// `r = outer − b·θ`. `VariPitch` is the house v3 cut: the same base pitch
/// `b`, modulated the way a cutting lathe's vari-pitch head breathes — slow
/// bands of tighter and wider spacing drifting across the disc. The bands
/// come from two superimposed modulation waves whose periods span several
/// revolutions each, so every turn stays round; only the spacing between
/// turns moves. The periods are drawn from deliberately non-integer,
/// mutually incommensurate ranges so spacing extremes precess around the
/// disc instead of lining up into radial moiré rays.
///
/// `depth` is the groove character: the modulation amplitude as a fraction
/// of the base pitch (0 = strict Archimedean spacing, capped at
/// [`VARI_PITCH_MAX_DEPTH`]). `seed` makes the cut unique: the high 32 bits
/// choose the character of the banding (periods and phases), the low 32
/// bits nudge it microscopically (±2% period, small phase drift) — so a
/// pressing flow that keeps the high bits and re-rolls the low bits gives
/// every pressing of the same cut its own, very slightly different, groove.
/// Where the fire burns: how the modulation depth is enveloped across the
/// cut. `Even` is the whole disc; `Inner` leans the depth toward the label,
/// `Outer` toward the rim.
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

/// Every low-level constant of the vari-pitch model, as a field. The
/// defaults are the values that were frozen constants; a record carries
/// its tuning so the decoder retraces exactly what was cut.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VariPitchTuning {
    /// Cycles of the short banding wave across the whole sweep.
    pub wave_one_cycles: f64,
    /// Cycles of the long swell wave across the whole sweep.
    pub wave_two_cycles: f64,
    /// The short wave's share of the mix, 0–1; the long wave takes the rest.
    pub wave_balance: f64,
    /// Angular frequency of the de-moiré dither, radians of dither cycle
    /// per radian of sweep.
    pub dither_frequency: f64,
    /// Width of the fire's aura band as a fraction of the sweep, 0.05–0.9.
    pub aura_width: f64,
    /// Cycles of the fire's own wave across the whole sweep.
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
    // Absent from the wire means the first v3 cuts: full-amplitude dither,
    // which is sheen zero.
    0.0
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "family", rename_all = "camelCase")]
pub enum SpiralFamily {
    #[default]
    Archimedean,
    #[serde(rename_all = "camelCase")]
    VariPitch {
        depth: f64,
        seed: u64,
        /// How defined the groove bands are, 0–1. Zero leaves the spacing
        /// gliding sinusoidally; toward one the modulation is waveshaped to
        /// spend its time at the extremes, so turns cluster into tight
        /// groups separated by wide land — the look of a cut groove rather
        /// than a smooth swell.
        #[serde(default)]
        definition: f64,
        /// Sheen, 0–1: how much of the raster's interference light the cut
        /// keeps. One turns the de-moiré dither off entirely — the bent
        /// fans play across the face the way light plays on vinyl; zero is
        /// full dither, a matte field. Stored inverted from the dither
        /// amplitude so the slider reads the way the surface does.
        #[serde(default = "default_vari_pitch_sheen")]
        sheen: f64,
        /// Where the fire burns: even across the disc, leaned into the
        /// label, or leaned out to the rim.
        #[serde(default)]
        placement: VariPitchPlacement,
        /// The fire itself: extra modulation depth poured into a
        /// concentrated aura band at the placement's end of the sweep —
        /// the last stretch before the label for `Inner`, the first out of
        /// the rim for `Outer`. Zero is no aura; `depth + fire` may not
        /// exceed [`VARI_PITCH_MAX_DEPTH`]. Meaningless under `Even`.
        #[serde(default)]
        fire: f64,
        /// The low-level model constants this record was cut with.
        #[serde(default)]
        tuning: VariPitchTuning,
    },
}

/// `depth` is validated finite at every encode and decode boundary, so the
/// NaN hole in `f64: PartialEq` cannot be observed through this type.
impl Eq for SpiralFamily {}

impl SpiralFamily {
    pub fn wire_code(&self) -> u8 {
        match self {
            SpiralFamily::Archimedean => SPIRAL_FAMILY_ARCHIMEDEAN_CODE,
            SpiralFamily::VariPitch { .. } => SPIRAL_FAMILY_VARI_PITCH_CODE,
        }
    }

    pub fn is_archimedean(&self) -> bool {
        matches!(self, SpiralFamily::Archimedean)
    }

    pub fn validate(&self) -> Result<()> {
        if let SpiralFamily::VariPitch {
            depth,
            definition,
            sheen,
            fire,
            ..
        } = self
        {
            if !(depth.is_finite() && *depth > 0.0 && *depth <= VARI_PITCH_MAX_DEPTH) {
                bail!(
                    "vari-pitch depth must be finite, positive, and at most {VARI_PITCH_MAX_DEPTH}"
                );
            }
            if !(fire.is_finite() && *fire >= 0.0 && depth + fire <= VARI_PITCH_MAX_DEPTH) {
                bail!(
                    "vari-pitch fire must be finite and non-negative, and depth + fire                      at most {VARI_PITCH_MAX_DEPTH}"
                );
            }
            if !(definition.is_finite() && (0.0..=1.0).contains(definition)) {
                bail!("vari-pitch definition must be finite and within 0..=1");
            }
            if !(sheen.is_finite() && (0.0..=1.0).contains(sheen)) {
                bail!("vari-pitch sheen must be finite and within 0..=1");
            }
        }
        if let SpiralFamily::VariPitch { tuning, .. } = self {
            tuning.validate()?;
        }
        Ok(())
    }
}

/// The resolved modulation a vari-pitch seed derives to. Periods are in
/// radians of sweep; phases in radians; weights sum to 1. `shape` is the
/// waveshaping gain: 0 leaves the combined wave sinusoidal; larger squares
/// it up so pitch dwells at the extremes — tight turn groups, wide land.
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

const VARI_PITCH_WEIGHT_1: f64 = 0.62;
const VARI_PITCH_WEIGHT_2: f64 = 0.38;
const TAU: f64 = 2.0 * PI;

/// splitmix64: the derivation PRNG behind a vari-pitch seed. Frozen: this
/// exact sequence is part of the v3 format — a decoder regenerates the cut
/// from the seed alone, so the mapping can never change under family code
/// [`SPIRAL_FAMILY_VARI_PITCH_CODE`].
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn unit_from_draw(draw: u64) -> f64 {
    (draw >> 11) as f64 / (1u64 << 53) as f64
}

/// Derives the exact modulation a seed stands for, scaled to the sweep of
/// the cut it will modulate. Deterministic and frozen; see
/// [`SpiralFamily::VariPitch`] for the high/low bit split.
///
/// `sweep_theta` is the total angle the groove will sweep (radians): the
/// radial span of the trace divided by the base pitch. The banding is cut
/// in proportion to it — the short wave completes roughly five to six
/// cycles across the whole disc and the long wave roughly two, whatever
/// the record's turn count. A fourteen-turn dubplate and a
/// three-hundred-turn side band alike, where fixed periods gave the short
/// cut a single halo. Both waves keep a floor of a few revolutions so the
/// modulation never advances far within one turn — spacing bands between
/// turns, never wobble along them — and the floors differ so the two waves
/// stay incommensurate when both are floored.
/// The strongest waveshaping gain a definition of 1.0 maps to.
const VARI_PITCH_MAX_SHAPE: f64 = 3.5;

pub fn vari_pitch_params(family: &SpiralFamily, sweep_theta: f64) -> Option<VariPitchParams> {
    let SpiralFamily::VariPitch {
        depth,
        seed,
        definition,
        sheen,
        placement,
        fire,
        tuning,
    } = *family
    else {
        return None;
    };
    let total_turns = (sweep_theta / TAU).max(1.0);

    let mut character = seed >> 32;
    let phase_1 = TAU * unit_from_draw(splitmix64(&mut character));
    let phase_2 = TAU * unit_from_draw(splitmix64(&mut character));
    // The tuned cycle counts, each bent ±8% by the seed so two records
    // tuned alike still band apart.
    //
    // Widening this is not the way to make pressings differ. Tried at 2.6x
    // either way: the band count drives how much of the face is inked, so a
    // wide seed changes not just the pattern but the density — 15.7% of the
    // addressable pixels between two draws — and the pressings read as
    // different *quality* rather than as different records. Whatever varies a
    // pressing has to leave the ink alone.
    let cycles_1 =
        tuning.wave_one_cycles * (0.92 + 0.16 * unit_from_draw(splitmix64(&mut character)));
    let cycles_2 =
        tuning.wave_two_cycles * (0.92 + 0.16 * unit_from_draw(splitmix64(&mut character)));

    let mut micro = (seed & 0xFFFF_FFFF) | 0x5EED_0000_0000_0000;
    let period_1_jitter = 1.0 + 0.02 * (unit_from_draw(splitmix64(&mut micro)) - 0.5) * 2.0;
    let period_2_jitter = 1.0 + 0.02 * (unit_from_draw(splitmix64(&mut micro)) - 0.5) * 2.0;
    let phase_1_drift = 0.05 * (unit_from_draw(splitmix64(&mut micro)) - 0.5) * 2.0;
    let phase_2_drift = 0.05 * (unit_from_draw(splitmix64(&mut micro)) - 0.5) * 2.0;

    // The roundness floors are applied after the micro jitter, so a short
    // cut's periods never dip below them.
    let period_1_turns = (total_turns / cycles_1 * period_1_jitter).max(2.3);
    let period_2_turns = (total_turns / cycles_2 * period_2_jitter).max(3.7);

    Some(VariPitchParams {
        depth,
        period_1: TAU * period_1_turns,
        period_2: TAU * period_2_turns,
        phase_1: phase_1 + phase_1_drift,
        phase_2: phase_2 + phase_2_drift,
        weight_1: tuning.wave_balance,
        weight_2: 1.0 - tuning.wave_balance,
        shape: VARI_PITCH_MAX_SHAPE * definition.clamp(0.0, 1.0),
        dither_phase: TAU * unit_from_draw(splitmix64(&mut character)),
        dither_amplitude: VARI_PITCH_DITHER_AMPLITUDE * (1.0 - sheen.clamp(0.0, 1.0)),
        placement,
        fire,
        // The fire's own wave, floored to stay round within a turn.
        fire_period: TAU
            * (total_turns / tuning.fire_cycles.max(0.5)).max(2.3)
            * (1.0 + 0.02 * (unit_from_draw(splitmix64(&mut character)) - 0.5) * 2.0),
        fire_phase: TAU * unit_from_draw(splitmix64(&mut character)),
        aura_width: tuning.aura_width,
        dither_frequency: tuning.dither_frequency,
        sweep_theta: sweep_theta.max(1e-9),
    })
}

/// Sub-pixel radial dither: amplitude in pixels and angular frequency in
/// radians of dither cycle per radian of sweep. A near-Nyquist spiral
/// quantized to the grid throws eight-fold moiré fans; a third of a pixel
/// of fast, seeded wobble breaks the rounding coherence into fine grain
/// without moving the groove far enough to read as displacement. Frozen:
/// the decoder re-derives the same wobble from the same seed.
const VARI_PITCH_DITHER_AMPLITUDE: f64 = 0.34;
const VARI_PITCH_DITHER_FREQUENCY: f64 = 397.0;

impl VariPitchParams {
    /// The local pitch multiplier at `theta`, in `[1 − depth, 1 + depth]`.
    ///
    /// The combined wave is waveshaped through a normalized tanh when
    /// `shape` is on: the swing stays inside ±1, but the wave dwells at
    /// its extremes, cutting defined tight-and-wide groove bands instead
    /// of a smooth swell. Shaped waves have no closed-form integral, so
    /// the trace integrates this factor step by step.
    pub fn pitch_factor(&self, theta: f64) -> f64 {
        let mut wave = self.weight_1 * (theta / self.period_1 + self.phase_1).sin()
            + self.weight_2 * (theta / self.period_2 + self.phase_2).sin();
        if self.shape > 1e-9 {
            wave = (self.shape * wave).tanh() / self.shape.tanh();
        }
        // The base drift breathes evenly; the fire is poured into a
        // concentrated aura band — the last thirty percent of the sweep
        // before the label for Inner, the first thirty percent out of the
        // rim for Outer. The trace runs outer to inner, so the sweep
        // fraction rises toward the label.
        let toward_label = (theta / self.sweep_theta).clamp(0.0, 1.0);
        let width = self.aura_width.clamp(0.05, 0.9);
        let aura = match self.placement {
            VariPitchPlacement::Even => 0.0,
            VariPitchPlacement::Inner => {
                let rise = ((toward_label - (1.0 - width * 1.5)) / width).clamp(0.0, 1.0);
                rise * rise * (3.0 - 2.0 * rise)
            }
            VariPitchPlacement::Outer => {
                let rise = (((width * 1.5) - toward_label) / width).clamp(0.0, 1.0);
                rise * rise * (3.0 - 2.0 * rise)
            }
        };
        // The fire carries its own, finer wave: the disc-wide bands are
        // too long to put more than a lick inside the aura, and a fire of
        // one lick reads as nothing. Shaped through the same definition.
        let mut fire_wave = (theta / self.fire_period + self.fire_phase).sin();
        if self.shape > 1e-9 {
            fire_wave = (self.shape * fire_wave).tanh() / self.shape.tanh();
        }
        1.0 + self.depth * wave + self.fire * aura * fire_wave
    }

    /// The sub-pixel radial wobble at `theta`; added to the drawn radius,
    /// never to the pitch integral.
    pub fn dither(&self, theta: f64) -> f64 {
        self.dither_amplitude * (self.dither_frequency * theta + self.dither_phase).sin()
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
        "single45vintage" => "single45vintage",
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
        /// How many rings the lead-out shows, or `None` to cut it at the
        /// lathe's own feed.
        ///
        /// A 45's lead-out is cranked to reach the lock in two or three
        /// revolutions however much room it has, so it is stated as a count
        /// and the gap falls out of the room. An album's is left running at
        /// [`SILENT_GROOVE_PITCH_MM`] and comes out as dozens of fine turns, which
        /// is the same band arrived at from the other end.
        /// The width of the perforated ring holding the knockout centre in,
        /// measured radially from the cutout's edge to the dink's. `None`
        /// where the profile has no dink to knock out.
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
            spindle_hole_diameter_mm: 7.5,
            dink_diameter_mm: Some(38.1),
            dink_perforation_mm: Some(DINK_PERFORATION_MM),
            outer_radius_px: 287,
        },
        // The same disc with the smaller label. Every recorded dimension is
        // `single45`'s, because the recorded area is the standard's and does
        // not move: what differs is the paper, and the band it leaves behind.
        //
        // Two label sizes have been in use since the format began, and the
        // plants publish both to this day — 84 mm from GZ, Memphis, Press On,
        // Precision and the UK houses, 92 mm from Gotta Groove, Pallas,
        // United and most of the American ones. Neither follows from the
        // hole: the same houses print one label for small-hole and large-hole
        // alike. So the two are declared separately, and a dinked RCA single
        // is this profile with the dink taken out, which is what it is.
        //
        // The smaller label is worth having for more than fidelity. It buys
        // 13 px of clearance the modern profile does not have, and the
        // clearance is the band the run-out and the locked groove are cut in.
        "single45vintage" => PhysicalProfile {
            name: "single45vintage",
            finished_diameter_mm: 174.6,
            margin_diameter_mm: 172.2,
            outer_recorded_diameter_mm: 168.3,
            inner_recorded_diameter_mm: 107.95,
            label_diameter_mm: 84.0,
            spindle_hole_diameter_mm: 7.5,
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
            spindle_hole_diameter_mm: 7.24,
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
            spindle_hole_diameter_mm: 7.24,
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
    // The knockout is measured from the dink inward. A caliper across the
    // cutout reads a molded edge. The plant specifies the perforation on each
    // side of it, so the format states the gap and derives the disc.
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
    // The playable band is the recorded area, and the recorded area is what
    // the format above says it is. There is no second set of numbers.
    //
    // There used to be two: the band in use was `label_radius + 14/16/18`
    // out to `margin_radius - 6`, sitting beside a pair derived from the
    // standard that only a hypothetical fourth profile ever reached. Two
    // answers to one question, and the one in use was the wrong one — it put
    // the last turn 2.4-3.5 mm inside the minimum recorded diameter, cutting
    // closer to the label than a plant would cut. A profile is true to the
    // format here because there is nowhere else for it to be.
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

    // A profile's own numbers always pass this; the overrides are what it is
    // here for. They arrive from a caller, unchecked until now, and every
    // band below is measured off them.
    if g.label_radius < 1 {
        bail!(
            "A label radius of {} is not a radius; the run-out is cut around the label.",
            g.label_radius
        );
    }
    if g.label_clearance < MIN_LABEL_CLEARANCE_PX {
        bail!(
            "A label clearance of {} px leaves a run-out of {:.2} px per turn, under the \
             {:.2} px the raster can separate. The run-out carries the second half of the \
             BRD1 stream, so its turns must not merge. The narrowest run-out that cuts is \
             {MIN_LABEL_CLEARANCE_PX} px, and the three profiles derive 26, 24, and 20.",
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

/// The radius of the locked groove: the label edge plus the clearance.
///
/// The one place the lock radius is derived. The lead-out geometry and the
/// programme floor both measure from it, so a reader that has read the prefix
/// reproduces the same circle.
pub fn lock_radius_px(record_profile: &str) -> Result<f64> {
    lock_radius_px_at(record_profile, LEAD_OUT_REVISION)
}

/// The radius of the locked groove at a lead-out geometry revision.
pub fn lock_radius_px_at(record_profile: &str, revision: u8) -> Result<f64> {
    let scale = pixels_per_mm(record_profile)?;
    if revision >= LEAD_OUT_REVISION_PRESSED {
        return Ok(finishing_groove_radius_mm(record_profile) * scale);
    }
    let g = resolve_record_geometry(record_profile, None, None, None)?;
    Ok(g.label_radius as f64 + LOCK_GROOVE_CLEARANCE_MM * scale)
}

/// The radius the programme's groove may not cut below.
///
/// This is the top of the lead-out a filled side keeps when the programme needs
/// the whole side: the lock, [`RUN_OUT_MIN_TURNS`] turns of run-out before it,
/// and the two silent-groove turns the sidecar carriers need. A side that
/// reaches this floor has left exactly that lead-out and no more, so the
/// run-out has closed to its two tightest rings and the silent groove is two
/// turns. The reserve follows from the profile's own scale, so a reader derives
/// the same floor from the descriptor without the fit's pitch.
pub fn programme_floor_radius(record_profile: &str) -> Result<f64> {
    programme_floor_radius_at(record_profile, LEAD_OUT_REVISION)
}

/// The programme floor at a lead-out geometry revision.
///
/// The pressed dead wax keeps the programme outside the radius that holds its
/// fewest lead-out turns at the least pitch, the silent groove, and the raster
/// clearance between them. A full side can cut inside the minimum inside
/// diameter of recording.
pub fn programme_floor_radius_at(record_profile: &str, revision: u8) -> Result<f64> {
    let lock = lock_radius_px_at(record_profile, revision)?;
    let silent = FILL_SILENT_GROOVE_MIN_TURNS * silent_groove_turn_separation_px(record_profile)?;
    if revision >= LEAD_OUT_REVISION_PRESSED {
        let lead_out =
            PRESSED_LEAD_OUT_MIN_TURNS * PRESSED_LEAD_OUT_MIN_MM * pixels_per_mm(record_profile)?;
        return Ok(lock + lead_out + silent + MIN_TURN_SEPARATION_PX);
    }
    Ok(lock + fill_run_out_min_descent() + silent)
}

/// The radius the programme's groove may not cut below, for a resolved
/// geometry. See [`programme_floor_radius`].
pub fn programme_inner_radius(record_profile: &str) -> Result<i32> {
    programme_inner_radius_at(record_profile, LEAD_OUT_REVISION)
}

/// The same, at a lead-out geometry revision.
pub fn programme_inner_radius_at(record_profile: &str, revision: u8) -> Result<i32> {
    Ok(programme_floor_radius_at(record_profile, revision)?.ceil() as i32)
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

    let g = resolve_record_geometry(record_profile, None, None, None)?;

    Ok(
        (payload_outer_radius(&g) as f64 - payload_inner_radius(&g) as f64).max(0.0)
            / (2.0 * PI * b_value),
    )
}

pub fn spiral_b_value_for_visible_turns(record_profile: &str, turns: f64) -> Result<f64> {
    if !(turns.is_finite() && turns > 0.0) {
        bail!("A positive finite visible turn count is required.");
    }

    let g = resolve_record_geometry(record_profile, None, None, None)?;

    Ok(
        ((payload_outer_radius(&g) as f64 - payload_inner_radius(&g) as f64).max(0.0)
            / (2.0 * PI * turns))
            .max(MIN_B_VALUE),
    )
}

/// Rendered pixels per millimetre of the finished disc, for this profile.
pub fn pixels_per_mm(record_profile: &str) -> Result<f64> {
    Ok(record_profile_def(record_profile)?.pixels_per_mm)
}

/// Centre-to-centre distance between silent groove turns, in rendered pixels.
///
/// Two pixels: one pixel of groove and one pixel of daylight between turns, so
/// the fine band reads as separate rings rather than one grey wall. One pixel
/// centre-to-centre would put the turns on shared pixels and merge them.
pub fn silent_groove_turn_separation_px(_record_profile: &str) -> Result<f64> {
    Ok(2.0)
}

/// The silent groove's pitch as a spiral `b`, for [`trace_record_spiral`].
pub fn silent_groove_spiral_pitch(record_profile: &str) -> Result<f64> {
    Ok((silent_groove_turn_separation_px(record_profile)? / (2.0 * PI)).max(MIN_B_VALUE))
}

pub fn validate_groove_span_fraction(span_fraction: f64) -> Result<f64> {
    if !(span_fraction.is_finite() && span_fraction > 0.0 && span_fraction <= 1.0) {
        bail!("a groove span fraction within 0..=1 is required, got {span_fraction}");
    }

    Ok(span_fraction)
}

/// The radius a cut of `span_fraction` is laid out to stop on.
///
/// This radius bounds the band that the *pitch* of the spiral is fitted
/// against. The groove trace runs from `payload_outer_radius` on the same `b`.
/// A decoder that rebuilds the full-band mask from the `b_value` of the
/// descriptor therefore reads an identical prefix. A cut whose payload exceeds
/// its nominal span runs on inward, as a long side runs into the run-out.
///
/// The inner end is the programme floor, not the registered payload inner
/// radius: a side that needs the whole band is allowed to reach down to the
/// lead-out it keeps, and the run-out shrinks to a sliver rather than the
/// programme stopping a band-width short of the label.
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

/// Centre-to-centre distance between adjacent turns of an Archimedean cut,
/// in rendered pixels. Compare against [`MIN_TURN_SEPARATION_PX`].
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

fn run_out_spiral_pitch_for_geometry(g: &RecordGeometry) -> f64 {
    (payload_inner_radius(g) - g.label_radius).max(1) as f64 / (2.0 * PI * RUN_OUT_TURNS.max(0.01))
}

pub fn lead_in_spiral_pitch_for_profile(record_profile: &str) -> Result<f64> {
    Ok(lead_in_spiral_pitch_for_geometry(&resolve_record_geometry(
        record_profile,
        None,
        None,
        None,
    )?))
}

/// The run-out's spiral `b`, which is now the lead-out's feed rather than a
/// clearance divided by a turn count.
pub fn run_out_spiral_pitch_for_profile(_record_profile: &str) -> Result<f64> {
    Ok((RUN_OUT_TURN_SEPARATION_PX / (2.0 * PI)).max(MIN_B_VALUE))
}

#[allow(dead_code)]
fn legacy_run_out_spiral_pitch_for_profile(record_profile: &str) -> Result<f64> {
    Ok(run_out_spiral_pitch_for_geometry(&resolve_record_geometry(
        record_profile,
        None,
        None,
        None,
    )?))
}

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

/// Traces the groove for any [`SpiralFamily`].
///
/// The Archimedean arm performs arithmetic identical to the historical
/// trace — every v2 record's pixel order is preserved bit for bit. The
/// vari-pitch arm cuts `r = outer − b·Θ(θ)` with Θ derived from the seed
/// (see [`vari_pitch_params`]); its mean pitch is the same `b`, so
/// capacity fitting against `b` carries over.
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
    let outer = trace_outer_radius.min(width.min(height) as f64 / 2.0 - 1.0);
    let inner = trace_inner_radius.max(0.0);
    let mut occupied = vec![0u8; width * height];
    let mut ordered = Vec::new();

    let vari = vari_pitch_params(family, ((outer - inner) / resolved_pitch).max(0.0));

    // The vari-pitch radius is the running integral of the local pitch —
    // shaped waves have no closed form — accumulated with the same steps
    // on encode and decode, so the two integrate identically. A constant
    // profile is the Archimedean arm, preserved bit for bit.
    trace_groove_into(
        &mut occupied,
        &mut ordered,
        width,
        height,
        center_x,
        center_y,
        start_angle,
        clockwise,
        outer,
        inner,
        pixel_gap,
        resolved_pitch,
        |theta, _radius| match &vari {
            None => GrooveStep {
                draw_offset: 0.0,
                local_pitch: resolved_pitch,
                factor: 1.0,
            },
            Some(params) => {
                let factor = params.pitch_factor(theta);
                GrooveStep {
                    draw_offset: params.dither(theta),
                    local_pitch: resolved_pitch * factor,
                    factor,
                }
            }
        },
    );

    Ok((occupied, ordered, center_x, center_y))
}

/// One step of a groove walk, as the profile at `(theta, radius)` describes it.
struct GrooveStep {
    /// Added to the drawn radius only, never to the descent. The vari-pitch
    /// arm uses it for its shaped wave.
    draw_offset: f64,
    /// Local pitch in pixels per radian, used to size the step.
    local_pitch: f64,
    /// Local pitch relative to the walk's base pitch. The descent integrates
    /// this, so `radius = start_radius - base_pitch * integral(factor)`.
    factor: f64,
}

/// Emit one pixel of a groove walk, first occurrence winning.
///
/// The walk emits every pixel its samples round to; [`join_groove_chain`]
/// closes the staircase afterwards, once the neighbours on both sides are
/// known, so the path can never be left broken.
fn emit_groove_pixel(
    occupied: &mut [u8],
    ordered: &mut Vec<usize>,
    width: usize,
    height: usize,
    center_x: f64,
    center_y: f64,
    radius: f64,
    angle: f64,
) {
    let x = js_round(center_x + radius * angle.cos());
    let y = js_round(center_y - radius * angle.sin());

    if x >= 0 && x < width as i32 && y >= 0 && y < height as i32 {
        let index = y as usize * width + x as usize;
        if occupied[index] == 0 {
            occupied[index] = 1;
            ordered.push(index);
        }
    }
}

/// Join a groove chain: remove a pixel only when the pixels on both sides of it
/// already touch.
///
/// The walk emits every pixel its samples round to, which along a turn draws a
/// staircase — `(x,y) → (x+1,y) → (x+1,y+1)`. The middle pixel is width the
/// groove does not need: the two it sits between are diagonal neighbours, which
/// count as a continuous path, so it is dropped and its place becomes the next
/// step along the groove. This is not a mode; it is the shape of the groove.
///
/// The test is local to the chain — a pixel is only removed when its neighbours
/// are already adjacent — so it can never open a gap. Only `ordered[start..]` is
/// touched, so a caller's earlier boundaries stay valid.
fn join_groove_chain(ordered: &mut Vec<usize>, width: usize, start: usize) {
    fn adjacent(left: usize, right: usize, width: usize) -> bool {
        let lx = (left % width) as i64;
        let ly = (left / width) as i64;
        let rx = (right % width) as i64;
        let ry = (right / width) as i64;
        (lx - rx).abs() <= 1 && (ly - ry).abs() <= 1
    }

    let mut kept: Vec<usize> = Vec::with_capacity(ordered.len() - start + 1);
    let protect = if start > 0 {
        kept.push(ordered[start - 1]);
        1
    } else {
        0
    };

    for &pixel in &ordered[start..] {
        kept.push(pixel);
        loop {
            let count = kept.len();
            if count < 3 {
                break;
            }
            let middle = count - 2;
            if middle < protect {
                break;
            }
            if adjacent(kept[count - 3], kept[count - 1], width) {
                kept.remove(middle);
            } else {
                break;
            }
        }
    }

    ordered.truncate(start - protect);
    ordered.extend_from_slice(&kept);
}

/// The one groove walk every spiral and band is traced by.
///
/// The walk carries an accumulated angle `theta`, its pitch integral
/// `theta_effective`, a radius and an angle. At each step it asks `profile`
/// for the local pitch at the current `(theta, radius)`, emits the pixel, and
/// advances by the common step of Section 6.1. The radius is always
/// `start_radius - base_pitch * theta_effective`, so a constant profile gives
/// the Archimedean spiral bit for bit and a varying one gives the local pitch
/// it asks for without a second stepping rule.
///
/// The caller owns `occupied` and `ordered`, so consecutive bands continue one
/// another: a programme, a silent groove and a run-out are one groove seen at three
/// pitches.
#[allow(clippy::too_many_arguments)]
fn trace_groove_into<P>(
    occupied: &mut [u8],
    ordered: &mut Vec<usize>,
    width: usize,
    height: usize,
    center_x: f64,
    center_y: f64,
    start_angle: f64,
    clockwise: bool,
    start_radius: f64,
    stop_radius: f64,
    pixel_gap: f64,
    base_pitch: f64,
    mut profile: P,
) -> (f64, f64)
where
    P: FnMut(f64, f64) -> GrooveStep,
{
    let mut theta = 0.0_f64;
    let mut theta_effective = 0.0_f64;
    let mut radius = start_radius;
    let mut angle = start_angle;
    let start = ordered.len();

    while radius >= stop_radius {
        let GrooveStep {
            draw_offset,
            local_pitch,
            factor,
        } = profile(theta, radius);
        let draw_radius = radius + draw_offset;

        emit_groove_pixel(
            occupied,
            ordered,
            width,
            height,
            center_x,
            center_y,
            draw_radius,
            angle,
        );

        let step = pixel_gap
            / (radius * radius + local_pitch * local_pitch)
                .sqrt()
                .max(1e-6);
        theta += step;
        theta_effective += factor * step;
        angle = start_angle + if clockwise { -theta } else { theta };
        radius = start_radius - base_pitch * theta_effective;
    }

    join_groove_chain(ordered, width, start);
    (angle, radius)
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

    let (_, traced, cx, cy) = trace_record_spiral(
        width,
        height,
        band_pitch,
        None,
        DEFAULT_START_ANGLE,
        1.0,
        false,
        band_outer_radius,
        band_inner_radius,
    )?;

    Ok(band_window(
        &traced,
        width,
        cx,
        cy,
        band_outer_radius,
        band_inner_radius,
        false,
    ))
}

/// A band traced from a given start angle, with the outer edge included or
/// excluded.
///
/// [`build_band_spiral_indices`] starts every band at [`DEFAULT_START_ANGLE`]
/// and drops the outer edge. The silent groove needs neither. It begins where the
/// programme left the groove, so it takes its start angle from that radius,
/// and it begins exactly on its outer edge because it is the same groove
/// continuing. Dropping that first turn would put its first addressable pixel
/// most of a revolution away from the programme's last.
///
/// The band is always Archimedean. A descriptor rides here, and a reader must
/// trace it before it knows the payload's family.
pub fn build_band_spiral_indices_at_angle(
    width: usize,
    height: usize,
    band_outer_radius: f64,
    band_inner_radius: f64,
    band_pitch: f64,
    start_angle: f64,
    include_outer_edge: bool,
) -> Result<Vec<usize>> {
    let (_, traced, center_x, center_y) = trace_record_spiral_with_family(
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

    Ok(band_window(
        &traced,
        width,
        center_x,
        center_y,
        band_outer_radius,
        band_inner_radius,
        include_outer_edge,
    ))
}

/// The contiguous window of a traced band that lies between its two radii.
///
/// The trace walks a continuous spiral, so its pixel list is itself continuous:
/// consecutive pixels touch. Trimming it by a *window* keeps that continuity.
/// Testing each pixel against its rounded radius instead punctures the outer
/// turn, because samples on either side of the radius round to either side of
/// it, and the band paints as dashes. The radius falls monotonically across the
/// walk, so the pixels outside the inner radius are a prefix and those outside
/// the outer radius are a suffix, and one slice takes the band between them.
fn band_window(
    traced: &[usize],
    width: usize,
    center_x: f64,
    center_y: f64,
    band_outer_radius: f64,
    band_inner_radius: f64,
    include_outer_edge: bool,
) -> Vec<usize> {
    let distance = |index: usize| {
        let x = (index % width) as f64 - center_x;
        let y = (index / width) as f64 - center_y;
        (x * x + y * y).sqrt()
    };

    let first = if include_outer_edge {
        0
    } else {
        traced
            .iter()
            .position(|&i| distance(i) < band_outer_radius)
            .unwrap_or(traced.len())
    };
    let last = traced
        .iter()
        .rposition(|&i| distance(i) > band_inner_radius)
        .map_or(first, |i| i + 1)
        .max(first);

    traced[first..last].to_vec()
}

/// The angle at which the programme's groove passes `target_radius`.
///
/// The silent groove takes the groove up where the programme leaves it, so the two
/// bands join into one groove. A band started at a fixed angle is a second
/// spiral inside the first.
pub fn groove_angle_at_radius(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    target_radius: f64,
    clockwise: bool,
) -> Result<f64> {
    let geometry = describe_record_profile(record_profile)?;
    let record_radius = width.min(height) as f64 / 2.0;
    let resolved_pitch = resolve_pitch(b_value, None)?;
    let bounded_outer_radius =
        (payload_outer_radius_from_geometry(&geometry) as f64).min(record_radius - 1.0);
    let vari = vari_pitch_params(family, (bounded_outer_radius / resolved_pitch).max(0.0));
    let mut swept_theta = 0.0_f64;
    let mut theta_effective = 0.0_f64;
    let mut angle = DEFAULT_START_ANGLE;
    let mut radius = bounded_outer_radius;

    while radius > target_radius && radius >= 0.0 {
        let (local_pitch, factor) = match &vari {
            None => (resolved_pitch, 1.0),
            Some(params) => {
                let factor = params.pitch_factor(swept_theta);
                (resolved_pitch * factor, factor)
            }
        };
        let theta_step = 1.0
            / (radius * radius + local_pitch * local_pitch)
                .sqrt()
                .max(1e-6);
        swept_theta += theta_step;
        theta_effective += factor * theta_step;
        angle = DEFAULT_START_ANGLE + if clockwise { -swept_theta } else { swept_theta };
        radius = match &vari {
            None => bounded_outer_radius - resolved_pitch * swept_theta,
            Some(_) => bounded_outer_radius - resolved_pitch * theta_effective,
        };
    }

    Ok(angle)
}

/// Where the silent groove hands the groove to the run-out.
///
/// The silent groove is cut at the lathe's own fine feed from the radius the
/// programme stopped at. It runs until it reaches the nominal run-out entry, or
/// until it has spent [`SILENT_GROOVE_MAX_TURNS`] turns, whichever is nearer the
/// programme. When the cap wins, the run-out begins higher up the side than the
/// profile's nominal entry and fills the extra room itself: the run-out is a
/// consequence of the silent groove not the other way round, so the two bands always
/// meet on the same groove.
pub fn silent_groove_inner_radius(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
) -> Result<f64> {
    silent_groove_inner_radius_at(record_profile, cut_inner_radius, LEAD_OUT_REVISION)
}

/// The same, at a lead-out geometry revision. The pressed dead wax hands the
/// groove to the lead-out at the entry of its run-out.
pub fn silent_groove_inner_radius_at(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    revision: u8,
) -> Result<f64> {
    let lead_out = lead_out_geometry_with_extent_at(
        record_profile,
        cut_inner_radius,
        LeadOutExtent::Fill,
        revision,
    )?;
    if revision >= LEAD_OUT_REVISION_PRESSED {
        return Ok(lead_out.entry_radius);
    }
    let entry = lead_out.entry_radius;
    Ok(match cut_inner_radius.filter(|radius| *radius > 0) {
        Some(cut) => {
            let travel =
                SILENT_GROOVE_MAX_TURNS * silent_groove_turn_separation_px(record_profile)?;
            let cut = f64::from(cut);
            (cut - travel).max(entry).min(cut)
        }
        None => entry,
    })
}

/// The silent groove band, as pixels in trace order.
///
/// Empty where the cut left no room for a turn. The band is the head of the
/// lead-out's one continuous groove, so its last pixel sits next to the first
/// pixel of the run-out.
pub fn build_silent_groove_spiral_indices(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: i32,
    clockwise: bool,
) -> Result<Vec<usize>> {
    build_silent_groove_spiral_indices_at(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        clockwise,
        LEAD_OUT_REVISION,
    )
}

/// The same, at the lead-out geometry revision that a record names.
#[allow(clippy::too_many_arguments)]
pub fn build_silent_groove_spiral_indices_at(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: i32,
    clockwise: bool,
    revision: u8,
) -> Result<Vec<usize>> {
    let trace = build_lead_out_trace_at(
        width,
        height,
        b_value,
        family,
        record_profile,
        Some(cut_inner_radius),
        LeadOutExtent::Fill,
        clockwise,
        revision,
    )?;
    let indices = trace.indices[..trace.silent_groove_end].to_vec();
    Ok(indices)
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

/// The run-out and the lock, as pixels in trace order.
///
/// This is the tail of the lead-out's one continuous groove: it starts on the
/// first pixel past the silent groove so the needle enters it from the silent groove
/// without a jump. The extent is derived, never declared: asking for the widest
/// band and letting it drop back a rung whenever a turn will not fit gives the
/// widest band that does fit, and that is a function of `cut_inner_radius`
/// alone — which sits in the BRD1 prefix, in the lead-in, where a decoder reads
/// it before it walks this band. So nothing new goes on the wire and the two
/// sides cannot disagree.
///
/// `None` is a record whose programme reached the label and declares no cut,
/// and gets the compact band.
pub fn build_run_out_spiral_indices(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    clockwise: bool,
) -> Result<Vec<usize>> {
    build_run_out_spiral_indices_at(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        clockwise,
        LEAD_OUT_REVISION,
    )
}

/// The same, at the lead-out geometry revision that a record names.
#[allow(clippy::too_many_arguments)]
pub fn build_run_out_spiral_indices_at(
    width: usize,
    height: usize,
    b_value: f64,
    family: &SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    clockwise: bool,
    revision: u8,
) -> Result<Vec<usize>> {
    let trace = build_lead_out_trace_at(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        LeadOutExtent::Fill,
        clockwise,
        revision,
    )?;
    let indices = trace.indices[trace.silent_groove_end..].to_vec();
    Ok(indices)
}

/// Where a profile's lead-out falls, in rendered pixels from the centre.
///
/// Three radii and a pitch, all of them consequences of the profile's scale
/// rather than of anything the programme did — which is what lets a carrier
/// declare a capacity before it knows what it will hold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeadOutGeometry {
    /// The closed circle the groove ends on.
    pub lock_radius: f64,
    /// Where the run-out begins, and so the outermost turn of the carrier.
    pub entry_radius: f64,
    /// How many turns of run-out stand above the lock.
    pub turns: f64,
    /// The gap between the innermost turn and the lock. Every gap above it is
    /// this one multiplied by [`RUN_OUT_TAPER`] once per turn.
    pub inner_gap: f64,
    /// The nominal centre-to-centre a single-turn band is cut at.
    pub turn_separation: f64,
}

impl LeadOutGeometry {
    /// How many turns of run-out stand above the lock.
    pub fn run_out_turns(&self) -> f64 {
        self.turns
    }

    /// The gaps between turns, outermost first.
    pub fn gaps(&self) -> Vec<f64> {
        let count = self.turns.max(0.0) as usize;
        (0..count)
            .map(|turn| lead_out_gap(count - 1 - turn, self.inner_gap, self.turn_separation))
            .collect()
    }
}

/// The gap above run-out turn `turn`, counting outward from the lock.
///
/// Each turn is [`RUN_OUT_TAPER`] times the one inside it up to
/// [`RUN_OUT_TURN_SEPARATION_PX`], and every turn above that sits at the
/// spacing. The taper is exponential: unclamped, a sixth turn is 24 px.
fn lead_out_gap(turn: usize, inner_gap: f64, coarse_gap: f64) -> f64 {
    (inner_gap * RUN_OUT_TAPER.max(1.0).powi(turn as i32)).min(coarse_gap.max(inner_gap))
}

/// How many turns to lay across the room the cut left, and where the band
/// begins.
///
/// The band begins at the ceiling, and the count is the ladder nearest the
/// room rather than the largest that fits under it. Anything the run-out does
/// not reach is silent groove at the fine feed, which costs five turns of ladder
/// per gap; the tracer spreads an overshoot across every gap instead.
///
/// A count that closes the tightest gap below [`MIN_TURN_SEPARATION_PX`] is
/// not taken: those turns do not resolve apart on the grid.
fn fill_run_out(lock_radius: f64, ceiling: f64, inner_gap: f64, coarse_gap: f64) -> (f64, f64) {
    let room = (ceiling - lock_radius).max(0.0);
    let mut turns = 1.0_f64;
    let mut nearest = f64::INFINITY;
    let mut candidate = 1.0_f64;

    loop {
        let reach = lead_out_descent(candidate, inner_gap, coarse_gap);
        let tightest = inner_gap * (room / reach.max(1e-9)).min(1.0);
        let distance = (reach - room).abs();

        if tightest >= MIN_TURN_SEPARATION_PX && distance < nearest {
            nearest = distance;
            turns = candidate;
        }

        if reach >= room {
            break;
        }

        candidate += 1.0;
    }

    (turns, ceiling.max(lock_radius))
}

/// The least run-out a filled side keeps before the locked groove, in turns.
///
/// The run-out is elastic: a side that stopped early opens it into many wide
/// rings, and a side that needs the whole band closes it toward this floor. It
/// never closes further. A run-out shorter than two turns is not a lead-in to
/// the lock, it is a seam between the silent groove and the lock, and the
/// needle arrives at the lock without the band that a real side has.
pub const RUN_OUT_MIN_TURNS: f64 = 2.0;

/// The tightest the run-out may close, centre to centre, in pixels.
///
/// The run-out is elastic: it opens toward [`RUN_OUT_TURN_SEPARATION_PX`] when
/// the programme stops early, and closes toward this when the side is full.
/// Two and a half pixels keeps a pixel of groove and a pixel of daylight with a
/// margin, so the two rings of the shortest run-out still resolve apart.
pub const RUN_OUT_MIN_TURN_SEPARATION_PX: f64 = 2.5;

/// How far a band of `turns` turns descends, from the lock outward.
fn lead_out_descent(turns: f64, inner_gap: f64, coarse_gap: f64) -> f64 {
    let count = turns.max(0.0) as usize;

    (0..count)
        .map(|turn| lead_out_gap(turn, inner_gap, coarse_gap))
        .sum()
}

/// The descent of the shortest run-out a filled side keeps, from the lock to
/// the run-out entry.
///
/// [`RUN_OUT_MIN_TURNS`] turns at the tightest separation the run-out may
/// close to. The trace distributes the descent across the rings by the taper,
/// so the innermost ring lands just above [`MIN_TURN_SEPARATION_PX`].
fn fill_run_out_min_descent() -> f64 {
    RUN_OUT_MIN_TURNS * RUN_OUT_MIN_TURN_SEPARATION_PX
}

/// How much room the lead-out is allowed to claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeadOutExtent {
    /// Never crosses the programme's band edge. Available on every record
    /// whatever it carries, which is what makes it the one a carrier can
    /// promise a capacity against.
    Compact,
    /// One turn wider, taken from room the programme did not use.
    ///
    /// A 7" or 10" carrying a single track stops far short of its own band
    /// edge and leaves most of the side unused; there is no reason for the
    /// lead-out to stay crammed against the label when nothing is competing
    /// for the vinyl above it. A 12" carrying an album has no such room, so
    /// this resolves back to [`LeadOutExtent::Compact`] when the cut is close.
    Extended,
    /// Two turns wider. The room for it only exists on a 7" or 10" carrying
    /// one track, which is the case it is for; anywhere else it runs into the
    /// cut and resolves back to whatever did fit.
    Wide,
    /// Three turns wider.
    ///
    /// A side carrying one short track stops less than halfway down and
    /// leaves the rest of the vinyl doing nothing. This spends that room on
    /// four widely spaced rings rather than leaving a bare annulus, and takes
    /// the byte capacity that comes with them.
    ExtraWide,
    /// Every turn the cut left room for: the band a record is cut with.
    ///
    /// The silent groove takes [`SILENT_GROOVE_MAX_TURNS`] and the run-out takes the rest
    /// at the coarse feed. A 12" cut a third of the way down has 60 mm
    /// between the programme and the label: twelve rings across it, against
    /// the four rings and forty turns of fine ladder the fixed rungs gave.
    ///
    /// A function of `cut_inner_radius` alone, so a decoder that has read the
    /// prefix reproduces it.
    Fill,
}

impl LeadOutExtent {
    /// Turns claimed above the compact band. [`LeadOutExtent::Fill`] does not
    /// name a count: it takes what the cut left, which is resolved against the
    /// record rather than declared here.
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

/// Resolve a profile's lead-out.
///
/// `cut_inner_radius` is the radius at which the groove of the programme
/// stopped. The run-out begins at that radius or at its own cap, whichever is
/// lower. A deep cut therefore leaves less space and gets a shorter run-out.
/// `None` selects the cap, which every cut that stops at the ordinary radius
/// gets.
pub fn lead_out_geometry(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
) -> Result<LeadOutGeometry> {
    lead_out_geometry_with_extent(record_profile, cut_inner_radius, LeadOutExtent::Compact)
}

/// The pressed dead wax's lead-out.
///
/// The run-out is cut at one constant pitch, as a lathe feeds it, from the
/// silent groove down to the locked groove at the finishing-groove radius. The
/// pitch is as near [`PRESSED_LEAD_OUT_NOMINAL_MM`] as a whole number of turns
/// allows and never under [`PRESSED_LEAD_OUT_MIN_MM`], so a short side carries
/// more turns and a full side keeps [`PRESSED_LEAD_OUT_MIN_TURNS`]. The land
/// inside the lock stays bare.
fn pressed_lead_out_geometry(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
) -> Result<LeadOutGeometry> {
    let g = resolve_record_geometry(record_profile, None, None, None)?;
    let scale = pixels_per_mm(record_profile)?;
    let lock_radius = lock_radius_px_at(record_profile, LEAD_OUT_REVISION_PRESSED)?;
    let nominal = PRESSED_LEAD_OUT_NOMINAL_MM * scale;
    let least = PRESSED_LEAD_OUT_MIN_MM * scale;
    let silent_step = silent_groove_turn_separation_px(record_profile)?;
    let cut = cut_inner_radius.filter(|radius| *radius > 0).map(f64::from);

    // Where the run-out begins. A filled lead-out hangs the silent groove from
    // the programme's edge and starts the run-out under it; a declared band
    // starts below the programme's band edge, or below the cut.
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
            // A declared band stays under the room that a filled lead-out
            // leaves its silent groove, so it never reaches above the fill.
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
    // One gap for every turn: `LeadOutGeometry::gaps` holds a gap at the
    // inner gap when the coarse gap equals it.
    Ok(LeadOutGeometry {
        lock_radius,
        entry_radius: entry,
        turns,
        inner_gap: pitch,
        turn_separation: pitch,
    })
}

/// The same, at a named extent.
///
/// [`LeadOutExtent::Extended`] adds the radial room of one turn above the
/// compact entry. The extent cap and the stop radius of the programme bound
/// that addition. The result is a function of `cut_inner_radius` alone, so a
/// decoder that has read the prefix out of the lead-in reproduces the geometry
/// from that radius.
pub fn lead_out_geometry_with_extent(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
) -> Result<LeadOutGeometry> {
    lead_out_geometry_with_extent_at(record_profile, cut_inner_radius, extent, LEAD_OUT_REVISION)
}

/// The same, at a lead-out geometry revision.
pub fn lead_out_geometry_with_extent_at(
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
    revision: u8,
) -> Result<LeadOutGeometry> {
    if revision >= LEAD_OUT_REVISION_PRESSED {
        return pressed_lead_out_geometry(record_profile, cut_inner_radius, extent);
    }
    let g = resolve_record_geometry(record_profile, None, None, None)?;
    let scale = pixels_per_mm(record_profile)?;
    let label_radius = g.label_radius as f64;

    let lock_radius = label_radius + LOCK_GROOVE_CLEARANCE_MM * scale;
    let turn_separation = RUN_OUT_TURN_SEPARATION_PX;

    // The run-out stops a silent groove header short of the cut rather than at a
    // fixed distance from the label. See [`SILENT_GROOVE_MAX_TURNS`].
    let silent_groove_step = silent_groove_turn_separation_px(record_profile)?;

    // Two caps apply, and the tighter cap holds. The turn count bounds the
    // groove that the carrier holds. The band of the programme bounds it
    // absolutely, because two grooves cannot share pixels and the cut takes
    // the pixels first. On a 7" the second cap holds: the recorded band of a
    // 45 is 31 mm wide and its label clearance is under 8 mm, so a lead-out
    // that asked for 13.5 mm would take a sixth of the programme.
    //
    // The band clears the edge of the programme by [`MIN_TURN_SEPARATION_PX`].
    // Each band rounds its own spiral onto the grid and dedups against itself
    // alone, so two bands at one radius round onto shared pixels, and the last
    // bytes of the payload return in the tone of the lead-out. The separation
    // floor is the distance at which two turns resolve apart.
    let compact_ceiling = payload_inner_radius(&g) as f64 - MIN_TURN_SEPARATION_PX;

    // How far out the band may reach. The compact extent stops at the edge of
    // the programme at every cut radius. A wider extent stops at the cut, which
    // is the one band above it. A side that carries one short track leaves
    // vinyl above the label, and a wider extent uses that space.
    //
    // The cut bounds every extent, and this code folds it into the ceiling
    // here rather than clamping afterwards. The turn count is chosen against
    // the ceiling, so a band that exceeds the ceiling drops a rung and keeps
    // its gaps.
    let cut_ceiling = cut_inner_radius
        .filter(|radius| *radius > 0)
        .map(|radius| radius as f64 - MIN_TURN_SEPARATION_PX);

    let ceiling = if extent.bonus_turns() > 0.0 {
        cut_ceiling.unwrap_or(compact_ceiling)
    } else {
        cut_ceiling.map_or(compact_ceiling, |cut| compact_ceiling.min(cut))
    };

    let inner_gap = RUN_OUT_INNER_GAP_PX;

    // The rungs stop at the cut. The filled band stops one header short of it.
    // A record that declares no cut ran its programme to the label, and it
    // leaves the silent groove with no room.
    //
    // The header leaves the first turn of the band in place. A side that ran to
    // the label has 3.5 mm between its last groove and the lock. A six-turn
    // header taken out of that distance puts the run-out on the lock groove.
    let ceiling = match (extent, cut_ceiling) {
        (LeadOutExtent::Fill, Some(cut)) => {
            // `cut` is the programme's edge less the raster clearance; the
            // silent groove hangs from the programme's edge itself. The
            // silent groove is flat at two turns whatever the pitch — the
            // sidecar carriers need it — and a cut that stopped well short of
            // the label has room for a third. Everything below is the run-out,
            // shrinking to a sliver before the lock as the programme takes the
            // side.
            let programme_edge = cut + MIN_TURN_SEPARATION_PX;
            let run_out_min = fill_run_out_min_descent();
            let room_turns =
                (programme_edge - lock_radius - run_out_min).max(0.0) / silent_groove_step.max(1.0);
            let silent_groove_turns = if room_turns >= FILL_SILENT_GROOVE_MAX_TURNS {
                FILL_SILENT_GROOVE_MAX_TURNS
            } else {
                FILL_SILENT_GROOVE_MIN_TURNS
            };
            (programme_edge - silent_groove_turns * silent_groove_step)
                .max(lock_radius + run_out_min)
                .min(programme_edge)
        }
        _ => ceiling,
    };

    let (base_turns, entry_radius) = if extent == LeadOutExtent::Fill {
        fill_run_out(lock_radius, ceiling, inner_gap, turn_separation)
    } else {
        // The innermost gap is fixed and each turn outside it is wider, so
        // another turn asks for room outward rather than a share of what the
        // band has. A turn that will not fit under the ceiling drops the band
        // back a rung rather than squeezing its gaps.
        let requested = 1.0 + extent.bonus_turns();
        let mut turns = 1.0_f64;
        let mut descent = lead_out_descent(1.0, inner_gap, turn_separation);

        let mut candidate = 2.0;
        while candidate <= requested {
            let reach = lead_out_descent(candidate, inner_gap, turn_separation);
            if lock_radius + reach > ceiling {
                break;
            }
            turns = candidate;
            descent = reach;
            candidate += 1.0;
        }

        // A single-turn band still has to fit, and on a 7" the label
        // clearance is tight enough that it may not. There is no rung to drop
        // back to, so it takes what room there is.
        (turns, (lock_radius + descent).min(ceiling).max(lock_radius))
    };

    // Twice the wide rings over the same descent: the run-out keeps its band
    // and its entry, and each turn sits closer to the one inside it. The inner
    // gap still clears the raster floor, so the ladder stays legible.
    let turns = base_turns * RUN_OUT_RING_FACTOR;

    Ok(LeadOutGeometry {
        lock_radius,
        entry_radius,
        turns,
        inner_gap,
        turn_separation,
    })
}

/// The traced capacity of the lead-out of a profile, in bytes, before the
/// declared capacity is applied.
///
/// The difference between this value and [`LEAD_OUT_BYTE_CAPACITY`] is the
/// surplus of the band: groove that is cut and addressable, and that the format
/// leaves unpromised.
pub fn lead_out_traced_byte_capacity(
    width: usize,
    height: usize,
    record_profile: &str,
) -> Result<u32> {
    let trace = trace_lead_out(
        width,
        height,
        record_profile,
        None,
        LeadOutExtent::Compact,
        DEFAULT_START_ANGLE,
        false,
        LEAD_OUT_REVISION,
    )?;

    let bytes = (trace.indices.len() as u64)
        .saturating_mul(u64::from(METADATA_BITS_PER_PIXEL))
        / 8;
    Ok(u32::try_from(bytes).unwrap_or(u32::MAX))
}

/// The lead-out as one continuous groove, in trace order.
#[derive(Debug, Clone)]
pub struct LeadOutTrace {
    /// Every pixel of the lead-out, in the order the needle walks them.
    pub indices: Vec<usize>,
    /// Where the silent groove ends and the run-out begins in [`Self::indices`].
    pub silent_groove_end: usize,
    /// Where the run-out ends and the lock begins in [`Self::indices`]. The
    /// sequence wraps here: a reader that walks off the end returns to this
    /// pixel, so the run-out is walked once and the lock forever.
    pub lock_start: usize,
}

/// The lead-out as one ordered pixel sequence, and the index the lock starts
/// at.
///
/// The band is one groove. The silent groove continues from the pixel after the
/// programme at the lathe's fine feed, the run-out takes over the moment the
/// silent groove reaches its entry, and the lock is the last revolution. The head
/// feeds down as a lathe cuts; the needle never jumps between bands.
///
/// The returned index is the boundary between the run-out and the lock, and the
/// sequence wraps at that index. A reader that passes the end of the sequence
/// returns to that index. A reader therefore passes the run-out once and
/// repeats the lock.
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

/// The same, at a named extent.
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

/// The same, at the lead-out geometry revision that a record names.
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
    revision: u8,
) -> Result<(Vec<usize>, usize)> {
    let trace = build_lead_out_trace_at(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        extent,
        clockwise,
        revision,
    )?;
    Ok((trace.indices, trace.lock_start))
}

/// Trace the whole lead-out, starting from the pixel after the programme.
///
/// The start angle is the angle at which the programme's groove passes
/// `cut_inner_radius`; it is read off the record's own `b_value` and spiral
/// family, so a reader retraces the join the writer cut.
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
    build_lead_out_trace_at(
        width,
        height,
        b_value,
        family,
        record_profile,
        cut_inner_radius,
        extent,
        clockwise,
        LEAD_OUT_REVISION,
    )
}

/// The same, at the lead-out geometry revision that a record names.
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
    revision: u8,
) -> Result<LeadOutTrace> {
    let start_angle = match cut_inner_radius.filter(|radius| *radius > 0) {
        Some(radius) => groove_angle_at_radius(
            width,
            height,
            b_value,
            family,
            record_profile,
            f64::from(radius),
            clockwise,
        )?,
        None => DEFAULT_START_ANGLE,
    };

    trace_lead_out(
        width,
        height,
        record_profile,
        cut_inner_radius,
        extent,
        start_angle,
        clockwise,
        revision,
    )
}

#[allow(clippy::too_many_arguments)]
fn trace_lead_out(
    width: usize,
    height: usize,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    extent: LeadOutExtent,
    start_angle: f64,
    clockwise: bool,
    revision: u8,
) -> Result<LeadOutTrace> {
    let geometry =
        lead_out_geometry_with_extent_at(record_profile, cut_inner_radius, extent, revision)?;
    let center_x = width as f64 / 2.0;
    let center_y = height as f64 / 2.0;
    let mut occupied = vec![0_u8; width * height];
    let mut ordered: Vec<usize> = Vec::new();

    let handoff = silent_groove_inner_radius_at(record_profile, cut_inner_radius, revision)?;
    let mut angle = start_angle;

    // The silent groove: the programme's groove continued at the lathe's own fine
    // feed, from the cut to the run-out entry. It is the same walk with a
    // constant pitch, so its first pixel is the programme's next and its last
    // is the run-out's first.
    if let Some(cut) = cut_inner_radius.filter(|radius| *radius > 0) {
        let cut = f64::from(cut);
        if cut > handoff + 0.5 {
            let pitch = silent_groove_spiral_pitch(record_profile)?;
            let (end_angle, _) = trace_groove_into(
                &mut occupied,
                &mut ordered,
                width,
                height,
                center_x,
                center_y,
                angle,
                clockwise,
                cut,
                handoff,
                1.0,
                pitch,
                |_theta, _radius| GrooveStep {
                    draw_offset: 0.0,
                    local_pitch: pitch,
                    factor: 1.0,
                },
            );
            angle = end_angle;
        }
    }
    let silent_groove_end = ordered.len();

    // The run-out. Its feed opens from the lock outward: each turn sits
    // [`RUN_OUT_TAPER`] times wider than the one inside it, so the groove is
    // still descending at full rate when it meets the lock and the lock ring
    // alone draws the ring. The whole descent is one integral of that feed, so
    // it continues the silent groove with no seam.
    let base_pitch = silent_groove_spiral_pitch(record_profile)?;
    let descent = (handoff - geometry.lock_radius).max(0.0);
    let gaps = geometry.gaps();
    let gap_total: f64 = gaps.iter().sum::<f64>().max(1e-9);

    // The radius each turn begins at, outermost first. Within a turn the feed
    // is constant, so the pitch at a radius is that turn's gap over a
    // revolution.
    let mut boundaries = Vec::with_capacity(gaps.len() + 1);
    boundaries.push(handoff);
    let mut taken = 0.0_f64;
    for gap in &gaps {
        taken += gap;
        boundaries.push(handoff - descent * taken / gap_total);
    }

    // Travel that continues inside [`LOCK_MERGE_PX`] lays a second row against
    // the lock circle, and the two rows read as one band two pixels wide. The
    // lock closes the ring from this radius.
    let stop_radius = geometry.lock_radius + LOCK_MERGE_PX;
    let (end_angle, _) = trace_groove_into(
        &mut occupied,
        &mut ordered,
        width,
        height,
        center_x,
        center_y,
        angle,
        clockwise,
        handoff,
        stop_radius,
        1.0,
        base_pitch,
        |_theta, radius| {
            let local_pitch = run_out_gap_at_radius(radius, &boundaries) / (2.0 * PI);
            GrooveStep {
                draw_offset: 0.0,
                local_pitch,
                factor: local_pitch / base_pitch,
            }
        },
    );
    let lock_start = ordered.len();

    // The lock: the feed is off. It is one revolution stepped at the circle's
    // own pixel count, so the last pixel of the ring is the neighbour of the
    // first and the groove closes on itself instead of leaving a seam where the
    // traversal wraps. It keeps the record's hand, so it continues the run-out
    // it was handed from.
    let lock_radius = geometry.lock_radius;
    let lock_pixels = js_round(2.0 * PI * lock_radius).max(1) as usize;
    let lock_step = 2.0 * PI / lock_pixels as f64;
    for index in 0..lock_pixels {
        let lock_angle = if clockwise {
            end_angle - lock_step * index as f64
        } else {
            end_angle + lock_step * index as f64
        };
        emit_groove_pixel(
            &mut occupied,
            &mut ordered,
            width,
            height,
            center_x,
            center_y,
            lock_radius,
            lock_angle,
        );
    }
    join_groove_chain(&mut ordered, width, lock_start);

    Ok(LeadOutTrace {
        indices: ordered,
        silent_groove_end,
        lock_start,
    })
}

/// The radial gap of the run-out turn that `radius` falls in.
///
/// `boundaries` descends from the entry (`boundaries[0]`) to the lock
/// (`boundaries.last()`), one entry per turn, so the turn around a radius is
/// the last boundary at or above it.
fn run_out_gap_at_radius(radius: f64, boundaries: &[f64]) -> f64 {
    let Some(last) = boundaries.len().checked_sub(2) else {
        return MIN_B_VALUE;
    };
    let mut turn = 0usize;
    while turn < last && radius < boundaries[turn + 1] {
        turn += 1;
    }
    (boundaries[turn] - boundaries[turn + 1]).max(MIN_B_VALUE)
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

/// The same mask, with the groove's hand named.
///
/// A reader must retrace the spiral exactly as it was cut, so handedness is
/// not a preference here — it is read off the descriptor
/// (`spiral_clockwise`) and passed straight through. `true` is what every
/// record written before the field existed carries, which is why the
/// function above still exists and still means what it always did.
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

/// The same mask, at the lead-out geometry revision that a record names: the
/// revision sets the programme floor that the mask stops at.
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
    revision: u8,
) -> Result<SpiralMask> {
    let g = resolve_record_geometry(record_profile, label_radius, label_clearance, outer_radius)?;
    let outer = payload_outer_radius(&g);
    // The same inner cut the renderer paints with: the programme may reach the
    // lead-out reserve, so the mask addresses down to the programme floor, not
    // the registered payload edge. A renderer and a reader that disagree on
    // this bound disagree on the last bytes of the stream.
    let inner = if label_radius.is_some() || label_clearance.is_some() {
        g.label_radius + g.label_clearance
    } else {
        programme_inner_radius_at(record_profile, revision)?
    };

    let (occupied, traced, cx, cy) = trace_record_spiral_with_family(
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

    for i in traced {
        if occupied[i] == 0 {
            continue;
        }

        let distance =
            (((i % width) as f64 - cx).powi(2) + ((i / width) as f64 - cy).powi(2)).sqrt();

        if distance <= inner as f64 {
            continue;
        }

        if distance < outer as f64 {
            kinds[i] = 1;
            ordered.push(i);
        } else {
            kinds[i] = 2;
        }
    }

    Ok(SpiralMask {
        b_value,
        spiral_family: *family,
        record_profile: g.record_profile,
        label_radius: g.label_radius,
        label_clearance: g.label_clearance,
        outer_radius: g.outer_radius,
        addressable_pixel_count: ordered.len(),
        ordered_pixel_indices: ordered,
        kinds,
    })
}

pub fn read_u16be(bytes: &[u8], offset: usize, label: &str) -> Result<u16> {
    let end = offset.checked_add(2).context("u16 offset overflow")?;
    let slice = bytes
        .get(offset..end)
        .with_context(|| format!("{label} is truncated"))?;

    Ok(u16::from_be_bytes(
        slice.try_into().expect("length checked"),
    ))
}

pub fn read_u32be(bytes: &[u8], offset: usize, label: &str) -> Result<u32> {
    let end = offset.checked_add(4).context("u32 offset overflow")?;
    let slice = bytes
        .get(offset..end)
        .with_context(|| format!("{label} is truncated"))?;

    Ok(u32::from_be_bytes(
        slice.try_into().expect("length checked"),
    ))
}

fn push_u32be(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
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
    let mut crc = 0xffff_ffff_u32;

    for &byte in bytes {
        crc ^= byte as u32;

        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }

    !crc
}

pub fn record_stream_header_end(bytes: &[u8]) -> Result<usize> {
    if bytes.len() < RECORD_STREAM_HEADER_LENGTH {
        bail!("record stream is too small");
    }

    if &bytes[..4] != RECORD_STREAM_MAGIC {
        bail!("record stream magic is invalid");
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
        let start = self.offset;
        let mut value = 0u64;
        let mut shift = 0u32;

        for byte_index in 0..10 {
            let byte = self.read_u8(label)?;
            let payload = u64::from(byte & 0x7f);

            if shift == 63 && payload > 1 {
                bail!("{label} exceeds u64 range");
            }

            value |= payload
                .checked_shl(shift)
                .with_context(|| format!("{label} shift overflow"))?;

            if byte & 0x80 == 0 {
                let consumed = self.offset - start;

                if consumed > 1 {
                    let minimum = 1u64 << (7 * (consumed - 1));
                    if value < minimum {
                        bail!("{label} uses non-canonical overlong varuint encoding");
                    }
                }

                return Ok(value);
            }

            shift += 7;

            if byte_index == 9 {
                bail!("{label} exceeds ten-byte varuint limit");
            }
        }

        unreachable!()
    }
}

fn container_name(code: u8, cursor: &mut WireCursor<'_>) -> Result<String> {
    match code {
        CONTAINER_ECDC => Ok(PAYLOAD_CONTAINER_ECDC.to_string()),
        CONTAINER_MOSS_NANO => Ok(PAYLOAD_CONTAINER_MOSS_NANO.to_string()),
        CONTAINER_EXTENSION => cursor.read_string("extension container name"),
        _ => bail!("unknown payload container code {code}"),
    }
}

/// Validate `codec_metadata` bytes: they must be valid UTF-8, syntactically
/// valid JSON, and (when shaped as a JSON object) must not duplicate any of the
/// three typed output-geometry fields, which now have dedicated descriptor
/// fields. The value is not required to be a JSON object.
pub fn validate_codec_metadata(bytes: &[u8]) -> Result<()> {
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

/// Validate a single `PayloadDescriptor`:
///
/// * the three output-geometry fields are all present together or all absent;
/// * when present, `block_samples > 0`, `output_samples > 0`, and
///   `output_offset_samples + output_samples <= block_samples` (checked);
/// * `codec_metadata`, when present, satisfies [`validate_codec_metadata`].
pub fn validate_payload_descriptor(descriptor: &PayloadDescriptor) -> Result<()> {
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

/// Verify that two payload descriptors are identical across every field. Used by
/// record construction to confirm that every revolution shares one descriptor
/// before storing it once. The error names the first differing field; callers
/// add the revolution index via `.with_context(...)`.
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

    let descriptor_count = cursor.read_u8("payload descriptor count")? as usize;

    if descriptor_count == 0 {
        bail!("payload descriptor count must not be zero");
    }

    if descriptor_count > MAX_PAYLOAD_DESCRIPTORS {
        bail!("payload descriptor count exceeds u8 range");
    }

    let mut payload_descriptors = Vec::with_capacity(descriptor_count);

    for descriptor_index in 0..descriptor_count {
        let container_code = cursor.read_u8("payload container code")?;
        let container = container_name(container_code, &mut cursor)?;
        let descriptor_flags = cursor.read_u8("payload descriptor flags")?;

        if descriptor_flags & !DESCRIPTOR_KNOWN_FLAGS != 0 {
            bail!("payload descriptor {descriptor_index} contains unknown flags");
        }

        let codec = if descriptor_flags & DESCRIPTOR_FLAG_CODEC != 0 {
            Some(cursor.read_string("payload descriptor codec")?)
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

        let codec_metadata = if descriptor_flags & DESCRIPTOR_FLAG_CODEC_METADATA != 0 {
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
                        "track gap {gap_index} first_revolution_index {first_revolution_index} is not strictly ascending after the previous track gap's {}",
                        previous.first_revolution_index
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

pub fn chunk_nonce_length_from_metadata(metadata: &RecordStreamMetadata) -> Result<Option<usize>> {
    Ok(metadata.encrypted.then_some(CHUNK_ENCRYPTION_NONCE_LENGTH))
}

pub fn chunk_nonce_length_from_metadata_bytes(bytes: &[u8]) -> Result<Option<usize>> {
    chunk_nonce_length_from_metadata(&decode_record_stream_metadata(bytes)?)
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
                    .map(|descriptor| {
                        descriptor
                            .container
                            .eq_ignore_ascii_case(PAYLOAD_CONTAINER_ECDC)
                            || descriptor
                                .container
                                .eq_ignore_ascii_case(PAYLOAD_CONTAINER_MOSS_NANO)
                    })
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
        format: "bitneedle-record-stream",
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

/// AAD for chunk encryption, in the final compact format: a domain separator
/// over the exact BRS1 metadata bytes. The wire holds no per-chunk index, count
/// or descriptor index, so the AAD binds the metadata bytes alone.
pub fn chunk_encryption_aad(metadata_bytes: &[u8]) -> Result<Vec<u8>> {
    let metadata_len = u32::try_from(metadata_bytes.len()).context("metadata exceeds u32")?;

    let mut out = Vec::with_capacity(CHUNK_ENCRYPTION_DOMAIN.len() + 4 + metadata_bytes.len());
    out.extend_from_slice(CHUNK_ENCRYPTION_DOMAIN);
    push_u32be(&mut out, metadata_len);
    out.extend_from_slice(metadata_bytes);

    Ok(out)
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
        .map_err(|_| anyhow!("failed to decrypt chunk payload"))
}

pub fn decrypt_record_stream_payloads_chacha20poly1305(
    document: &RecordStream,
    key: &[u8; CHUNK_ENCRYPTION_KEY_LENGTH],
) -> Result<Vec<Vec<u8>>> {
    if !document.metadata.encrypted {
        bail!("record stream is not encrypted");
    }

    let aad = chunk_encryption_aad(&document.metadata_bytes)?;

    document
        .chunks
        .iter()
        .map(|chunk| {
            let nonce = chunk
                .nonce
                .as_ref()
                .context("encrypted chunk is missing nonce")?;

            decrypt_chunk_payload_chacha20poly1305(key, nonce, &aad, &chunk.payload)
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

/// Verify that no chunk's bytes cross a payload-entry boundary. Skipped for
/// encrypted streams, since ciphertext lengths (plaintext + AEAD tag) don't
/// line up with the declared plaintext entry lengths.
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
                    "chunk {position} crosses payload-entry boundaries or lies outside the declared entries"
                )
            })?;

        chunk_offset = chunk_end;
    }

    Ok(())
}

pub fn parse_record_stream(bytes: &[u8]) -> Result<RecordStream> {
    let header_end = record_stream_header_end(bytes)?;
    let metadata_bytes = bytes[RECORD_STREAM_HEADER_LENGTH..header_end].to_vec();
    let metadata = decode_record_stream_metadata(&metadata_bytes)?;

    payload_descriptor_count_from_metadata(&metadata)?;
    validate_track_listing_metadata(&metadata)?;

    let encrypted = metadata.encrypted;
    let chunk_ranges = chunk::parse_chunk_section(bytes, header_end, encrypted)?;

    if chunk_ranges.is_empty() {
        bail!("record stream contains no chunks");
    }

    let mut chunks = Vec::with_capacity(chunk_ranges.len());

    for range in &chunk_ranges {
        if !chunk::verify_chunk_crc32(bytes, range) {
            bail!("chunk CRC32 mismatch");
        }

        chunks.push(Chunk {
            payload: bytes[range.payload_start..range.payload_end].to_vec(),
            crc32: range.crc32,
            nonce: range.nonce,
        });
    }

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
            let descriptor = &metadata.payload_descriptors[entry.payload_descriptor_index as usize];
            let end = entry
                .byte_offset
                .checked_add(entry.byte_length)
                .context("payload entry range overflow")?;

            validate_payload_entry_bytes(descriptor, &payload_bytes[entry.byte_offset..end])
                .with_context(|| format!("payload entry {} is invalid", entry.index))?;
        }
    }

    Ok(RecordStream {
        metadata,
        metadata_bytes,
        chunks,
    })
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
        bail!("record stream contains no chunks");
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

/// The type of an ordered programme region in the pre-decode programme map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ProgrammeRegionKind {
    /// A musical track, identified by its 1-based number and title.
    Track { number: usize, title: String },
    /// An inter-track GAP, recorded against the preceding musical track number
    /// (0 when the programme opens with a gap).
    Gap { after_track_number: usize },
}

/// One ordered region of the programme with exact PCM sample boundaries,
/// recoverable without neural/PCM decoding.
///
/// `radial_start_normalized` and `radial_end_normalized` give the radial
/// positions of the payload pixels of the region along the rendered Archimedean
/// spiral. `0.0` is the outer edge of the programme playback groove, and `1.0`
/// is the inner edge. Both values come from the equal-area spiral that the
/// renderer fills, in which each carrier pixel is one unit of annulus area,
/// traversed from the outer edge inward. Both values are therefore radial
/// progress.
///
/// `byte_fraction_start` and `byte_fraction_end` give the raw carrier-byte
/// fractions, as a diagnostic. Use the radial fields above for a radial
/// coordinate.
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

/// The complete pre-decode programme map: exact musical/GAP sample boundaries
/// and total duration in samples, derived from BRS1 metadata plus payload bytes
/// without decoding any codec.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgrammeMap {
    pub sample_rate: u32,
    pub channels: u8,
    pub total_samples: u64,
    pub regions: Vec<ProgrammeRegion>,
}

/// Exact per-channel PCM sample count represented by one payload entry,
/// without neural/PCM decoding.
///
/// ECDC entries are programme-time revolution units. Their compressed bytes are
/// packed continuously into the raster groove and do not correspond to one
/// geometric spiral turn. The shared descriptor's `output_samples` is therefore
/// the authoritative logical duration of an ECDC entry. The headerless entry
/// body is still parsed here so malformed framing is rejected.
///
/// GAP entries carry their own exact sample count in the GAP1 header.
fn entry_sample_count(descriptor: &PayloadDescriptor, bytes: &[u8]) -> Result<u64> {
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
        // This currently provides the canonical headerless-frame structural
        // parse. Its returned sample count is deliberately ignored: logical
        // programme duration comes from output_samples, not compressed frame
        // count or codec metadata field `fl`.
        ecdc::headerless_entry_sample_count(bytes, descriptor)
            .context("invalid headerless ECDC payload entry")?;

        let output_samples = descriptor
            .output_samples
            .filter(|samples| *samples > 0)
            .context("ECDC payload descriptor is missing positive output_samples")?;
        return Ok(u64::from(output_samples));
    }

    if descriptor
        .container
        .eq_ignore_ascii_case(PAYLOAD_CONTAINER_MOSS_NANO)
    {
        let output_samples = descriptor
            .output_samples
            .filter(|samples| *samples > 0)
            .context("programme payload descriptor is missing positive output_samples")?;
        return Ok(u64::from(output_samples));
    }

    bail!(
        "cannot determine sample count for container `{}`",
        descriptor.container
    )
}

/// Build the ordered pre-decode programme map from a parsed record stream.
///
/// Consecutive musical payload entries covered by the same track collapse into
/// one track region; each GAP entry becomes its own region. Sample boundaries
/// are exact and cumulative, so `total_samples` divided by the sample rate is
/// the authoritative programme duration.
/// Map a normalized carrier-pixel fraction (0 at the outer edge, 1 at the inner
/// edge of the payload annulus) to a normalized radial position along the
/// rendered Archimedean spiral. The renderer fills the annulus uniformly — one
/// carrier pixel per unit area, traversed outer→inner — so equal pixel fractions
/// correspond to equal swept area, and `r(f) = sqrt(r_out² − f·(r_out² − r_in²))`.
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
        bail!("cannot build programme map from an encrypted record stream; decrypt chunks first");
    }
    let resolved = resolve_payload_entries(
        &metadata.payload_entries,
        metadata.payload_descriptors.len(),
    )?;
    let payload_bytes = record_stream_payload_bytes(document);

    // Map each payload-entry index to the 1-based programme track that covers
    // it, or None when it is a track gap or an auxiliary entry outside both.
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

    // Map each payload-entry index to the 1-based track number its explicit
    // track gap follows. A gap's bytes are ordinary payload (commonly ECDC
    // ambient near-silence); classification comes from this metadata, not
    // from sniffing the descriptor's container.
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

    // The byte fraction equals the carrier-pixel fraction, at 3 bytes per
    // pixel. The radial position comes from the equal-area spiral that the
    // renderer fills. For an unknown profile, this code falls back to the
    // linear pixel fraction.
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
        let samples = entry_sample_count(descriptor, entry_bytes)
            .with_context(|| format!("invalid payload entry {}", entry.index))?;
        if samples == 0 {
            bail!(
                "payload entry {} resolved to zero logical samples",
                entry.index
            );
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
                // Extend the current track region when it is the same track.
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
                let after_track_number =
                    gap_after_track_of_entry[entry.index].with_context(|| {
                        format!(
                            "payload entry {} is not covered by any track or track gap",
                            entry.index
                        )
                    })?;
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

    fn push_u16be(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_be_bytes());
    }

    fn push_varuint(out: &mut Vec<u8>, mut value: u64) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;

            if value != 0 {
                byte |= 0x80;
            }

            out.push(byte);

            if value == 0 {
                break;
            }
        }
    }

    fn test_metadata() -> Vec<u8> {
        let mut out = Vec::new();
        out.push(RECORD_STREAM_METADATA_VERSION);
        out.push(0);
        out.push(1);
        out.push(CONTAINER_EXTENSION);
        push_u16be(&mut out, 4);
        out.extend_from_slice(b"TEST");
        out.push(0);
        push_u16be(&mut out, 2);
        push_varuint(&mut out, 9);
        push_varuint(&mut out, 16);
        push_u16be(&mut out, 2);
        push_u16be(&mut out, 3);
        out.extend_from_slice(b"One");
        push_u16be(&mut out, 3);
        out.extend_from_slice(b"Two");
        out
    }

    #[test]
    fn compact_binary_metadata_decodes() {
        let metadata = decode_record_stream_metadata(&test_metadata()).unwrap();

        assert_eq!(metadata.version, RECORD_STREAM_METADATA_VERSION);
        assert!(!metadata.encrypted);
        assert_eq!(metadata.payload_descriptors.len(), 1);
        assert_eq!(metadata.payload_descriptors[0].container, "TEST");
        assert_eq!(metadata.payload_entries.len(), 2);
        assert_eq!(metadata.payload_entries[0].byte_length, 9);
        assert_eq!(metadata.payload_entries[1].byte_length, 16);
        assert_eq!(metadata.tracks[0].title, "One");
        assert_eq!(metadata.tracks[1].first_revolution_index, 1);
        assert_eq!(metadata.tracks[1].revolution_count, 1);
    }

    /// Three entries, two single-entry tracks at positions 0 and 2 (explicit
    /// mappings, since the default position-equals-index mapping can't skip
    /// entry 1), and one track gap at entry 1 after track 0.
    fn test_metadata_with_track_gap() -> Vec<u8> {
        let mut out = Vec::new();
        out.push(RECORD_STREAM_METADATA_VERSION);
        out.push(METADATA_FLAG_TRACK_ENTRY_MAPPINGS | METADATA_FLAG_TRACK_GAPS);
        out.push(1);
        out.push(CONTAINER_EXTENSION);
        push_u16be(&mut out, 4);
        out.extend_from_slice(b"TEST");
        out.push(0);
        push_u16be(&mut out, 3);
        push_varuint(&mut out, 9);
        push_varuint(&mut out, 9);
        push_varuint(&mut out, 9);
        push_u16be(&mut out, 2);
        push_u16be(&mut out, 1);
        out.extend_from_slice(b"A");
        push_varuint(&mut out, 0);
        push_varuint(&mut out, 1);
        push_u16be(&mut out, 1);
        out.extend_from_slice(b"B");
        push_varuint(&mut out, 2);
        push_varuint(&mut out, 1);
        push_u16be(&mut out, 1); // track gap count
        push_varuint(&mut out, 1); // first_revolution_index
        push_varuint(&mut out, 1); // revolution_count
        push_varuint(&mut out, 0); // after_track_index
        out
    }

    #[test]
    fn track_gap_section_decodes_canonically() {
        let metadata = decode_record_stream_metadata(&test_metadata_with_track_gap()).unwrap();

        assert_eq!(metadata.track_gaps.len(), 1);
        assert_eq!(metadata.track_gaps[0].first_revolution_index, 1);
        assert_eq!(metadata.track_gaps[0].revolution_count, 1);
        assert_eq!(metadata.track_gaps[0].after_track_index, 0);
    }

    #[test]
    fn track_gap_section_absent_without_flag_yields_no_gaps() {
        // test_metadata() sets no flags at all, so there is no track-gap
        // section on the wire and none is read.
        let metadata = decode_record_stream_metadata(&test_metadata()).unwrap();
        assert!(metadata.track_gaps.is_empty());
    }

    #[test]
    fn track_gap_zero_revolution_count_is_rejected() {
        let mut bytes = test_metadata_with_track_gap();
        // Overwrite the gap's revolution_count varuint (the second of the
        // three trailing single-byte varuints) with zero.
        let len = bytes.len();
        bytes[len - 2] = 0;
        assert!(decode_record_stream_metadata(&bytes)
            .unwrap_err()
            .to_string()
            .contains("revolution count must be greater than zero"));
    }

    #[test]
    fn track_gap_invalid_after_track_index_is_rejected() {
        let mut bytes = test_metadata_with_track_gap();
        // Overwrite after_track_index (last byte) with an out-of-range track index.
        let len = bytes.len();
        bytes[len - 1] = 9;
        assert!(decode_record_stream_metadata(&bytes)
            .unwrap_err()
            .to_string()
            .contains("after_track_index"));
    }

    #[test]
    fn out_of_order_track_gaps_are_rejected() {
        let mut out = Vec::new();
        out.push(RECORD_STREAM_METADATA_VERSION);
        out.push(METADATA_FLAG_TRACK_ENTRY_MAPPINGS | METADATA_FLAG_TRACK_GAPS);
        out.push(1);
        out.push(CONTAINER_EXTENSION);
        push_u16be(&mut out, 4);
        out.extend_from_slice(b"TEST");
        out.push(0);
        push_u16be(&mut out, 4);
        push_varuint(&mut out, 9);
        push_varuint(&mut out, 9);
        push_varuint(&mut out, 9);
        push_varuint(&mut out, 9);
        push_u16be(&mut out, 1);
        push_u16be(&mut out, 1);
        out.extend_from_slice(b"A");
        push_varuint(&mut out, 0);
        push_varuint(&mut out, 1);
        push_u16be(&mut out, 2); // track gap count
                                 // Second gap's first_revolution_index (2) is not greater than the
                                 // first gap's (also 2): rejected as not strictly ascending.
        push_varuint(&mut out, 2);
        push_varuint(&mut out, 1);
        push_varuint(&mut out, 0);
        push_varuint(&mut out, 2);
        push_varuint(&mut out, 1);
        push_varuint(&mut out, 0);

        assert!(decode_record_stream_metadata(&out)
            .unwrap_err()
            .to_string()
            .contains("not strictly ascending"));
    }

    #[test]
    fn descriptor_reserved_flags_fail() {
        let mut metadata = test_metadata();
        let descriptor_flags_offset = 10;
        // 0x20 is above DESCRIPTOR_KNOWN_FLAGS (0x1F) and so remains reserved.
        metadata[descriptor_flags_offset] = 0x20;

        assert!(decode_record_stream_metadata(&metadata)
            .unwrap_err()
            .to_string()
            .contains("unknown flags"));
    }

    #[test]
    fn raw_container_code_is_not_current_format() {
        let mut metadata = test_metadata();
        metadata[3] = 0;

        assert!(decode_record_stream_metadata(&metadata)
            .unwrap_err()
            .to_string()
            .contains("unknown payload container code 0"));
    }

    #[test]
    fn compact_entries_resolve_offsets() {
        let entries = vec![
            PayloadEntryDescriptor {
                byte_length: 9,
                payload_descriptor_index: 0,
            },
            PayloadEntryDescriptor {
                byte_length: 16,
                payload_descriptor_index: 0,
            },
        ];

        let resolved = resolve_payload_entries(&entries, 1).unwrap();

        assert_eq!(resolved[0].byte_offset, 0);
        assert_eq!(resolved[1].byte_offset, 9);
    }

    #[test]
    fn rejects_overlong_varuint() {
        let mut metadata = test_metadata();
        let entry_length_offset = 13;
        metadata.splice(entry_length_offset..entry_length_offset + 1, [0x89, 0x00]);

        assert!(decode_record_stream_metadata(&metadata)
            .unwrap_err()
            .to_string()
            .contains("overlong"));
    }

    #[test]
    fn crc32_matches_standard_check_value() {
        assert_eq!(crc32_ieee(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn toned_capacity_is_not_rgb_capacity() {
        let bytes = 216_786;
        let rgb = payload_pixel_count_for_encoding(bytes, PayloadPixelEncoding::Rgb24).unwrap();
        let toned = payload_pixel_count_for_encoding(
            bytes,
            PayloadPixelEncoding::Toned { bits_per_pixel: 20 },
        )
        .unwrap();

        assert!(toned > rgb);
    }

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

    fn gap_descriptor() -> PayloadDescriptor {
        PayloadDescriptor::gap(48_000, 2).unwrap()
    }

    #[test]
    fn gap_descriptor_passes_validation() {
        let descriptor = gap_descriptor();

        assert_eq!(descriptor.container, PAYLOAD_CONTAINER_GAP);
        assert_eq!(descriptor.sample_rate, Some(48_000));
        assert_eq!(descriptor.channels, Some(2));
        assert_eq!(descriptor.codec.as_deref(), Some(PAYLOAD_CODEC_GAP));
        assert!(descriptor.block_samples.is_none());
        assert!(descriptor.output_offset_samples.is_none());
        assert!(descriptor.output_samples.is_none());
        assert!(descriptor.codec_metadata.is_none());
    }

    fn gap_entry_bytes() -> Vec<u8> {
        let sample_count = 24_000u64;
        let payload_byte_length = 256usize;
        let seed = 0x1234_5678u32;

        let mut out = Vec::with_capacity(payload_byte_length);
        out.extend_from_slice(gap::GAP_MAGIC);
        out.push(gap::GAP_VERSION);
        out.push(0); // flags
        out.extend_from_slice(&[0u8, 0u8]); // reserved
        out.extend_from_slice(&sample_count.to_be_bytes());
        out.extend_from_slice(&(payload_byte_length as u64).to_be_bytes());
        out.extend_from_slice(&seed.to_be_bytes());
        out.resize(payload_byte_length, 0);
        gap::fill_gap_quiet_filler(seed, &mut out[gap::GAP_HEADER_LENGTH..]);
        out
    }

    fn headerless_ecdc_test_entry(fill: u8, payload_len: usize) -> Vec<u8> {
        let payload_len = u32::try_from(payload_len).expect("test ECDC payload length exceeds u32");

        let mut entry = Vec::with_capacity(8 + payload_len as usize);
        entry.extend_from_slice(&payload_len.to_be_bytes());
        entry.extend_from_slice(&[0u8; 4]);
        entry.resize(8 + payload_len as usize, fill);
        entry
    }

    #[test]
    fn programme_map_computes_exact_boundaries_across_gap() {
        // Two programme-time ECDC revolutions, an explicit track gap (also a
        // normal ECDC revolution under the same shared descriptor — no GAP
        // container, no GAP1 payload), then two more track revolutions.
        let ecdc = ecdc_descriptor();
        let output_samples = u64::from(ecdc.output_samples.unwrap());
        let rev = headerless_ecdc_test_entry(0xAA, 10);
        let rev_len = rev.len();

        let mut payload = Vec::new();
        for _ in 0..5 {
            payload.extend_from_slice(&rev);
        }

        let metadata = RecordStreamMetadata {
            version: RECORD_STREAM_METADATA_VERSION,
            encrypted: false,
            payload_descriptors: vec![ecdc],
            payload_entries: vec![
                PayloadEntryDescriptor {
                    byte_length: rev_len,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: rev_len,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: rev_len,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: rev_len,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: rev_len,
                    payload_descriptor_index: 0,
                },
            ],
            tracks: vec![
                TrackDescriptor {
                    title: "Track A".to_owned(),
                    first_revolution_index: 0,
                    revolution_count: 2,
                },
                TrackDescriptor {
                    title: "Track B".to_owned(),
                    first_revolution_index: 3,
                    revolution_count: 2,
                },
            ],
            track_gaps: vec![TrackGapDescriptor {
                first_revolution_index: 2,
                revolution_count: 1,
                after_track_index: 0,
            }],
        };

        let document = RecordStream {
            metadata,
            metadata_bytes: Vec::new(),
            chunks: vec![Chunk {
                payload,
                crc32: 0,
                nonce: None,
            }],
        };

        let map = build_programme_map(&document, Some("single45")).unwrap();
        assert_eq!(map.total_samples, output_samples * 5);
        assert_eq!(map.regions.len(), 3);

        // Region 0: Track A spanning two revolutions.
        assert_eq!(
            map.regions[0].kind,
            ProgrammeRegionKind::Track {
                number: 1,
                title: "Track A".to_owned()
            }
        );
        assert_eq!(map.regions[0].start_sample, 0);
        assert_eq!(map.regions[0].end_sample, output_samples * 2);

        // Region 1: the explicit track gap after track 1, one revolution.
        assert_eq!(
            map.regions[1].kind,
            ProgrammeRegionKind::Gap {
                after_track_number: 1
            }
        );
        assert_eq!(map.regions[1].sample_count, output_samples);
        assert_eq!(map.regions[1].start_sample, output_samples * 2);
        assert_eq!(map.regions[1].end_sample, output_samples * 3);

        // Region 2: Track B.
        assert_eq!(
            map.regions[2].kind,
            ProgrammeRegionKind::Track {
                number: 2,
                title: "Track B".to_owned()
            }
        );
        assert_eq!(map.regions[2].end_sample, map.total_samples);

        // Radial anchors are real spiral positions: 0 at the outer edge, 1 at the
        // inner edge, strictly increasing across the programme, and bracketing the
        // gap. Byte fractions are retained only as a diagnostic.
        let total_bytes = (rev_len * 5) as f64;
        assert_eq!(map.regions[0].radial_start_normalized, 0.0);
        assert!(
            (map.regions[1].byte_fraction_start - (rev_len * 2) as f64 / total_bytes).abs() < 1e-12
        );
        assert!(map.regions[2].radial_end_normalized > 0.999);
        // Monotonic non-decreasing radial position across regions.
        for w in map.regions.windows(2) {
            assert!(w[1].radial_start_normalized >= w[0].radial_end_normalized - 1e-12);
        }
        // Equal-area spiral: radial position is distinct from the raw byte
        // fraction (outer turns hold more pixels, so near the outer edge the
        // radius advances more slowly than the byte fraction).
        assert!(map.regions[1].radial_start_normalized < map.regions[1].byte_fraction_start);
        assert!(map.regions[1].radial_start_normalized > 0.0);
    }

    #[test]
    fn gap_payload_round_trips_through_entry_validation() {
        let bytes = gap_entry_bytes();
        let descriptor = gap_descriptor();
        validate_payload_entry_bytes(&descriptor, &bytes).unwrap();
        assert_eq!(gap::gap_sample_count(&bytes).unwrap(), 24_000);
    }

    #[test]
    fn malformed_gap_entry_is_rejected() {
        let descriptor = gap_descriptor();
        // Legacy bare u64be sample counts are no longer valid GAP entries.
        assert!(validate_payload_entry_bytes(&descriptor, &24_000u64.to_be_bytes()).is_err());
        // Truncated / corrupted GAP1 bytes are rejected.
        let mut bytes = gap_entry_bytes();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        assert!(validate_payload_entry_bytes(&descriptor, &bytes).is_err());
    }

    #[test]
    fn musical_tracks_may_be_separated_by_an_explicit_track_gap() {
        // The track-gap entry is an ordinary ECDC payload entry, as the track
        // entries are. The explicit track_gaps metadata gives the
        // classification. The payload container carries no such marker.
        let metadata = RecordStreamMetadata {
            version: RECORD_STREAM_METADATA_VERSION,
            encrypted: false,
            payload_descriptors: vec![ecdc_descriptor()],
            payload_entries: vec![
                PayloadEntryDescriptor {
                    byte_length: 11,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: 17,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: 13,
                    payload_descriptor_index: 0,
                },
            ],
            tracks: vec![
                TrackDescriptor {
                    title: "Side A".to_owned(),
                    first_revolution_index: 0,
                    revolution_count: 1,
                },
                TrackDescriptor {
                    title: "Side B".to_owned(),
                    first_revolution_index: 2,
                    revolution_count: 1,
                },
            ],
            track_gaps: vec![TrackGapDescriptor {
                first_revolution_index: 1,
                revolution_count: 1,
                after_track_index: 0,
            }],
        };

        validate_track_listing_metadata(&metadata).unwrap();
    }

    #[test]
    fn an_untracked_entry_without_an_explicit_gap_is_rejected() {
        // Same shape as the previous test, but with no track_gaps entry:
        // there is no implicit "uncovered means gap" fallback any more.
        let metadata = RecordStreamMetadata {
            version: RECORD_STREAM_METADATA_VERSION,
            encrypted: false,
            payload_descriptors: vec![ecdc_descriptor()],
            payload_entries: vec![
                PayloadEntryDescriptor {
                    byte_length: 11,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: 17,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: 13,
                    payload_descriptor_index: 0,
                },
            ],
            tracks: vec![
                TrackDescriptor {
                    title: "Side A".to_owned(),
                    first_revolution_index: 0,
                    revolution_count: 1,
                },
                TrackDescriptor {
                    title: "Side B".to_owned(),
                    first_revolution_index: 2,
                    revolution_count: 1,
                },
            ],
            track_gaps: vec![],
        };

        let err = validate_track_listing_metadata(&metadata).unwrap_err();
        assert!(err
            .to_string()
            .contains("not covered by any track or track gap"));
    }

    #[test]
    fn track_must_not_cover_an_explicit_track_gap_entry() {
        // All three entries are ordinary ECDC payload entries under the same
        // descriptor. What is illegal is a track range and a track-gap range
        // both claiming the same entry — never a function of container.
        let metadata = RecordStreamMetadata {
            version: RECORD_STREAM_METADATA_VERSION,
            encrypted: false,
            payload_descriptors: vec![ecdc_descriptor()],
            payload_entries: vec![
                PayloadEntryDescriptor {
                    byte_length: 11,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: 17,
                    payload_descriptor_index: 0,
                },
                PayloadEntryDescriptor {
                    byte_length: 13,
                    payload_descriptor_index: 0,
                },
            ],
            tracks: vec![TrackDescriptor {
                title: "Wrong".to_owned(),
                first_revolution_index: 0,
                revolution_count: 3,
            }],
            track_gaps: vec![TrackGapDescriptor {
                first_revolution_index: 1,
                revolution_count: 1,
                after_track_index: 0,
            }],
        };

        assert!(validate_track_listing_metadata(&metadata).is_err());
    }

    fn encode_descriptor(out: &mut Vec<u8>, descriptor: &PayloadDescriptor) {
        let (code, extension) = match descriptor.container.as_str() {
            PAYLOAD_CONTAINER_ECDC => (CONTAINER_ECDC, None),
            PAYLOAD_CONTAINER_MOSS_NANO => (CONTAINER_MOSS_NANO, None),
            other => (CONTAINER_EXTENSION, Some(other)),
        };
        out.push(code);
        if let Some(name) = extension {
            push_u16be(out, name.len() as u16);
            out.extend_from_slice(name.as_bytes());
        }

        let mut flags = 0u8;
        if descriptor.codec.is_some() {
            flags |= DESCRIPTOR_FLAG_CODEC;
        }
        if descriptor.sample_rate.is_some() {
            flags |= DESCRIPTOR_FLAG_SAMPLE_RATE;
        }
        if descriptor.channels.is_some() {
            flags |= DESCRIPTOR_FLAG_CHANNELS;
        }
        if descriptor.block_samples.is_some() {
            flags |= DESCRIPTOR_FLAG_OUTPUT_GEOMETRY;
        }
        if descriptor.codec_metadata.is_some() {
            flags |= DESCRIPTOR_FLAG_CODEC_METADATA;
        }
        out.push(flags);

        if let Some(codec) = &descriptor.codec {
            push_u16be(out, codec.len() as u16);
            out.extend_from_slice(codec.as_bytes());
        }
        if let Some(sample_rate) = descriptor.sample_rate {
            out.extend_from_slice(&sample_rate.to_be_bytes());
        }
        if let Some(channels) = descriptor.channels {
            out.push(channels);
        }
        if let Some(block_samples) = descriptor.block_samples {
            out.extend_from_slice(&block_samples.to_be_bytes());
            out.extend_from_slice(&descriptor.output_offset_samples.unwrap().to_be_bytes());
            out.extend_from_slice(&descriptor.output_samples.unwrap().to_be_bytes());
        }
        if let Some(codec_metadata) = &descriptor.codec_metadata {
            out.extend_from_slice(&(codec_metadata.len() as u32).to_be_bytes());
            out.extend_from_slice(codec_metadata);
        }
    }

    fn metadata_with_descriptors(descriptors: &[PayloadDescriptor]) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(RECORD_STREAM_METADATA_VERSION);
        out.push(METADATA_FLAG_ENTRY_DESCRIPTOR_INDEXES);
        out.push(descriptors.len() as u8);
        for descriptor in descriptors {
            encode_descriptor(&mut out, descriptor);
        }
        // Two payload entries, one per descriptor index where possible.
        push_u16be(&mut out, 2);
        for index in 0..2u8 {
            push_varuint(&mut out, 8);
            out.push(index.min(descriptors.len() as u8 - 1));
        }
        push_u16be(&mut out, 1);
        push_u16be(&mut out, 3);
        out.extend_from_slice(b"One");
        out
    }

    #[test]
    fn ecdc_profile_descriptor_values() {
        let descriptor = ecdc_descriptor();
        assert_eq!(descriptor.block_samples, Some(64_960));
        assert_eq!(descriptor.output_offset_samples, Some(480));
        assert_eq!(descriptor.output_samples, Some(64_000));
        assert_eq!(ecdc::ECDC_BLOCK_SAMPLES, 64_960);
        assert_eq!(ecdc::ECDC_OUTPUT_OFFSET_SAMPLES, 480);
        assert_eq!(ecdc::ECDC_OUTPUT_SAMPLES, 64_000);
        // Trailing discarded samples are derived, not stored.
        assert_eq!(
            descriptor.block_samples.unwrap()
                - descriptor.output_offset_samples.unwrap()
                - descriptor.output_samples.unwrap(),
            480
        );
    }

    #[test]
    fn descriptor_with_all_fields_round_trips() {
        let descriptor = ecdc_descriptor();
        let bytes = metadata_with_descriptors(&[descriptor.clone()]);
        let metadata = decode_record_stream_metadata(&bytes).unwrap();
        assert_eq!(metadata.payload_descriptors[0], descriptor);
        assert_eq!(metadata.payload_entries[0].payload_descriptor_index, 0);
    }

    #[test]
    fn descriptor_without_optional_geometry_round_trips() {
        let descriptor = PayloadDescriptor::from_container(PAYLOAD_CONTAINER_ECDC);
        let bytes = metadata_with_descriptors(&[descriptor.clone()]);
        let metadata = decode_record_stream_metadata(&bytes).unwrap();
        assert_eq!(metadata.payload_descriptors[0], descriptor);
        assert!(metadata.payload_descriptors[0].block_samples.is_none());
        assert!(metadata.payload_descriptors[0].codec_metadata.is_none());
    }

    #[test]
    fn multiple_entries_reference_shared_descriptor() {
        let bytes = metadata_with_descriptors(&[ecdc_descriptor()]);
        let metadata = decode_record_stream_metadata(&bytes).unwrap();
        assert_eq!(metadata.payload_descriptors.len(), 1);
        assert_eq!(metadata.payload_entries.len(), 2);
        for entry in &metadata.payload_entries {
            assert_eq!(entry.payload_descriptor_index, 0);
        }
    }

    #[test]
    fn truncated_codec_metadata_is_rejected() {
        let mut bytes = metadata_with_descriptors(&[ecdc_descriptor()]);
        bytes.truncate(bytes.len() - 4);
        assert!(decode_record_stream_metadata(&bytes).is_err());
    }

    #[test]
    fn oversized_codec_metadata_length_is_rejected() {
        let descriptor = ecdc_descriptor();
        let mut out = Vec::new();
        out.push(RECORD_STREAM_METADATA_VERSION);
        out.push(0);
        out.push(1);
        // ECDC descriptor with only the codec-metadata flag, but a bogus huge length.
        out.push(CONTAINER_ECDC);
        out.push(DESCRIPTOR_FLAG_CODEC_METADATA);
        out.extend_from_slice(&((MAX_CODEC_METADATA_BYTES as u32) + 1).to_be_bytes());
        out.extend_from_slice(descriptor.codec_metadata.as_ref().unwrap());
        let err = decode_record_stream_metadata(&out).unwrap_err().to_string();
        assert!(err.contains("exceeds limit"));
    }

    #[test]
    fn valid_geometry_passes_validation() {
        validate_payload_descriptor(&ecdc_descriptor()).unwrap();
    }

    #[test]
    fn zero_block_length_is_rejected() {
        let mut descriptor = ecdc_descriptor();
        descriptor.block_samples = Some(0);
        assert!(validate_payload_descriptor(&descriptor).is_err());
    }

    #[test]
    fn zero_output_length_is_rejected() {
        let mut descriptor = ecdc_descriptor();
        descriptor.output_samples = Some(0);
        assert!(validate_payload_descriptor(&descriptor).is_err());
    }

    #[test]
    fn offset_plus_output_exceeding_block_is_rejected() {
        let mut descriptor = ecdc_descriptor();
        descriptor.output_offset_samples = Some(1_000);
        descriptor.output_samples = Some(64_000);
        // 1000 + 64000 = 65000 > 64960
        assert!(validate_payload_descriptor(&descriptor).is_err());
    }

    #[test]
    fn offset_plus_output_overflow_is_rejected() {
        let mut descriptor = ecdc_descriptor();
        descriptor.block_samples = Some(u32::MAX);
        descriptor.output_offset_samples = Some(u32::MAX);
        descriptor.output_samples = Some(u32::MAX);
        assert!(validate_payload_descriptor(&descriptor).is_err());
    }

    #[test]
    fn partial_geometry_presence_is_rejected() {
        let mut descriptor = ecdc_descriptor();
        descriptor.output_samples = None;
        assert!(validate_payload_descriptor(&descriptor).is_err());
    }

    #[test]
    fn absent_geometry_is_accepted() {
        validate_payload_descriptor(&PayloadDescriptor::from_container("TEST")).unwrap();
    }

    #[test]
    fn codec_metadata_valid_json_accepted() {
        validate_codec_metadata(br#"{"m":"encodec_48khz","nc":8}"#).unwrap();
    }

    #[test]
    fn codec_metadata_malformed_json_rejected() {
        assert!(validate_codec_metadata(br#"{"m":"#).is_err());
        // Empty bytes are not valid JSON, so empty codec metadata is rejected.
        assert!(validate_codec_metadata(b"").is_err());
    }

    #[test]
    fn codec_metadata_non_utf8_rejected() {
        assert!(validate_codec_metadata(&[0xff, 0xfe, 0x00]).is_err());
    }

    #[test]
    fn codec_metadata_duplicate_geometry_key_rejected() {
        assert!(validate_codec_metadata(br#"{"block_samples":64960}"#).is_err());
        assert!(validate_codec_metadata(br#"{"output_samples":64000}"#).is_err());
    }

    #[test]
    fn shared_descriptor_equality_detects_mismatch() {
        let a = ecdc_descriptor();
        validate_shared_payload_descriptor(&a, &a.clone()).unwrap();

        let mut b = a.clone();
        b.channels = Some(1);
        let err = validate_shared_payload_descriptor(&a, &b).unwrap_err();
        assert!(err.to_string().contains("channels"));

        let mut c = a.clone();
        c.codec_metadata = Some(b"{}".to_vec());
        let err = validate_shared_payload_descriptor(&a, &c).unwrap_err();
        assert!(err.to_string().contains("codec_metadata"));
    }

    #[test]
    fn ecdc_codec_metadata_is_deterministic_and_has_no_geometry() {
        let meta = ecdc::EcdcCodecMetadata {
            model: "encodec_48khz".to_owned(),
            num_codebooks: 8,
            lm: true,
            fp_scale: 8192,
            min_range: 2,
            bitstream_version: 2,
            lm_frame_length: 203,
        };
        let a = ecdc::ecdc_codec_metadata_json(&meta).unwrap();
        let b = ecdc::ecdc_codec_metadata_json(&meta).unwrap();
        assert_eq!(a, b);
        let text = std::str::from_utf8(&a).unwrap();
        assert!(!text.contains("block_samples"));
        assert!(!text.contains("output_offset_samples"));
        assert!(!text.contains("output_samples"));
        // Compact JSON: no spaces between tokens.
        assert!(!text.contains(": "));
        validate_codec_metadata(&a).unwrap();
    }

    fn vari(depth: f64, seed: u64, definition: f64) -> SpiralFamily {
        SpiralFamily::VariPitch {
            depth,
            seed,
            definition,
            sheen: 0.8,
            placement: VariPitchPlacement::Even,
            fire: 0.0,
            tuning: VariPitchTuning::default(),
        }
    }

    #[test]
    fn vari_pitch_params_are_deterministic_and_bounded() {
        let sweep = 2.0 * PI * 147.0; // a Westside-sized cut
        let family = vari(0.3, 0x0123_4567_89AB_CDEF, 0.7);
        let params = vari_pitch_params(&family, sweep).unwrap();
        assert_eq!(params, vari_pitch_params(&family, sweep).unwrap());
        assert!(vari_pitch_params(&SpiralFamily::Archimedean, sweep).is_none());

        // The banding scales to the cut: the short wave runs 4.6–6.2
        // cycles across the sweep, the long 1.8–2.6 (±2% micro jitter).
        let cycles_1 = sweep / params.period_1;
        let cycles_2 = sweep / params.period_2;
        assert!(
            (4.4..6.4).contains(&cycles_1),
            "short wave: {cycles_1} cycles"
        );
        assert!(
            (1.7..2.7).contains(&cycles_2),
            "long wave: {cycles_2} cycles"
        );

        // Sheen 0.8 keeps a fifth of the full dither amplitude.
        assert!((params.dither_amplitude - 0.34 * 0.2).abs() < 1e-12);

        // A short dubplate keeps the roundness floors instead.
        let short = vari_pitch_params(&vari(0.3, 1, 0.0), 2.0 * PI * 8.0).unwrap();
        assert!(short.period_1 / (2.0 * PI) >= 2.3 - 1e-9);
        assert!(short.period_2 / (2.0 * PI) >= 3.7 - 1e-9);

        // The local pitch never leaves b·[1 − depth, 1 + depth] — shaped,
        // enveloped, or not — so the groove always advances inward.
        for definition in [0.0, 0.5, 1.0] {
            for placement in [
                VariPitchPlacement::Even,
                VariPitchPlacement::Inner,
                VariPitchPlacement::Outer,
            ] {
                let family = SpiralFamily::VariPitch {
                    depth: 0.3,
                    seed: 0x0123_4567_89AB_CDEF,
                    definition,
                    sheen: 0.8,
                    placement,
                    // The fire pushes the bound: total swing depth + fire.
                    fire: 0.1,
                    tuning: VariPitchTuning::default(),
                };
                let shaped = vari_pitch_params(&family, sweep).unwrap();
                let mut theta = 0.0_f64;
                while theta < 2_000.0 {
                    let factor = shaped.pitch_factor(theta);
                    assert!(
                        (0.6 - 1e-9..=1.4 + 1e-9).contains(&factor),
                        "pitch factor {factor} at theta {theta}, definition                          {definition}, placement {placement:?}"
                    );
                    theta += 0.01;
                }
            }
        }

        // The fire pours only into its aura band: outside it, an inner or
        // outer fire cuts exactly like the fireless base.
        let with = |placement, fire| {
            vari_pitch_params(
                &SpiralFamily::VariPitch {
                    depth: 0.05,
                    seed: 7,
                    definition: 0.0,
                    sheen: 1.0,
                    placement,
                    fire,
                    tuning: VariPitchTuning::default(),
                },
                sweep,
            )
            .unwrap()
        };
        let base = with(VariPitchPlacement::Even, 0.0);
        let inner = with(VariPitchPlacement::Inner, 0.40);
        let outer = with(VariPitchPlacement::Outer, 0.40);
        // At the rim, which is theta 0, the inner fire holds the base pitch.
        // At the label, the outer fire holds the base pitch.
        assert!((inner.pitch_factor(0.0) - base.pitch_factor(0.0)).abs() < 1e-9);
        assert!((outer.pitch_factor(sweep) - base.pitch_factor(sweep)).abs() < 1e-9);
        // Inside its band the fire adds swing: the departure from 1.0 exceeds
        // the departure that the base reaches.
        let deep_inner = (0..200)
            .map(|i| (inner.pitch_factor(sweep * (0.85 + 0.15 * i as f64 / 200.0)) - 1.0).abs())
            .fold(0.0_f64, f64::max);
        let deep_outer = (0..200)
            .map(|i| (outer.pitch_factor(sweep * (0.15 * i as f64 / 200.0)) - 1.0).abs())
            .fold(0.0_f64, f64::max);
        assert!(deep_inner > 0.05, "inner fire never burned: {deep_inner}");
        assert!(deep_outer > 0.05, "outer fire never burned: {deep_outer}");
    }

    #[test]
    fn vari_pitch_micro_bits_only_nudge_the_cut() {
        let sweep = 2.0 * PI * 147.0;
        let base = vari_pitch_params(&vari(0.3, 0xAAAA_BBBB_0000_0000, 0.5), sweep).unwrap();
        let nudged = vari_pitch_params(&vari(0.3, 0xAAAA_BBBB_FFFF_FFFF, 0.5), sweep).unwrap();

        // The high bits match, so the character holds. The periods stay within
        // the ±2% micro jitter of each other, and the phases stay within the
        // small drift.
        assert!((base.period_1 / nudged.period_1 - 1.0).abs() < 0.05);
        assert!((base.period_2 / nudged.period_2 - 1.0).abs() < 0.05);
        assert!((base.phase_1 - nudged.phase_1).abs() < 0.15);
        assert!((base.phase_2 - nudged.phase_2).abs() < 0.15);

        // But the cut is not identical: every pressing is its own record.
        assert_ne!(base, nudged);
    }

    #[test]
    fn vari_pitch_mask_differs_from_archimedean_but_matches_itself() {
        let family = SpiralFamily::VariPitch {
            depth: 0.3,
            seed: 42,
            definition: 0.6,
            sheen: 0.8,
            placement: VariPitchPlacement::Even,
            fire: 0.0,
            tuning: VariPitchTuning::default(),
        };
        let vari =
            build_spiral_mask_with_family(576, 576, 0.6, &family, "single45", None, None, None)
                .unwrap();
        let vari_again =
            build_spiral_mask_with_family(576, 576, 0.6, &family, "single45", None, None, None)
                .unwrap();
        let archimedean = build_spiral_mask(576, 576, 0.6, "single45", None, None, None).unwrap();

        assert_eq!(
            vari.ordered_pixel_indices, vari_again.ordered_pixel_indices,
            "the same seed must retrace the identical groove"
        );
        assert_ne!(
            vari.ordered_pixel_indices, archimedean.ordered_pixel_indices,
            "vari-pitch must actually change the cut"
        );

        // Mean pitch is the same b, so capacity stays comparable: within a
        // few percent of the Archimedean mask at the same b.
        let ratio =
            vari.addressable_pixel_count as f64 / archimedean.addressable_pixel_count as f64;
        assert!(
            (0.9..1.1).contains(&ratio),
            "vari-pitch capacity drifted: {ratio}"
        );
    }

    #[test]
    fn vari_pitch_rejects_nan_and_out_of_range_depth() {
        for depth in [f64::NAN, 0.0, -0.1, 0.46] {
            assert!(
                SpiralFamily::VariPitch {
                    depth,
                    seed: 1,
                    definition: 0.0,
                    sheen: 0.5,
                    placement: VariPitchPlacement::Even,
                    fire: 0.0,
                    tuning: VariPitchTuning::default(),
                }
                .validate()
                .is_err(),
                "depth {depth} must be refused"
            );
        }
        assert!(SpiralFamily::VariPitch {
            depth: 0.45,
            seed: 1,
            definition: 1.0,
            sheen: 1.0,
            placement: VariPitchPlacement::Outer,
            fire: 0.0,
            tuning: VariPitchTuning::default(),
        }
        .validate()
        .is_ok());
        assert!(SpiralFamily::VariPitch {
            depth: 0.3,
            seed: 1,
            definition: 1.2,
            sheen: 0.5,
            placement: VariPitchPlacement::Even,
            fire: 0.0,
            tuning: VariPitchTuning::default(),
        }
        .validate()
        .is_err());
        assert!(SpiralFamily::VariPitch {
            depth: 0.3,
            seed: 1,
            definition: 0.5,
            sheen: 1.4,
            placement: VariPitchPlacement::Even,
            fire: 0.0,
            tuning: VariPitchTuning::default(),
        }
        .validate()
        .is_err());
    }

    #[test]
    fn label_clearance_floor_is_the_run_out_at_the_separation_limit() {
        assert_eq!(
            MIN_LABEL_CLEARANCE_PX,
            (RUN_OUT_TURNS * MIN_TURN_SEPARATION_PX) as i32,
            "the floor is four run-out turns at the raster's separation limit, \
             not a number of its own"
        );
    }

    #[test]
    fn every_profile_clears_the_label_clearance_floor() {
        for name in known_record_profile_names() {
            let g = describe_record_profile(name).unwrap();
            let clearance = g.payload_inner_radius - g.label_radius;
            assert!(
                clearance >= MIN_LABEL_CLEARANCE_PX,
                "{name} derives a clearance of {clearance} px, under the floor"
            );
        }
    }

    #[test]
    fn a_profile_run_out_lands_on_the_recorded_band_the_standard_registers() {
        // The run-out is the gap between the minimum inside diameter of
        // recording and the label trim. Nothing chooses its width; it is what
        // those two leave, and it must survive the rounding to whole pixels.
        for (name, finished_mm, inner_recorded_mm, label_mm) in [
            ("single45", 174.6_f64, 107.95_f64, 92.1_f64),
            ("ten", 250.825, 120.65, 100.0),
            ("lp", 301.6, 120.65, 100.0),
        ] {
            let g = describe_record_profile(name).unwrap();
            let pixels_per_mm = g.outer_radius as f64 / (finished_mm / 2.0);
            let drawn_mm = (g.payload_inner_radius - g.label_radius) as f64 / pixels_per_mm;
            let registered_mm = (inner_recorded_mm - label_mm) / 2.0;
            assert!(
                (drawn_mm - registered_mm).abs() <= 1.0 / pixels_per_mm,
                "{name} cuts a run-out of {drawn_mm:.4} mm against the registered \
                 {registered_mm:.4} mm, further out than one pixel of rounding"
            );
        }
    }

    #[test]
    fn a_clearance_under_the_floor_is_refused() {
        let err = resolve_record_geometry("single45", None, Some(MIN_LABEL_CLEARANCE_PX - 1), None)
            .expect_err("a run-out whose turns merge is not a run-out");
        assert!(err.to_string().contains("label clearance"), "{err}");
    }

    #[test]
    fn the_registered_clearances_are_accepted() {
        for (name, clearance) in [("single45", 26), ("ten", 24), ("lp", 20)] {
            assert!(
                resolve_record_geometry(name, None, Some(clearance), None).is_ok(),
                "{name} refused its own clearance of {clearance}"
            );
        }
    }
}

#[cfg(test)]
mod dink_cutout_tests {
    use super::*;

    /// The knockout is the dink less a perforation either side of it. A
    /// caliper across a real one reads 35; the gap it is derived from is what
    /// the plant specifies.
    #[test]
    fn the_knockout_is_the_dink_less_a_perforation_each_side() {
        let geometry = describe_record_profile("single45").expect("single45 resolves");
        let scale = pixels_per_mm("single45").expect("single45 has a scale");

        let dink = geometry.dink_radius.expect("a 45 has a dink");
        let cutout = geometry
            .dink_cutout_radius
            .expect("a 45's dink has a knockout inside it");

        assert!(
            cutout < dink,
            "the knockout sits inside the dink, not around it: {cutout} vs {dink}"
        );

        let gap_mm = (dink - cutout) as f64 / scale;
        assert!(
            (gap_mm - DINK_PERFORATION_MM).abs() < 0.5,
            "the perforation should be {DINK_PERFORATION_MM} mm, measured {gap_mm:.2}"
        );
    }

    /// Three concentric features, in order. A record that reports a knockout
    /// outside its dink, or one swallowing the spindle hole, is not a record.
    #[test]
    fn the_three_centre_features_nest() {
        let geometry = describe_record_profile("single45").expect("single45 resolves");

        assert!(geometry.spindle_hole_radius < geometry.dink_cutout_radius.expect("a knockout"));
        assert!(
            geometry.dink_cutout_radius.expect("a knockout")
                < geometry.dink_radius.expect("a dink")
        );
        assert!(geometry.dink_radius.expect("a dink") < geometry.label_radius);
    }

    /// No dink, no knockout. The two are declared together or not at all.
    #[test]
    fn a_profile_without_a_dink_has_nothing_to_knock_out() {
        for profile in ["ten", "lp"] {
            let geometry = describe_record_profile(profile).expect("profile resolves");
            assert_eq!(geometry.dink_radius, None, "{profile} has no dink");
            assert_eq!(
                geometry.dink_cutout_radius, None,
                "{profile} has no knockout either"
            );
        }
    }
}

#[cfg(test)]
mod lead_out_tests {
    use super::*;

    /// The promise the carrier makes. Every profile keeps it, or the constant
    /// is wrong and a writer that trusted it has written off the end of a
    /// record.
    #[test]
    fn every_profile_holds_the_declared_capacity() {
        for profile in known_record_profile_names() {
            let held = lead_out_traced_byte_capacity(DEFAULT_WIDTH, DEFAULT_HEIGHT, profile)
                .expect("profile traces a lead-out");
            assert!(
                held >= LEAD_OUT_BYTE_CAPACITY,
                "{profile} holds {held} bytes against a declared {LEAD_OUT_BYTE_CAPACITY}"
            );
        }
    }

    /// The lead-out never takes a pixel the programme could have used. On a
    /// 7" this is the cap that bites: its label clearance is under 8 mm and
    /// the run-out would ask for 13.5.
    #[test]
    fn the_lead_out_stops_at_the_programmes_edge() {
        for profile in known_record_profile_names() {
            let geometry = describe_record_profile(profile).expect("profile resolves");
            let lead_out = lead_out_geometry(profile, None).expect("profile has a lead-out");
            assert!(
                lead_out.entry_radius <= geometry.payload_inner_radius as f64,
                "{profile} starts its run-out at {:.1}, inside the programme band at {}",
                lead_out.entry_radius,
                geometry.payload_inner_radius
            );
            assert!(
                lead_out.lock_radius > geometry.label_radius as f64,
                "{profile} cuts its lock groove into the label"
            );
        }
    }

    /// It is one groove, so it is one sequence: the lock follows the run-out
    /// with nothing in between, and the wrap point is inside the band rather
    /// than at its start.
    #[test]
    fn the_lock_follows_the_run_out_in_one_sequence() {
        for profile in known_record_profile_names() {
            let (indices, lock_start) = build_lead_out_indices(
                DEFAULT_WIDTH,
                DEFAULT_HEIGHT,
                run_out_spiral_pitch_for_profile(profile).expect("profile has a run-out pitch"),
                &SpiralFamily::Archimedean,
                profile,
                None,
                false,
            )
            .expect("profile traces a lead-out");
            assert!(lock_start > 0, "{profile} has no run-out above its lock");
            assert!(
                lock_start < indices.len(),
                "{profile} has no lock groove at the end of its run-out"
            );
        }
    }

    /// The extended band takes one more turn from room the programme did not
    /// use, and never a pixel the programme did use.
    #[test]
    fn the_extended_band_takes_only_room_the_cut_left() {
        for profile in known_record_profile_names() {
            let geometry = describe_record_profile(profile).expect("profile resolves");
            let short_cut = geometry.payload_outer_radius
                - ((geometry.payload_outer_radius - geometry.payload_inner_radius) as f64 * 0.33)
                    as i32;

            let compact = lead_out_geometry_with_extent(profile, None, LeadOutExtent::Compact)
                .expect("compact resolves");
            let mut previous = compact.entry_radius;
            let mut grew = false;
            for extent in [
                LeadOutExtent::Extended,
                LeadOutExtent::Wide,
                LeadOutExtent::ExtraWide,
            ] {
                let wider = lead_out_geometry_with_extent(profile, Some(short_cut), extent)
                    .expect("extent resolves");
                // A rung that will not fit under the cut drops back rather
                // than squeezing, so an extent may repeat the one inside it.
                // What it may never do is come out narrower.
                assert!(
                    wider.entry_radius >= previous,
                    "{profile} {extent:?} came out narrower than the extent inside it"
                );
                grew |= wider.entry_radius > compact.entry_radius;
                assert!(
                    wider.entry_radius <= short_cut as f64 - MIN_TURN_SEPARATION_PX,
                    "{profile} {extent:?} extended into the programme's own groove"
                );
                assert_eq!(
                    wider.lock_radius, compact.lock_radius,
                    "{profile} {extent:?} moved its lock groove"
                );
                previous = wider.entry_radius;
            }
            assert!(grew, "{profile} gained no room at any extent");

            let extended =
                lead_out_geometry_with_extent(profile, Some(short_cut), LeadOutExtent::Extended)
                    .expect("extended resolves");

            assert!(
                extended.entry_radius > compact.entry_radius,
                "{profile} gained no room from a cut that stopped at {short_cut}"
            );
            assert!(
                extended.entry_radius <= short_cut as f64 - MIN_TURN_SEPARATION_PX,
                "{profile} extended into the programme's own groove"
            );
            assert_eq!(
                extended.lock_radius, compact.lock_radius,
                "{profile} moved its lock groove"
            );
        }
    }

    /// Without a cut to take room from there is no room, so the extended band
    /// is the compact one. A reader that guesses wrong still walks the same
    /// pixels.
    #[test]
    fn the_extended_band_falls_back_when_there_is_no_room() {
        for profile in known_record_profile_names() {
            let compact = lead_out_geometry_with_extent(profile, None, LeadOutExtent::Compact)
                .expect("compact resolves");
            let programme_edge = describe_record_profile(profile)
                .expect("profile resolves")
                .payload_inner_radius as f64;

            for extent in [
                LeadOutExtent::Extended,
                LeadOutExtent::Wide,
                LeadOutExtent::ExtraWide,
            ] {
                let wider =
                    lead_out_geometry_with_extent(profile, None, extent).expect("extent resolves");
                // With no cut declared there is no room to claim, so a wider
                // extent takes only what fits inside the programme's own band
                // — never a pixel the cut might have wanted.
                assert!(
                    wider.entry_radius <= programme_edge - MIN_TURN_SEPARATION_PX,
                    "{profile} {extent:?} claimed room from a cut it was never told about"
                );
                assert_eq!(
                    wider.lock_radius, compact.lock_radius,
                    "{profile} {extent:?} moved its lock groove"
                );
            }
        }
    }

    /// Both variants keep the promise, so a writer does not have to know
    /// which one it is looking at to know what it can store.
    #[test]
    fn both_extents_hold_the_declared_capacity() {
        for profile in known_record_profile_names() {
            let geometry = describe_record_profile(profile).expect("profile resolves");
            let short_cut = geometry.payload_outer_radius
                - ((geometry.payload_outer_radius - geometry.payload_inner_radius) as f64 * 0.33)
                    as i32;

            for (name, extent, cut) in [
                ("compact", LeadOutExtent::Compact, None),
                ("extended", LeadOutExtent::Extended, Some(short_cut)),
                ("wide", LeadOutExtent::Wide, Some(short_cut)),
                ("extra wide", LeadOutExtent::ExtraWide, Some(short_cut)),
            ] {
                let (indices, _) = build_lead_out_indices_with_extent(
                    DEFAULT_WIDTH,
                    DEFAULT_HEIGHT,
                    run_out_spiral_pitch_for_profile(profile).expect("profile has a run-out pitch"),
                    &SpiralFamily::Archimedean,
                    profile,
                    cut,
                    extent,
                    false,
                )
                .expect("profile traces a lead-out");
                let held = u32::try_from(indices.len() / 2).unwrap_or(u32::MAX);

                assert!(
                    held >= LEAD_OUT_BYTE_CAPACITY,
                    "{profile} {name} holds {held} against a declared {LEAD_OUT_BYTE_CAPACITY}"
                );
            }
        }
    }

    /// The taper throws the outer turn wide by taking room from the inner
    /// one, so the tightest gap is the one that has to be checked. Below the
    /// raster floor two turns stop resolving apart and the band reads as a
    /// smear.
    #[test]
    fn the_taper_never_closes_a_gap_below_the_raster_floor() {
        for profile in known_record_profile_names() {
            let geometry = describe_record_profile(profile).expect("profile resolves");
            let short_cut = geometry.payload_outer_radius
                - ((geometry.payload_outer_radius - geometry.payload_inner_radius) as f64 * 0.33)
                    as i32;

            for (extent, cut) in [
                (LeadOutExtent::Compact, None),
                (LeadOutExtent::Extended, Some(short_cut)),
                (LeadOutExtent::Wide, Some(short_cut)),
                (LeadOutExtent::ExtraWide, Some(short_cut)),
            ] {
                let lead_out = lead_out_geometry_with_extent(profile, cut, extent)
                    .expect("profile has a lead-out");
                let descent = lead_out.entry_radius - lead_out.lock_radius;
                let turns = (descent / lead_out.turn_separation)
                    .max(1e-9)
                    .round()
                    .max(1.0);

                // The innermost gap is the tightest gap in the band. The
                // geometry declares it, and a ceiling can scale the whole
                // ladder down, so check the drawn result.
                let gaps = lead_out.gaps();
                let declared: f64 = gaps.iter().sum::<f64>().max(1e-9);
                let tightest = gaps.last().copied().unwrap_or(descent) * descent / declared;

                assert!(
                    tightest >= MIN_TURN_SEPARATION_PX,
                    "{profile} {extent:?} closes to {tightest:.2} px, under the \
                     {MIN_TURN_SEPARATION_PX} px floor"
                );
            }
        }
    }

    /// The fine ladder is a header. At every cut radius, the ladder above the
    /// run-out holds at most [`SILENT_GROOVE_MAX_TURNS`] turns at the feed of the
    /// lathe. The run-out takes the remaining space.
    #[test]
    fn the_silent_groove_never_runs_past_its_header() {
        for profile in known_record_profile_names() {
            let geometry = describe_record_profile(profile).expect("profile resolves");
            let band = (geometry.payload_outer_radius - geometry.payload_inner_radius) as f64;
            let separation = silent_groove_turn_separation_px(profile).expect("profile has a feed");

            for fraction in [1.0_f64, 0.67, 0.5, 0.33, 0.25, 0.15] {
                let cut = geometry.payload_outer_radius - (band * fraction) as i32;
                let lead_out =
                    lead_out_geometry_with_extent(profile, Some(cut), LeadOutExtent::Fill)
                        .expect("the band resolves");
                // The band the renderer cuts: from the cut down to the
                // run-out's outermost turn, cleared by the separation floor.
                let turns = ((cut as f64 - lead_out.entry_radius - MIN_TURN_SEPARATION_PX)
                    .max(0.0))
                    / separation;

                assert!(
                    turns <= SILENT_GROOVE_MAX_TURNS + 0.001,
                    "{profile} at {fraction} leaves {turns:.1} turns of silent_groove, past the \
                     {SILENT_GROOVE_MAX_TURNS} turn header"
                );
            }
        }
    }

    /// And the room the header does not take is the run-out's: the band
    /// reaches the ceiling rather than stopping a gap short of it and leaving
    /// the difference to the fine feed.
    #[test]
    fn the_filled_band_takes_the_room_the_cut_left() {
        for profile in known_record_profile_names() {
            let geometry = describe_record_profile(profile).expect("profile resolves");
            let band = (geometry.payload_outer_radius - geometry.payload_inner_radius) as f64;
            let cut = geometry.payload_outer_radius - (band * 0.33) as i32;

            let filled = lead_out_geometry_with_extent(profile, Some(cut), LeadOutExtent::Fill)
                .expect("the band resolves");
            let widest =
                lead_out_geometry_with_extent(profile, Some(cut), LeadOutExtent::ExtraWide)
                    .expect("the band resolves");

            assert!(
                filled.entry_radius >= widest.entry_radius,
                "{profile} filled to {:.1}, inside the four-ring band at {:.1}",
                filled.entry_radius,
                widest.entry_radius
            );
            assert!(
                filled.entry_radius <= cut as f64 - MIN_TURN_SEPARATION_PX,
                "{profile} filled into the programme's own groove"
            );
            assert_eq!(
                filled.lock_radius, widest.lock_radius,
                "{profile} moved its lock groove to fill"
            );
        }
    }

    /// The taper opens the band out of the lock and the lathe's feed closes
    /// the argument. Unclamped it is exponential, and a band long enough to
    /// cross a short side would be four rings and a bare disc above them.
    #[test]
    fn no_run_out_gap_is_wider_than_the_lathes_feed() {
        for profile in known_record_profile_names() {
            let geometry = describe_record_profile(profile).expect("profile resolves");
            let band = (geometry.payload_outer_radius - geometry.payload_inner_radius) as f64;
            let cut = geometry.payload_outer_radius - (band * 0.33) as i32;
            let lead_out = lead_out_geometry_with_extent(profile, Some(cut), LeadOutExtent::Fill)
                .expect("the band resolves");

            for gap in lead_out.gaps() {
                assert!(
                    gap <= lead_out.turn_separation + 0.001,
                    "{profile} opens a {gap:.2} px gap, past the {:.2} px feed",
                    lead_out.turn_separation
                );
            }
        }
    }

    /// A cut that ran deeper than the cap gets a shorter run-out. This
    /// relation makes the band follow the cut.
    #[test]
    fn a_deep_cut_shortens_the_run_out() {
        let capped = lead_out_geometry("lp", None).expect("lp has a lead-out");
        let deep = lead_out_geometry("lp", Some(capped.entry_radius as i32 - 4))
            .expect("lp has a lead-out");

        assert!(
            deep.entry_radius < capped.entry_radius,
            "a cut that ran past the band should have shortened it"
        );
        assert!(deep.run_out_turns() <= capped.run_out_turns());
        assert_eq!(
            deep.lock_radius, capped.lock_radius,
            "the lock does not move"
        );
    }
}

#[cfg(test)]
mod vintage_profile_tests {
    use super::*;

    /// The two 7" profiles differ in their paper and nothing else. Every
    /// recorded dimension is the RIAA standard's and does not move with the
    /// label, so a record cut to one is cut to the same band as the other.
    #[test]
    fn the_vintage_seven_inch_differs_only_in_its_label() {
        let modern = describe_record_profile("single45").expect("single45 resolves");
        let vintage = describe_record_profile("single45vintage").expect("vintage resolves");

        assert_eq!(modern.payload_inner_radius, vintage.payload_inner_radius);
        assert_eq!(modern.payload_outer_radius, vintage.payload_outer_radius);
        assert_eq!(modern.outer_radius, vintage.outer_radius);
        assert_eq!(modern.spindle_hole_radius, vintage.spindle_hole_radius);
        assert_eq!(modern.dink_radius, vintage.dink_radius);
        assert_eq!(modern.dink_cutout_radius, vintage.dink_cutout_radius);

        assert!(
            vintage.label_radius < modern.label_radius,
            "the vintage label is the smaller of the two published trims"
        );
    }

    /// The smaller paper is worth having for what it leaves behind: the band
    /// between the label and the programme is where the run-out and the
    /// locked groove are cut.
    #[test]
    fn the_smaller_label_buys_clearance_for_the_lead_out() {
        let modern = describe_record_profile("single45").expect("single45 resolves");
        let vintage = describe_record_profile("single45vintage").expect("vintage resolves");

        let modern_clearance = modern.payload_inner_radius - modern.label_radius;
        let vintage_clearance = vintage.payload_inner_radius - vintage.label_radius;

        assert_eq!(modern_clearance, 26);
        assert_eq!(vintage_clearance, 39);
        assert!(vintage_clearance > modern_clearance);
    }

    /// A registered profile is one the whole toolchain knows, not one the
    /// geometry happens to resolve.
    #[test]
    fn the_vintage_profile_is_registered() {
        assert!(known_record_profile_names().contains(&"single45vintage"));
        assert_eq!(
            normalize_record_profile_name("single45vintage").expect("a known name"),
            "single45vintage"
        );
    }
}
