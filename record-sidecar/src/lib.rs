// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

mod regions;
pub use regions::{live_groove_pixels, record_png_carrier_regions_json};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose, Engine as _};
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression as FlateCompression};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{load_from_memory, ExtendedColorType, ImageEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};

pub const SIDECAR_MAGIC: &[u8; 4] = b"WVS1";
pub const SIDECAR_CONTAINER_VERSION: u8 = 1;
pub const SIDECAR_POINTER_VERSION: u8 = 1;
pub const SIDECAR_POINTER_LENGTH: usize = 48;
pub const DEFAULT_SIDECAR_FEC_PARITY_BYTES: usize = 32;
pub const MAX_SIDECAR_FEC_PARITY_BYTES: usize = 510;
pub const SIDECAR_POINTER_SCHEME_PAIRSIGN_SAFE_LUMA_V2: u8 = 1;
pub const SIDECAR_POINTER_CARRIER_LABEL: u8 = 0x01;
pub const SIDECAR_POINTER_CARRIER_INTERGROOVE: u8 = 0x02;
pub const SIDECAR_POINTER_CARRIER_LEAD_IN: u8 = 0x08;
pub const SIDECAR_POINTER_CARRIER_SILENT_GROOVE: u8 = 0x10;
pub const SIDECAR_POINTER_CARRIER_TRAILER: u8 = 0x20;
/// Retired. The flag named a region holding the outer rim band and the
/// clearance above the label. Those pixels are intergroove, which
/// [`SIDECAR_POINTER_CARRIER_INTERGROOVE`] names. A pointer carrying this bit
/// is refused, because the pixels it asks for are addressed by another flag
/// and a reader that ignored the bit would build a different pair set.
pub const SIDECAR_POINTER_CARRIER_RETIRED_LEAD_IN_SILENT_GROOVE: u8 = 0x04;
pub const SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2: &str = "pairsign-safe-luma-v2";
pub const SIDECAR_DEFAULT_SEED: u32 = 0x4b50_4752;
pub const SIDECAR_PAIR_SIGN_DELTA: i16 = 4;
pub const SIDECAR_PAIR_MAGNITUDE_DELTA: i16 = 12;
pub const SIDECAR_PAIR_MAGNITUDE_THRESHOLD: f64 = 16.0;
/// Exact Rec. 709 integer `Q8` threshold (`16 * 256 = 4096`) matching
/// `bytes2rgb::luma_rec709_q8` (`54*R + 183*G + 19*B`).
pub const SIDECAR_PAIR_MAGNITUDE_THRESHOLD_Q8: u32 = 4096;
pub const SIDECAR_SAFE_V2_MIN_SCORE: u16 = 20;
pub const SIDECAR_TYPE_OPAQUE: u8 = 0;
pub const SIDECAR_TYPE_UTF8_TEXT: u8 = 1;
pub const SIDECAR_TYPE_IMAGE: u8 = 2;
pub const SIDECAR_TYPE_JSON: u8 = 3;
pub const SIDECAR_TYPE_TAPE_CAPSULE: u8 = 4;
pub const SIDECAR_TYPE_PQ_SIGNATURE_TAIL: u8 = 5;
pub const SIDECAR_TYPE_WAVEFORM_SKWV: u8 = 6;
pub const SIDECAR_CODEC_RAW: u8 = 0;
pub const SIDECAR_CODEC_DEFLATE_RAW: u8 = 1;
pub const SIDECAR_CODEC_ZSTD: u8 = 2;
pub const SIDECAR_CODEC_AVIF: u8 = 3;
pub const SIDECAR_RAW_LENGTH_ABSENT: u32 = u32::MAX;
pub const DISPLAY_HEADER_MAGIC: &[u8; 4] = b"WVD1";
pub const DISPLAY_HEADER_VERSION: u8 = 1;
pub const DISPLAY_HEADER_LENGTH: usize = 32;
pub const DISPLAY_HEADER_NAME: &str = "wavey-display-header.bin";
pub const DISPLAY_HEADER_MIME: &str = "application/vnd.wavey.display-header";
pub const PACKAGE_METADATA_ITEM_NAME: &str = "wavey-package-metadata.json";
pub const PACKAGE_METADATA_MIME: &str = "application/vnd.wavey.package-metadata+json";
pub const PACKAGE_PHOTO_MIME: &str = "image/avif";
pub const PACKAGE_COVER_ITEM_NAME: &str = "album-cover.avif";
pub const DISPLAY_HEADER_FLAG_COVER_SHOWN: u8 = 1 << 0;
pub const DISPLAY_HEADER_FLAG_COVER_EFFECTS: u8 = 1 << 1;
pub const DISPLAY_HEADER_FLAG_COVER_RGB_GRAIN: u8 = 1 << 2;
pub const DISPLAY_HEADER_FLAG_INNER_SLEEVE_SHOWN: u8 = 1 << 3;
pub const DISPLAY_HEADER_FLAG_COVER_EMBEDDED: u8 = 1 << 4;
pub const DISPLAY_HEADER_KNOWN_FLAGS: u8 = DISPLAY_HEADER_FLAG_COVER_SHOWN
    | DISPLAY_HEADER_FLAG_COVER_EFFECTS
    | DISPLAY_HEADER_FLAG_COVER_RGB_GRAIN
    | DISPLAY_HEADER_FLAG_INNER_SLEEVE_SHOWN
    | DISPLAY_HEADER_FLAG_COVER_EMBEDDED;
const DEFAULT_COVER_POSTERIZE_LEVELS: f64 = 64.0;
const DEFAULT_COVER_SATURATION: f64 = 2.0;
const DEFAULT_COVER_CONTRAST: f64 = 1.3;
const DEFAULT_COVER_RGB_GRAIN_OPACITY: f64 = 0.84;
const COVER_RGB_GRAIN_OPACITY_MIN: f64 = 0.4;
const COVER_CROP_ZOOM_MIN: f64 = 1.0;
const COVER_CROP_ZOOM_MAX: f64 = 6.0;
const COVER_PREVIEW_SIZE: f64 = 576.0;
const PACKAGE_PHOTO_MAX_INNER: u32 = 576;
const PACKAGE_PHOTO_MAX_QUANTIZER: u8 = 63;
const PACKAGE_PHOTO_DEFAULT_QUANTIZER: u8 = 32;
const PACKAGE_PHOTO_SEARCH_MIN_QUANTIZER: u8 = 35;
const PACKAGE_PHOTO_SEARCH_START_QUANTIZER: u8 = 47;
const PACKAGE_PHOTO_SEARCH_REFINEMENT_RADIUS: u8 = 2;
const PACKAGE_COVER_MAX_BUDGET_DIVISOR: u64 = 3;
const PACKAGE_SIDECAR_SCHEME: &str = "pairsign-safe-luma-v2";
const PACKAGE_SIDECAR_CARRIERS: [&str; 2] = ["label", "intergroove"];
const PACKAGE_COLOR_MODE_RGB: &str = "rgb";
const PACKAGE_COLOR_MODE_GRAYSCALE: &str = "grayscale";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarRenderSummary {
    pub container: String,
    pub scheme: String,
    pub carriers: Vec<String>,
    pub seed: u32,
    #[serde(alias = "bsc1Bytes")]
    pub wvs1_bytes: usize,
    #[serde(default)]
    pub fec_parity_bytes: usize,
    pub sha256: String,
    pub carrier_pixels: usize,
    pub carrier_pairs: usize,
    pub capacity_bytes: usize,
    pub used_pairs: usize,
    pub unused_pairs: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarRenderOptions {
    pub scheme: Option<String>,
    pub label_tuning: Option<SidecarLabelTuningOptions>,
    pub seed: Option<u32>,
    pub carriers: Option<Vec<String>>,
    #[serde(alias = "bsc1Base64")]
    pub wvs1_base64: Option<String>,
    pub items: Option<Vec<SidecarItemInput>>,
    pub fec_parity_bytes: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarLabelTuningOptions {
    pub enabled: Option<bool>,
    pub strength: Option<f64>,
    pub target_luma: Option<f64>,
    pub grain: Option<i16>,
}

#[derive(Debug, Clone)]
pub struct PreparedSidecarLabelTuning {
    pub strength: f64,
    pub target_luma: f64,
    pub grain: i16,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarItemInput {
    #[serde(rename = "type", alias = "itemType")]
    pub item_type: serde_json::Value,
    pub codec: serde_json::Value,
    pub name: Option<String>,
    pub mime: Option<String>,
    pub data_base64: Option<String>,
    pub text: Option<String>,
    pub json: Option<serde_json::Value>,
    pub raw_byte_length: Option<u32>,
    #[serde(default)]
    pub flags: u8,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarContainerValidation {
    pub ok: bool,
    pub version: u8,
    pub flags: u8,
    pub item_count: usize,
    pub total_length: usize,
    pub items: Vec<SidecarItemValidation>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarItemValidation {
    pub item_type: u8,
    pub item_type_name: String,
    pub codec: u8,
    pub codec_name: String,
    pub flags: u8,
    pub raw_byte_length: Option<u32>,
    pub stored_byte_length: u32,
    pub name: String,
    pub mime: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarDecodedItems {
    pub ok: bool,
    pub validation: SidecarContainerValidation,
    pub items: Vec<SidecarDecodedItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarDecodedItem {
    pub item_type: u8,
    pub item_type_name: String,
    pub codec: u8,
    pub codec_name: String,
    pub flags: u8,
    pub raw_byte_length: Option<u32>,
    pub stored_byte_length: u32,
    /// Payload offset in the decoded container, after its name and MIME.
    pub stored_byte_offset: usize,
    pub decoded_byte_length: usize,
    pub name: String,
    pub mime: String,
    pub stored_data_base64: String,
    pub data_base64: String,
    pub text: Option<String>,
    pub json: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageDisplayHeaderInput {
    pub cover_shown: Option<bool>,
    pub cover_effects: Option<bool>,
    pub cover_rgb_grain: Option<bool>,
    pub inner_sleeve_shown: Option<bool>,
    pub cover_embedded: Option<bool>,
    pub design_label: Option<String>,
    pub design_class_name: Option<String>,
    pub posterize: Option<f64>,
    pub saturation: Option<f64>,
    pub contrast: Option<f64>,
    pub rgb_grain_opacity: Option<f64>,
    pub rgb_grain_blend_index: Option<f64>,
    pub crop: Option<PackageDisplayHeaderCrop>,
    pub quantizer: Option<f64>,
    pub inner: Option<f64>,
    pub sleeve_tone_color: Option<String>,
    pub sleeve_sparkle_opacity: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageDisplayHeaderCrop {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub zoom: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageMetadataInput {
    #[serde(default)]
    pub photos: Vec<PackageMetadataPhotoInput>,
    pub cover: Option<PackageMetadataCoverInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageMetadataPhotoInput {
    pub id: Option<String>,
    pub name: Option<String>,
    pub status: Option<String>,
    pub has_avif: Option<bool>,
    pub credit: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageMetadataCoverInput {
    pub has_file: Option<bool>,
    pub has_preview: Option<bool>,
    pub source_photo_id: Option<String>,
    pub source_width: Option<f64>,
    pub source_height: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub inner: Option<f64>,
    pub crop: Option<PackageDisplayHeaderCrop>,
    pub embedded: Option<bool>,
    pub shown: Option<bool>,
    pub design_label: Option<String>,
    pub effects_enabled: Option<bool>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackagePhotoItemInput {
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageImageCacheKeyInput {
    pub kind: Option<String>,
    pub file_name: Option<String>,
    pub file_size: Option<serde_json::Value>,
    pub file_last_modified: Option<serde_json::Value>,
    pub quantizer: Option<serde_json::Value>,
    pub inner: Option<serde_json::Value>,
    pub crop: Option<serde_json::Value>,
    pub color_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageImageEncodeCacheKey {
    pub key: String,
    pub file_key: String,
    pub crop_key: String,
    pub quantizer: u8,
    pub inner: u32,
    pub crop: PackageNormalizedCrop,
    pub color_mode: String,
    pub monochrome: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageBestFitCacheKeyInput {
    pub kind: Option<String>,
    pub file_name: Option<String>,
    pub file_size: Option<serde_json::Value>,
    pub file_last_modified: Option<serde_json::Value>,
    pub budget_bytes: Option<serde_json::Value>,
    pub inner: Option<serde_json::Value>,
    pub crop_key: Option<String>,
    pub color_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageBestFitCacheKey {
    pub key: String,
    pub file_key: String,
    pub budget_bytes: u64,
    pub inner: u32,
    pub crop_key: String,
    pub color_mode: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageNormalizedCrop {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageQuantizerSearchPlanInput {
    pub min_quantizer: Option<serde_json::Value>,
    pub max_quantizer: Option<serde_json::Value>,
    pub start_quantizer: Option<serde_json::Value>,
    pub refinement_radius: Option<serde_json::Value>,
    #[serde(default)]
    pub trials: Vec<PackageQuantizerTrialInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageQuantizerTrialInput {
    pub quantizer: Option<serde_json::Value>,
    pub fits: Option<bool>,
    pub budget_bytes: Option<serde_json::Value>,
    pub contribution_bytes: Option<serde_json::Value>,
    #[serde(alias = "bsc1Bytes")]
    pub wvs1_bytes: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageQuantizerSearchPlan {
    pub min_quantizer: u8,
    pub max_quantizer: u8,
    pub start_quantizer: u8,
    pub done: bool,
    pub next_quantizer: Option<u8>,
    pub note: String,
    pub best_quantizer: Option<u8>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageFitBudgetInput {
    pub capacity: Option<serde_json::Value>,
    #[serde(alias = "baseBsc1Bytes")]
    pub base_wvs1_bytes: Option<serde_json::Value>,
    pub photo_count: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageFitBudget {
    pub capacity: u64,
    pub base_wvs1_bytes: u64,
    pub available_bytes: u64,
    pub remaining_bytes: u64,
    pub cover_budget_bytes: u64,
    pub photo_count: u64,
    pub per_photo_budget_bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageSidecarRenderOptionsInput {
    pub seed: Option<serde_json::Value>,
    pub capacity_bytes: Option<serde_json::Value>,
    pub payload_bytes: Option<serde_json::Value>,
    #[serde(alias = "bsc1Base64")]
    pub wvs1_base64: Option<String>,
    pub items: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarDecodeResult {
    pub ok: bool,
    pub descriptor: serde_json::Value,
    pub validation: SidecarContainerValidation,
    pub wvs1_byte_length: usize,
    #[serde(default)]
    pub fec_parity_byte_length: usize,
    pub sha256: String,
    pub carrier_pixels: usize,
    pub carrier_pairs: usize,
    pub capacity_bytes: usize,
    /// What each carrier of the plan holds, and what the stream took of it,
    /// in fill order. Empty for a sidecar read off a bare pair set.
    #[serde(default)]
    pub carriers: Vec<SidecarCarrierUsage>,
}

/// One carrier's share of a sidecar stream.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarCarrierUsage {
    pub carrier: String,
    /// `groove` for a carrier holding octets in its pixels, `pairs` for one
    /// holding bits by modulation.
    pub kind: String,
    /// Pixels for a groove carrier, pairs for a pair carrier.
    pub units: usize,
    pub capacity_bytes: usize,
    pub used_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarCapacity {
    pub scheme: String,
    pub carriers: Vec<String>,
    pub carrier_pixels: usize,
    pub carrier_pairs: usize,
    pub capacity_bits: usize,
    pub capacity_bytes: usize,
    pub bits_per_pair: f64,
    pub two_bit_pairs: usize,
    /// The octets each carrier holds, in fill order. Empty for an estimate
    /// taken off a bare pair set.
    #[serde(default)]
    pub by_carrier: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarHeaderPointer {
    pub scheme: String,
    pub carriers: Vec<SidecarCarrier>,
    pub seed: u32,
    pub length: usize,
    pub fec_parity_len: usize,
    pub sha256: String,
    pub sha256_bytes: [u8; 32],
}

impl SidecarHeaderPointer {
    pub fn carrier_byte_length(&self) -> usize {
        self.length.saturating_add(self.fec_parity_len)
    }
}

#[derive(Debug, Clone)]
pub struct PreparedSidecar {
    pub bytes: Vec<u8>,
    pub fec_parity_len: Option<usize>,
    pub scheme: String,
    pub label_tuning: Option<PreparedSidecarLabelTuning>,
    pub carriers: Vec<SidecarCarrier>,
    pub seed: u32,
    pub sha256: String,
    pub sha256_bytes: [u8; 32],
}

#[derive(Debug, Clone)]
struct RecordPngContext {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    record_profile: String,
    descriptor: record_descriptor::RecordDescriptor,
    /// The octets the descriptor occupies, which a carrier plan starts its
    /// groove runs past.
    descriptor_bytes: usize,
}

#[derive(Debug, Clone, Copy)]
struct SidecarCarrierRegions {
    label: bool,
    intergroove: bool,
}

/// Label geometry a sidecar keeps clear of.
///
/// Text-avoid geometry was formerly carried in arbitrary BRD1 JSON metadata.
/// The compact descriptor no longer carries that blob, so sidecar ordering is
/// now independent of label compositor hints. The type carries no geometry and
/// [`apply_text_avoid_spec`] excludes no pixel. It holds the place of the
/// hints, which a label compositor may state again.
#[derive(Clone)]
pub struct TextAvoidSpec;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordRewriteOptions {
    header_canonical_url: Option<String>,
    header_created_at: Option<u64>,
    header_release_commitment_sha256: Option<String>,
    header_signature_key_id: Option<String>,
    header_signature: Option<String>,
    sidecar: Option<SidecarRenderOptions>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SidecarCarrier {
    /// The spare space of the lead-in groove, past the descriptor's own bytes.
    LeadIn,
    /// The silent groove groove, which carries no programme.
    SilentGroove,
    /// The run-out and the locked groove, past the descriptor's spill.
    Trailer,
    /// Every pixel between the grooves, from the label edge out to the rim.
    Intergroove,
    /// The label.
    Label,
}

/// The order the carriers fill in.
///
/// A groove carrier holds bytes in its pixels, at six to twelve bits each. The
/// intergroove and the label hold bits by pair-sign modulation, at one bit for
/// every two pixels. The groove carriers therefore come first, and the label
/// comes last: a writer reaches the label when every other carrier is full.
pub const SIDECAR_FILL_ORDER: [SidecarCarrier; 5] = [
    SidecarCarrier::LeadIn,
    SidecarCarrier::SilentGroove,
    SidecarCarrier::Trailer,
    SidecarCarrier::Intergroove,
    SidecarCarrier::Label,
];

impl SidecarCarrier {
    /// Whether the carrier holds bytes in groove pixels.
    pub fn is_groove(self) -> bool {
        matches!(self, Self::LeadIn | Self::SilentGroove | Self::Trailer)
    }
}

impl SidecarCarrier {
    pub fn name(self) -> &'static str {
        sidecar_carrier_name(self)
    }
}

/// The reserved item name the sidecar's own attestation is stored under.
pub const SIDECAR_ATTESTATION_ITEM_NAME: &str = "attestation";

const SIDECAR_ATTESTATION_DOMAIN: &[u8] = b"wavey.record.sidecar-attestation.v1\0";

/// What the sidecar's attestation signs.
///
/// The sidecar is the one part of a pressed record that is meant to be
/// rewritten — editions are issued, labels are re-authored — so its
/// signature cannot live in the immutable descriptor. It lives here, in the
/// sidecar itself, and is replaced along with everything else each time the
/// sidecar is written. Whoever does the writing signs what they wrote.
///
/// The preimage is the record's descriptor commitment followed by every
/// other item in stored order, each contributing its name and the digest of
/// its stored bytes. Binding to the descriptor is what stops a signed
/// sidecar being lifted off one record and dropped onto another; the
/// attestation item itself is excluded, because it cannot contain its own
/// signature.
pub fn sidecar_attestation_identity_bytes(
    descriptor_commitment: &[u8; 32],
    items: &[SidecarDecodedItem],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(SIDECAR_ATTESTATION_DOMAIN);
    out.extend_from_slice(descriptor_commitment);
    let signed: Vec<&SidecarDecodedItem> = items
        .iter()
        .filter(|item| item.name != SIDECAR_ATTESTATION_ITEM_NAME)
        .collect();
    out.extend_from_slice(&(signed.len() as u32).to_be_bytes());
    for item in signed {
        out.push(item.item_type);
        out.push(item.codec);
        out.extend_from_slice(&(item.name.len() as u32).to_be_bytes());
        out.extend_from_slice(item.name.as_bytes());
        out.extend_from_slice(&(item.stored_byte_length).to_be_bytes());
        out.extend_from_slice(&sha256_digest_bytes(item.stored_data_base64.as_bytes()));
    }
    out
}

/// SHA-256 of [`sidecar_attestation_identity_bytes`]: the digest a sidecar
/// attestation carries and a signer signs.
pub fn sidecar_attestation_commitment(
    descriptor_commitment: &[u8; 32],
    items: &[SidecarDecodedItem],
) -> [u8; 32] {
    sha256_digest_bytes(&sidecar_attestation_identity_bytes(
        descriptor_commitment,
        items,
    ))
}

/// A sidecar's attestation, as it is stored and read back.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarAttestation {
    pub version: u8,
    /// Base64url, no padding: the digest from
    /// [`sidecar_attestation_commitment`].
    pub commitment: String,
    /// Who signed. Opaque to the sidecar; resolved by whoever verifies.
    pub key_id: String,
    /// Base64url, no padding: 64 raw Ed25519 bytes.
    pub signature: String,
}

pub const SIDECAR_ATTESTATION_VERSION: u8 = 1;

impl SidecarAttestation {
    pub fn validate(&self) -> Result<()> {
        if self.version != SIDECAR_ATTESTATION_VERSION {
            bail!("unsupported sidecar attestation version {}", self.version);
        }
        if self.key_id.trim().is_empty() {
            bail!("sidecar attestation key ID must not be empty");
        }
        if decode_attestation_field(&self.commitment, "commitment")?.len() != 32 {
            bail!("sidecar attestation commitment must be 32 bytes");
        }
        if decode_attestation_field(&self.signature, "signature")?.len() != 64 {
            bail!("sidecar attestation signature must be 64 bytes");
        }
        Ok(())
    }

    /// The digest this attestation claims, as bytes.
    pub fn commitment_bytes(&self) -> Result<[u8; 32]> {
        let bytes = decode_attestation_field(&self.commitment, "commitment")?;
        bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("sidecar attestation commitment must be 32 bytes"))
    }

    pub fn signature_bytes(&self) -> Result<Vec<u8>> {
        decode_attestation_field(&self.signature, "signature")
    }
}

fn decode_attestation_field(value: &str, label: &str) -> Result<Vec<u8>> {
    let trimmed = value.trim();
    general_purpose::URL_SAFE_NO_PAD
        .decode(trimmed)
        .or_else(|_| general_purpose::URL_SAFE.decode(trimmed))
        .or_else(|_| general_purpose::STANDARD.decode(trimmed))
        .with_context(|| format!("sidecar attestation {label} is not valid base64"))
}

/// The attestation carried by a decoded sidecar, if it carries one.
pub fn sidecar_attestation(items: &[SidecarDecodedItem]) -> Result<Option<SidecarAttestation>> {
    let Some(item) = items
        .iter()
        .find(|item| item.name == SIDECAR_ATTESTATION_ITEM_NAME)
    else {
        return Ok(None);
    };
    let json = item
        .json
        .as_ref()
        .context("the sidecar attestation item is not JSON")?;
    let attestation: SidecarAttestation =
        serde_json::from_value(json.clone()).context("the sidecar attestation is not readable")?;
    attestation.validate()?;
    Ok(Some(attestation))
}

/// Whether the attestation of a sidecar covers the items that the sidecar
/// holds.
///
/// This check is the structural half of verification. It reports that the
/// signed digest matches the current contents of the sidecar, and that the
/// digest binds to this record. The trust of the key is a separate question,
/// this crate deliberately does not answer.
pub fn sidecar_attestation_covers(
    attestation: &SidecarAttestation,
    descriptor_commitment: &[u8; 32],
    items: &[SidecarDecodedItem],
) -> Result<bool> {
    Ok(attestation.commitment_bytes()?
        == sidecar_attestation_commitment(descriptor_commitment, items))
}

pub fn sha256_digest_bytes(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub fn sha256_base64url(bytes: &[u8]) -> String {
    general_purpose::URL_SAFE_NO_PAD.encode(sha256_digest_bytes(bytes))
}

pub fn decode_base64_text(value: &str, label: &str) -> Result<Vec<u8>> {
    let trimmed = value.trim();
    general_purpose::URL_SAFE_NO_PAD
        .decode(trimmed)
        .or_else(|_| general_purpose::URL_SAFE.decode(trimmed))
        .or_else(|_| general_purpose::STANDARD.decode(trimmed))
        .with_context(|| format!("{label} is not valid base64"))
}

pub fn sidecar_type_name(item_type: u8) -> String {
    match item_type {
        SIDECAR_TYPE_OPAQUE => "opaque".to_string(),
        SIDECAR_TYPE_UTF8_TEXT => "utf8Text".to_string(),
        SIDECAR_TYPE_IMAGE => "image".to_string(),
        SIDECAR_TYPE_JSON => "json".to_string(),
        SIDECAR_TYPE_TAPE_CAPSULE => "tapeCapsule".to_string(),
        SIDECAR_TYPE_PQ_SIGNATURE_TAIL => "pqSignatureTail".to_string(),
        SIDECAR_TYPE_WAVEFORM_SKWV => "waveformSkwv".to_string(),
        value => format!("private:{value}"),
    }
}

pub fn sidecar_codec_name(codec: u8) -> String {
    match codec {
        SIDECAR_CODEC_RAW => "raw".to_string(),
        SIDECAR_CODEC_DEFLATE_RAW => "deflate-raw".to_string(),
        SIDECAR_CODEC_ZSTD => "zstd".to_string(),
        SIDECAR_CODEC_AVIF => "avif".to_string(),
        value => format!("private:{value}"),
    }
}

fn parse_sidecar_registry_value(
    value: &serde_json::Value,
    label: &str,
    names: &[(&str, u8)],
) -> Result<u8> {
    if let Some(number) = value.as_u64() {
        return u8::try_from(number).with_context(|| format!("{label} exceeds u8 range"));
    }
    let Some(raw) = value.as_str() else {
        bail!("{label} must be a string or integer");
    };
    let normalized = raw.trim().to_ascii_lowercase().replace([' ', '-', '_'], "");
    for (name, code) in names {
        if normalized == *name {
            return Ok(*code);
        }
    }
    bail!("unknown {label}: {raw}");
}

pub fn parse_sidecar_item_type(value: &serde_json::Value) -> Result<u8> {
    parse_sidecar_registry_value(
        value,
        "sidecar item type",
        &[
            ("opaque", SIDECAR_TYPE_OPAQUE),
            ("bytes", SIDECAR_TYPE_OPAQUE),
            ("binary", SIDECAR_TYPE_OPAQUE),
            ("utf8text", SIDECAR_TYPE_UTF8_TEXT),
            ("text", SIDECAR_TYPE_UTF8_TEXT),
            ("utf8", SIDECAR_TYPE_UTF8_TEXT),
            ("image", SIDECAR_TYPE_IMAGE),
            ("photo", SIDECAR_TYPE_IMAGE),
            ("json", SIDECAR_TYPE_JSON),
            ("tapecapsule", SIDECAR_TYPE_TAPE_CAPSULE),
            ("tape", SIDECAR_TYPE_TAPE_CAPSULE),
            ("drm", SIDECAR_TYPE_TAPE_CAPSULE),
            ("pqsignaturetail", SIDECAR_TYPE_PQ_SIGNATURE_TAIL),
            ("pqsignature", SIDECAR_TYPE_PQ_SIGNATURE_TAIL),
            ("mldsa65", SIDECAR_TYPE_PQ_SIGNATURE_TAIL),
            ("waveformskwv", SIDECAR_TYPE_WAVEFORM_SKWV),
            ("skwv", SIDECAR_TYPE_WAVEFORM_SKWV),
            ("waveform", SIDECAR_TYPE_WAVEFORM_SKWV),
        ],
    )
}

pub fn parse_sidecar_codec(value: &serde_json::Value) -> Result<u8> {
    parse_sidecar_registry_value(
        value,
        "sidecar codec",
        &[
            ("raw", SIDECAR_CODEC_RAW),
            ("none", SIDECAR_CODEC_RAW),
            ("deflateraw", SIDECAR_CODEC_DEFLATE_RAW),
            ("deflate", SIDECAR_CODEC_DEFLATE_RAW),
            ("zstd", SIDECAR_CODEC_ZSTD),
            ("zstandard", SIDECAR_CODEC_ZSTD),
            ("avif", SIDECAR_CODEC_AVIF),
        ],
    )
}

pub fn validate_sidecar_registry_ranges(item_type: u8, codec: u8) -> Result<()> {
    if (7..=31).contains(&item_type) {
        bail!("sidecar item type {item_type} is reserved");
    }
    if (4..=31).contains(&codec) {
        bail!("sidecar codec {codec} is reserved");
    }
    Ok(())
}

/// Compresses `raw` using RFC 1951 raw DEFLATE (`DecompressionStream('deflate-raw')`).
pub fn compress_deflate_raw(raw: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = DeflateEncoder::new(Vec::new(), FlateCompression::best());
    encoder
        .write_all(raw)
        .context("failed to write bytes to DeflateRaw encoder")?;
    encoder
        .finish()
        .context("failed to finalize DeflateRaw stream")
}

/// Decompresses an RFC 1951 raw DEFLATE payload with a 16 MiB safety cap.
pub fn decompress_deflate_raw(stored: &[u8], raw_byte_length: u32) -> Result<Vec<u8>> {
    const MAX_DECOMPRESSED_BYTES: u64 = 16 * 1024 * 1024;
    let limit = if raw_byte_length != SIDECAR_RAW_LENGTH_ABSENT {
        u64::from(raw_byte_length).min(MAX_DECOMPRESSED_BYTES)
    } else {
        MAX_DECOMPRESSED_BYTES
    };
    let reader = DeflateDecoder::new(stored);
    let mut limited = reader.take(limit.saturating_add(1));
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .context("failed to decompress DeflateRaw sidecar item")?;
    if out.len() as u64 > limit {
        bail!("decompressed DeflateRaw sidecar item exceeds safety limit ({limit} bytes)");
    }
    if raw_byte_length != SIDECAR_RAW_LENGTH_ABSENT && out.len() != raw_byte_length as usize {
        bail!(
            "decoded DeflateRaw item length {} does not match declared raw length {}",
            out.len(),
            raw_byte_length
        );
    }
    Ok(out)
}

pub fn validate_sidecar_name(value: &str, label: &str) -> Result<()> {
    if value.chars().any(|ch| {
        let code = ch as u32;
        code <= 0x1f || code == 0x7f
    }) {
        bail!("sidecar {label} must not contain control characters");
    }
    Ok(())
}

pub fn looks_like_avif(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    bytes[8..]
        .chunks(4)
        .any(|chunk| chunk == b"avif" || chunk == b"avis")
}

pub fn validate_sidecar_item_payload(
    item_type: u8,
    codec: u8,
    raw_byte_length: u32,
    stored: &[u8],
    mime: &str,
) -> Result<()> {
    validate_sidecar_registry_ranges(item_type, codec)?;
    if codec == SIDECAR_CODEC_AVIF && item_type != SIDECAR_TYPE_IMAGE {
        bail!("AVIF sidecar codec is only valid for image items");
    }
    if item_type == SIDECAR_TYPE_IMAGE && codec != SIDECAR_CODEC_AVIF {
        bail!("image sidecar items must use AVIF in this version");
    }
    if matches!(item_type, SIDECAR_TYPE_UTF8_TEXT | SIDECAR_TYPE_JSON)
        && codec == SIDECAR_CODEC_AVIF
    {
        bail!("text and JSON sidecar items cannot use AVIF");
    }
    if codec == SIDECAR_CODEC_RAW && raw_byte_length != stored.len() as u32 {
        bail!("raw sidecar item rawByteLength must equal stored length");
    }
    if item_type == SIDECAR_TYPE_UTF8_TEXT && codec == SIDECAR_CODEC_RAW {
        std::str::from_utf8(stored).context("raw UTF-8 text sidecar item is not valid UTF-8")?;
    }
    if item_type == SIDECAR_TYPE_JSON && codec == SIDECAR_CODEC_RAW {
        serde_json::from_slice::<serde_json::Value>(stored)
            .context("raw JSON sidecar item is not valid JSON")?;
    }
    if codec == SIDECAR_CODEC_DEFLATE_RAW {
        let decoded = decompress_deflate_raw(stored, raw_byte_length)?;
        if item_type == SIDECAR_TYPE_UTF8_TEXT {
            std::str::from_utf8(&decoded)
                .context("DeflateRaw UTF-8 text sidecar item is not valid UTF-8")?;
        }
        if item_type == SIDECAR_TYPE_JSON {
            serde_json::from_slice::<serde_json::Value>(&decoded)
                .context("DeflateRaw JSON sidecar item is not valid JSON")?;
        }
    }
    if item_type == SIDECAR_TYPE_IMAGE && codec == SIDECAR_CODEC_AVIF {
        if !looks_like_avif(stored) {
            bail!("AVIF sidecar image does not look like an AVIF file");
        }
        if !mime.is_empty() && !mime.eq_ignore_ascii_case("image/avif") {
            bail!("AVIF sidecar image MIME type must be image/avif");
        }
    }
    Ok(())
}

pub fn default_sidecar_mime(item_type: u8, codec: u8) -> &'static str {
    match (item_type, codec) {
        (SIDECAR_TYPE_UTF8_TEXT, _) => "text/plain;charset=utf-8",
        (SIDECAR_TYPE_JSON, _) => "application/json",
        (SIDECAR_TYPE_IMAGE, SIDECAR_CODEC_AVIF) => "image/avif",
        (SIDECAR_TYPE_TAPE_CAPSULE, _) => "application/vnd.wavey.tape-capsule",
        (SIDECAR_TYPE_PQ_SIGNATURE_TAIL, _) => "application/vnd.wavey.pq-signature",
        (SIDECAR_TYPE_WAVEFORM_SKWV, _) => "application/vnd.wavey.skwv",
        _ => "",
    }
}

fn write_u16be(target: &mut [u8], offset: usize, value: u16) {
    target[offset] = (value >> 8) as u8;
    target[offset + 1] = value as u8;
}

fn write_u32be(target: &mut [u8], offset: usize, value: u32) {
    target[offset] = (value >> 24) as u8;
    target[offset + 1] = (value >> 16) as u8;
    target[offset + 2] = (value >> 8) as u8;
    target[offset + 3] = value as u8;
}

fn clamp_range(value: Option<f64>, min: f64, max: f64, fallback: f64) -> f64 {
    let Some(number) = value else {
        return fallback;
    };
    if !number.is_finite() {
        return fallback;
    }
    number.clamp(min, max)
}

fn unit_to_u16(value: Option<f64>, fallback: f64) -> u16 {
    (clamp_range(value, 0.0, 1.0, fallback) * u16::MAX as f64).round() as u16
}

fn ratio_to_permille(value: Option<f64>, min: f64, max: f64, fallback: f64) -> u16 {
    (clamp_range(value, min, max, fallback) * 1000.0)
        .round()
        .clamp(0.0, u16::MAX as f64) as u16
}

fn display_header_flags(input: &PackageDisplayHeaderInput) -> u8 {
    let mut flags = 0u8;
    if input.cover_shown.unwrap_or(false) {
        flags |= DISPLAY_HEADER_FLAG_COVER_SHOWN;
    }
    if input.cover_effects.unwrap_or(false) {
        flags |= DISPLAY_HEADER_FLAG_COVER_EFFECTS;
    }
    if input.cover_rgb_grain.unwrap_or(false) {
        flags |= DISPLAY_HEADER_FLAG_COVER_RGB_GRAIN;
    }
    if input.inner_sleeve_shown.unwrap_or(false) {
        flags |= DISPLAY_HEADER_FLAG_INNER_SLEEVE_SHOWN;
    }
    if input.cover_embedded.unwrap_or(false) {
        flags |= DISPLAY_HEADER_FLAG_COVER_EMBEDDED;
    }
    flags
}

/// Canonical preset codes stored at byte `6` of the 32-byte `WVD1` display header.
pub fn design_preset_code_from_input(input: &PackageDisplayHeaderInput) -> u8 {
    for candidate in [
        input.design_class_name.as_deref(),
        input.design_label.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let clean: String = candidate
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .collect();
        if clean.contains("poster") {
            return 1;
        }
        if clean.contains("halftone") {
            return 2;
        }
        if clean.contains("duotone") {
            return 3;
        }
        if clean.contains("riso") {
            return 4;
        }
        if clean.contains("mono") || clean.contains("gray") || clean.contains("grey") {
            return 5;
        }
    }
    0
}

pub fn design_preset_name(code: u8) -> &'static str {
    match code {
        1 => "posterized",
        2 => "halftone",
        3 => "duotone",
        4 => "risograph",
        5 => "monochrome",
        _ => "none",
    }
}

/// Decoded 32-byte binary `WVD1` display header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodedDisplayHeader {
    pub version: u8,
    pub flags: u8,
    pub cover_shown: bool,
    pub cover_effects: bool,
    pub cover_rgb_grain: bool,
    pub inner_sleeve_shown: bool,
    pub cover_embedded: bool,
    pub design_preset_code: u8,
    pub design_preset_name: &'static str,
    pub posterize_levels: u8,
    pub rgb_grain_blend_index: u8,
    pub quantizer: Option<u8>,
    pub saturation_permille: u16,
    pub contrast_permille: u16,
    pub rgb_grain_opacity_permille: u16,
    pub crop_x_u16: u16,
    pub crop_y_u16: u16,
    pub crop_zoom_permille: u16,
    pub inner_px: Option<u16>,
    pub sleeve_sparkle_q8: u8,
    pub sleeve_tone_rgb: [u8; 3],
    pub header_crc32: u32,
}

/// Builds the canonical 32-byte binary `WVD1` display header:
/// - `0..4`: `b"WVD1"`
/// - `4`: `version = 1`
/// - `5`: `flags: u8`
/// - `6`: `design_preset_code: u8`
/// - `7`: `posterize_levels: u8` (`2..=64`)
/// - `8`: `rgb_grain_blend_index: u8`
/// - `9`: `quantizer: u8` (`0..=63`, `255 = unset`)
/// - `10..12`: `saturation_permille: u16be`
/// - `12..14`: `contrast_permille: u16be`
/// - `14..16`: `rgb_grain_opacity_permille: u16be`
/// - `16..18`: `crop_x_u16: u16be`
/// - `18..20`: `crop_y_u16: u16be`
/// - `20..22`: `crop_zoom_permille: u16be`
/// - `22..24`: `inner_px: u16be` (`0 = unset`, `1..=576`)
/// - `24`: `sleeve_sparkle_q8: u8` (`0..=255`)
/// - `25..28`: `sleeve_tone_rgb: [u8; 3]`
/// - `28..32`: `header_crc32: u32be` (IEEE CRC-32 over `bytes[0..28]`)
pub fn build_package_display_header_bytes(input: &PackageDisplayHeaderInput) -> Vec<u8> {
    let mut bytes = vec![0u8; DISPLAY_HEADER_LENGTH];
    let crop = input.crop.as_ref();
    bytes[0..4].copy_from_slice(DISPLAY_HEADER_MAGIC);
    bytes[4] = DISPLAY_HEADER_VERSION;
    bytes[5] = display_header_flags(input);
    bytes[6] = design_preset_code_from_input(input);
    bytes[7] =
        clamp_range(input.posterize, 2.0, 64.0, DEFAULT_COVER_POSTERIZE_LEVELS).round() as u8;
    bytes[8] = clamp_range(input.rgb_grain_blend_index, 0.0, u8::MAX as f64, 0.0).round() as u8;
    bytes[9] = input
        .quantizer
        .map(|value| clamp_range(Some(value), 0.0, 63.0, 32.0).round() as u8)
        .unwrap_or(255);
    write_u16be(
        &mut bytes,
        10,
        ratio_to_permille(input.saturation, 0.0, 2.0, DEFAULT_COVER_SATURATION),
    );
    write_u16be(
        &mut bytes,
        12,
        ratio_to_permille(input.contrast, 0.0, 2.0, DEFAULT_COVER_CONTRAST),
    );
    write_u16be(
        &mut bytes,
        14,
        ratio_to_permille(
            input.rgb_grain_opacity,
            COVER_RGB_GRAIN_OPACITY_MIN,
            1.0,
            DEFAULT_COVER_RGB_GRAIN_OPACITY,
        ),
    );
    write_u16be(
        &mut bytes,
        16,
        unit_to_u16(crop.and_then(|item| item.x), 0.5),
    );
    write_u16be(
        &mut bytes,
        18,
        unit_to_u16(crop.and_then(|item| item.y), 0.5),
    );
    write_u16be(
        &mut bytes,
        20,
        ratio_to_permille(
            crop.and_then(|item| item.zoom),
            COVER_CROP_ZOOM_MIN,
            COVER_CROP_ZOOM_MAX,
            1.0,
        ),
    );
    write_u16be(
        &mut bytes,
        22,
        input
            .inner
            .map(|value| clamp_range(Some(value), 1.0, 576.0, 576.0).round() as u16)
            .unwrap_or(0),
    );
    bytes[24] = (clamp_range(input.sleeve_sparkle_opacity, 0.0, 1.0, 1.0) * 255.0).round() as u8;
    let tone_rgb = input
        .sleeve_tone_color
        .as_deref()
        .and_then(bytes2rgb::parse_hex_rgb)
        .unwrap_or([0, 0, 0]);
    bytes[25..28].copy_from_slice(&tone_rgb);

    let header_crc = record_core::crc32_ieee(&bytes[0..28]);
    write_u32be(&mut bytes, 28, header_crc);
    bytes
}

/// Validates and decodes a 32-byte `WVD1` display header.
pub fn decode_package_display_header_bytes(bytes: &[u8]) -> Result<DecodedDisplayHeader> {
    if bytes.len() != DISPLAY_HEADER_LENGTH {
        bail!(
            "display header is {} bytes, expected {DISPLAY_HEADER_LENGTH}",
            bytes.len()
        );
    }
    if &bytes[0..4] != DISPLAY_HEADER_MAGIC {
        bail!("display header magic is not WVD1");
    }
    let version = bytes[4];
    if version != DISPLAY_HEADER_VERSION {
        bail!("unsupported WVD1 display header version {version}");
    }
    let flags = bytes[5];
    if flags & !DISPLAY_HEADER_KNOWN_FLAGS != 0 {
        bail!("WVD1 display header contains unknown flags {flags:#04x}");
    }
    let stored_crc = read_u32be(bytes, 28, "WVD1 CRC-32")?;
    let actual_crc = record_core::crc32_ieee(&bytes[0..28]);
    if stored_crc != actual_crc {
        bail!("WVD1 display header CRC-32 mismatch");
    }
    let posterize_levels = bytes[7];
    if !(2..=64).contains(&posterize_levels) {
        bail!("WVD1 posterize level {posterize_levels} is out of range 2..=64");
    }
    let quantizer_raw = bytes[9];
    let quantizer = match quantizer_raw {
        0..=63 => Some(quantizer_raw),
        255 => None,
        other => bail!("WVD1 quantizer {other} is out of range (expected 0..=63 or 255)"),
    };
    let inner_raw = read_u16be(bytes, 22, "WVD1 inner")?;
    let inner_px = match inner_raw {
        0 => None,
        1..=576 => Some(inner_raw),
        other => bail!("WVD1 inner_px {other} exceeds 576"),
    };
    let design_preset_code = bytes[6];
    Ok(DecodedDisplayHeader {
        version,
        flags,
        cover_shown: flags & DISPLAY_HEADER_FLAG_COVER_SHOWN != 0,
        cover_effects: flags & DISPLAY_HEADER_FLAG_COVER_EFFECTS != 0,
        cover_rgb_grain: flags & DISPLAY_HEADER_FLAG_COVER_RGB_GRAIN != 0,
        inner_sleeve_shown: flags & DISPLAY_HEADER_FLAG_INNER_SLEEVE_SHOWN != 0,
        cover_embedded: flags & DISPLAY_HEADER_FLAG_COVER_EMBEDDED != 0,
        design_preset_code,
        design_preset_name: design_preset_name(design_preset_code),
        posterize_levels,
        rgb_grain_blend_index: bytes[8],
        quantizer,
        saturation_permille: read_u16be(bytes, 10, "WVD1 saturation")?,
        contrast_permille: read_u16be(bytes, 12, "WVD1 contrast")?,
        rgb_grain_opacity_permille: read_u16be(bytes, 14, "WVD1 grain opacity")?,
        crop_x_u16: read_u16be(bytes, 16, "WVD1 crop x")?,
        crop_y_u16: read_u16be(bytes, 18, "WVD1 crop y")?,
        crop_zoom_permille: read_u16be(bytes, 20, "WVD1 crop zoom")?,
        inner_px,
        sleeve_sparkle_q8: bytes[24],
        sleeve_tone_rgb: [bytes[25], bytes[26], bytes[27]],
        header_crc32: stored_crc,
    })
}

pub fn build_package_display_header_bytes_from_json(raw: &str) -> Result<Vec<u8>> {
    let input: PackageDisplayHeaderInput =
        serde_json::from_str(raw).context("display header options JSON is invalid")?;
    Ok(build_package_display_header_bytes(&input))
}

pub fn build_package_display_header_item_json_from_input(
    input: &PackageDisplayHeaderInput,
) -> serde_json::Value {
    let bytes = build_package_display_header_bytes(input);
    serde_json::json!({
        "type": "opaque",
        "codec": "raw",
        "name": DISPLAY_HEADER_NAME,
        "mime": DISPLAY_HEADER_MIME,
        "rawByteLength": bytes.len(),
        "dataBase64": general_purpose::STANDARD.encode(bytes),
    })
}

pub fn build_package_display_header_item_json(raw: &str) -> Result<String> {
    let input: PackageDisplayHeaderInput =
        serde_json::from_str(raw).context("display header options JSON is invalid")?;
    Ok(build_package_display_header_item_json_from_input(&input).to_string())
}

fn clean_package_text(value: Option<&str>) -> String {
    value
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn package_photo_item_name(value: Option<&str>) -> String {
    let raw = value.unwrap_or("photo").trim();
    let stem = raw
        .rsplit_once('.')
        .map(|(prefix, _)| prefix)
        .unwrap_or(raw)
        .trim();
    format!("{}.avif", if stem.is_empty() { "photo" } else { stem })
}

fn package_photo_is_ready(photo: &PackageMetadataPhotoInput) -> bool {
    matches!(photo.status.as_deref(), Some("ready") | Some("too-large"))
        && photo.has_avif.unwrap_or(false)
}

fn rounded_positive_dimension(primary: Option<f64>, fallback: Option<f64>) -> f64 {
    let value = primary.or(fallback).unwrap_or(COVER_PREVIEW_SIZE);
    if value.is_finite() {
        value.round().max(1.0)
    } else {
        COVER_PREVIEW_SIZE
    }
}

fn cover_crop_metadata_json(cover: &PackageMetadataCoverInput) -> serde_json::Value {
    let crop = cover.crop.as_ref();
    let x = clamp_range(crop.and_then(|item| item.x), 0.0, 1.0, 0.5);
    let y = clamp_range(crop.and_then(|item| item.y), 0.0, 1.0, 0.5);
    let zoom = clamp_range(
        crop.and_then(|item| item.zoom),
        COVER_CROP_ZOOM_MIN,
        COVER_CROP_ZOOM_MAX,
        1.0,
    );
    let source_width = rounded_positive_dimension(cover.source_width, cover.width);
    let source_height = rounded_positive_dimension(cover.source_height, cover.height);
    let output_size = clamp_range(cover.inner, 1.0, 576.0, COVER_PREVIEW_SIZE).round();
    let scale = (output_size / source_width).max(output_size / source_height) * zoom;
    let sw = source_width.min(output_size / scale);
    let sh = source_height.min(output_size / scale);
    let max_sx = (source_width - sw).max(0.0);
    let max_sy = (source_height - sh).max(0.0);
    serde_json::json!({
        "normalized": {
            "x": (x * 1_000_000.0).round() / 1_000_000.0,
            "y": (y * 1_000_000.0).round() / 1_000_000.0,
            "zoom": (zoom * 1_000_000.0).round() / 1_000_000.0,
        },
        "source": {
            "width": source_width as u32,
            "height": source_height as u32,
        },
        "rectangle": {
            "x": (max_sx * x).round() as u32,
            "y": (max_sy * y).round() as u32,
            "width": sw.round() as u32,
            "height": sh.round() as u32,
        },
        "output": {
            "width": output_size as u32,
            "height": output_size as u32,
        },
    })
}

fn package_cover_metadata_json(input: &PackageMetadataInput) -> Option<serde_json::Value> {
    let cover = input.cover.as_ref()?;
    if !cover.has_file.unwrap_or(false) || !cover.has_preview.unwrap_or(false) {
        return None;
    }

    let source_photo_id = clean_package_text(cover.source_photo_id.as_deref());
    let source_photo = if source_photo_id.is_empty() {
        None
    } else {
        input
            .photos
            .iter()
            .enumerate()
            .find(|(_, photo)| photo.id.as_deref() == Some(source_photo_id.as_str()))
    };
    let source = if let Some((index, photo)) = source_photo {
        serde_json::json!({
            "type": "photoInsert",
            "position": index + 1,
            "sourceName": photo.name.as_deref().unwrap_or(""),
            "itemName": package_photo_item_name(photo.name.as_deref()),
        })
    } else {
        serde_json::json!({
            "type": if cover.embedded.unwrap_or(false) { "embeddedCover" } else { "coverUpload" },
            "sourceName": cover.name.as_deref().unwrap_or(""),
            "itemName": if cover.embedded.unwrap_or(false) { "album-cover.avif" } else { "" },
        })
    };

    Some(serde_json::json!({
        "role": "cover",
        "source": source,
        "crop": cover_crop_metadata_json(cover),
        "display": {
            "shown": cover.shown.unwrap_or(false),
            "design": cover.design_label.as_deref().unwrap_or(""),
            "effectsEnabled": cover.effects_enabled.unwrap_or(false),
        },
    }))
}

pub fn build_package_metadata_items_json_from_input(
    input: &PackageMetadataInput,
) -> serde_json::Value {
    let photo_credits = input
        .photos
        .iter()
        .filter(|photo| package_photo_is_ready(photo))
        .enumerate()
        .filter_map(|(index, photo)| {
            let credit = clean_package_text(photo.credit.as_deref());
            if credit.is_empty() {
                return None;
            }
            Some(serde_json::json!({
                "position": index + 1,
                "sourceName": photo.name.as_deref().unwrap_or(""),
                "itemName": package_photo_item_name(photo.name.as_deref()),
                "credit": credit,
            }))
        })
        .collect::<Vec<_>>();
    let cover = package_cover_metadata_json(input);
    if photo_credits.is_empty() && cover.is_none() {
        return serde_json::Value::Array(Vec::new());
    }

    let mut metadata = serde_json::json!({
        "kind": "wavey.packageMetadata",
        "version": 1,
    });
    if let Some(cover) = cover {
        metadata["cover"] = cover;
    }
    if !photo_credits.is_empty() {
        metadata["photoCredits"] = serde_json::Value::Array(photo_credits);
    }

    serde_json::json!([{
        "type": "json",
        "codec": "raw",
        "name": PACKAGE_METADATA_ITEM_NAME,
        "mime": PACKAGE_METADATA_MIME,
        "json": metadata,
    }])
}

pub fn build_package_metadata_items_json(raw: &str) -> Result<String> {
    let input: PackageMetadataInput =
        serde_json::from_str(raw).context("package metadata options JSON is invalid")?;
    Ok(build_package_metadata_items_json_from_input(&input).to_string())
}

pub fn build_package_photo_item_json_from_input(
    input: &PackagePhotoItemInput,
    avif_bytes: &[u8],
) -> serde_json::Value {
    serde_json::json!({
        "type": "image",
        "codec": "avif",
        "name": package_photo_item_name(input.name.as_deref()),
        "mime": PACKAGE_PHOTO_MIME,
        "dataBase64": general_purpose::STANDARD.encode(avif_bytes),
    })
}

pub fn build_package_photo_item_json(options_json: &str, avif_bytes: &[u8]) -> Result<String> {
    let input: PackagePhotoItemInput =
        serde_json::from_str(options_json).context("package photo item options JSON is invalid")?;
    Ok(build_package_photo_item_json_from_input(&input, avif_bytes).to_string())
}

pub fn build_package_cover_item_json(avif_bytes: &[u8]) -> String {
    serde_json::json!({
        "type": "image",
        "codec": "avif",
        "name": PACKAGE_COVER_ITEM_NAME,
        "mime": PACKAGE_PHOTO_MIME,
        "dataBase64": general_purpose::STANDARD.encode(avif_bytes),
    })
    .to_string()
}

pub fn resolve_package_image_encode_cache_key_json(options_json: &str) -> Result<String> {
    let input: PackageImageCacheKeyInput = serde_json::from_str(options_json)
        .context("package image cache key options are invalid")?;
    let key = resolve_package_image_encode_cache_key(&input)?;
    serde_json::to_string(&key).context("failed to serialize package image cache key")
}

pub fn resolve_package_image_encode_cache_key(
    input: &PackageImageCacheKeyInput,
) -> Result<PackageImageEncodeCacheKey> {
    let kind = input
        .kind
        .as_deref()
        .map(str::trim)
        .unwrap_or("photo")
        .to_ascii_lowercase();
    let file_key = package_file_cache_key(input);
    let quantizer = package_photo_quantizer(input.quantizer.as_ref());
    let inner = package_photo_inner(input.inner.as_ref());
    let crop = normalize_package_crop(input.crop.as_ref());
    let crop_key = package_crop_cache_key(&crop);
    let color_mode = normalize_package_color_mode(input.color_mode.as_deref());
    let key = if kind == "cover" {
        format!("{file_key}:cover:{quantizer}:{inner}:{crop_key}:{color_mode}")
    } else {
        format!("{file_key}:{quantizer}:{inner}:{crop_key}:{color_mode}")
    };

    Ok(PackageImageEncodeCacheKey {
        key,
        file_key,
        crop_key,
        quantizer,
        inner,
        crop,
        monochrome: package_color_mode_is_monochrome(&color_mode),
        color_mode,
    })
}

pub fn resolve_package_best_fit_cache_key_json(options_json: &str) -> Result<String> {
    let input: PackageBestFitCacheKeyInput = serde_json::from_str(options_json)
        .context("package best-fit cache key options are invalid")?;
    let key = resolve_package_best_fit_cache_key(&input)?;
    serde_json::to_string(&key).context("failed to serialize package best-fit cache key")
}

pub fn resolve_package_best_fit_cache_key(
    input: &PackageBestFitCacheKeyInput,
) -> Result<PackageBestFitCacheKey> {
    let kind = input
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("photo")
        .to_string();
    let file_key = package_file_cache_key_from_parts(
        input.file_name.as_deref(),
        input.file_size.as_ref(),
        input.file_last_modified.as_ref(),
    );
    let budget_bytes = package_u64(input.budget_bytes.as_ref());
    let inner = package_photo_inner(input.inner.as_ref());
    let crop_key = input
        .crop_key
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or("fit")
        .to_string();
    let color_mode = normalize_package_color_mode(input.color_mode.as_deref());
    let key = [
        kind.as_str(),
        &format!(
            "fit-v7-square-crop-qbest{}-{}-{}",
            PACKAGE_PHOTO_SEARCH_START_QUANTIZER,
            PACKAGE_PHOTO_SEARCH_MIN_QUANTIZER,
            PACKAGE_PHOTO_MAX_QUANTIZER
        ),
        file_key.as_str(),
        &budget_bytes.to_string(),
        &inner.to_string(),
        crop_key.as_str(),
        color_mode.as_str(),
    ]
    .join(":");

    Ok(PackageBestFitCacheKey {
        key,
        file_key,
        budget_bytes,
        inner,
        crop_key,
        color_mode,
    })
}

pub fn package_quantizer_search_plan_json(options_json: &str) -> Result<String> {
    let input: PackageQuantizerSearchPlanInput = serde_json::from_str(options_json)
        .context("package quantizer search options are invalid")?;
    let plan = package_quantizer_search_plan(&input);
    serde_json::to_string(&plan).context("failed to serialize package quantizer search plan")
}

pub fn package_quantizer_search_plan(
    input: &PackageQuantizerSearchPlanInput,
) -> PackageQuantizerSearchPlan {
    let min_q = package_effective_min_quantizer(input.min_quantizer.as_ref());
    let max_q = package_photo_quantizer(input.max_quantizer.as_ref()).max(min_q);
    let start_q = package_photo_quantizer(input.start_quantizer.as_ref()).clamp(min_q, max_q);
    let radius = package_photo_quantizer(input.refinement_radius.as_ref())
        .min(PACKAGE_PHOTO_MAX_QUANTIZER)
        .max(0);
    let radius = if input.refinement_radius.is_some() {
        radius
    } else {
        PACKAGE_PHOTO_SEARCH_REFINEMENT_RADIUS
    };

    let trials = package_quantizer_trials_by_quantizer(input, min_q, max_q);
    let best_q = best_package_quantizer_fit(&trials);
    let done = |best_q: Option<u8>| PackageQuantizerSearchPlan {
        min_quantizer: min_q,
        max_quantizer: max_q,
        start_quantizer: start_q,
        done: true,
        next_quantizer: None,
        note: String::new(),
        best_quantizer: best_q,
    };
    let next = |quantizer: u8, note: &str, best_q: Option<u8>| PackageQuantizerSearchPlan {
        min_quantizer: min_q,
        max_quantizer: max_q,
        start_quantizer: start_q,
        done: false,
        next_quantizer: Some(quantizer),
        note: note.to_string(),
        best_quantizer: best_q,
    };

    if !trials.contains_key(&start_q) {
        return next(start_q, "start", best_q);
    }
    let first_fits = trials
        .get(&start_q)
        .is_some_and(|trial| trial.fits.unwrap_or(false));
    if first_fits {
        if start_q != min_q && !trials.contains_key(&min_q) {
            return next(min_q, "floor", best_q);
        }
        if start_q != min_q
            && !trials
                .get(&min_q)
                .is_some_and(|trial| trial.fits.unwrap_or(false))
        {
            if let Some(mid) = next_missing_binary_quantizer(min_q, start_q, &trials) {
                return next(mid, "bisect", best_q);
            }
        }
        if let Some(refine_q) = next_missing_refinement_quantizer(best_q, min_q, radius, &trials) {
            return next(refine_q, "refine", best_q);
        }
        return done(best_q);
    }

    if start_q == max_q {
        return done(best_q);
    }
    if !trials.contains_key(&max_q) {
        return next(max_q, "ceiling", best_q);
    }
    if !trials
        .get(&max_q)
        .is_some_and(|trial| trial.fits.unwrap_or(false))
    {
        return done(best_q);
    }
    if let Some(mid) = next_missing_binary_quantizer(start_q, max_q, &trials) {
        return next(mid, "bisect", best_q);
    }
    if let Some(refine_q) = next_missing_refinement_quantizer(best_q, min_q, radius, &trials) {
        return next(refine_q, "refine", best_q);
    }
    done(best_q)
}

pub fn package_fit_budget_json(options_json: &str) -> Result<String> {
    let input: PackageFitBudgetInput =
        serde_json::from_str(options_json).context("package fit budget options are invalid")?;
    let budget = package_fit_budget(&input);
    serde_json::to_string(&budget).context("failed to serialize package fit budget")
}

pub fn package_fit_budget(input: &PackageFitBudgetInput) -> PackageFitBudget {
    let capacity = package_u64(input.capacity.as_ref());
    let base_wvs1_bytes = package_u64(input.base_wvs1_bytes.as_ref());
    let photo_count = package_u64(input.photo_count.as_ref());
    let available_bytes = capacity.saturating_sub(base_wvs1_bytes);
    let cover_budget_bytes = if capacity > 0 {
        available_bytes / PACKAGE_COVER_MAX_BUDGET_DIVISOR
    } else {
        0
    };
    let remaining_bytes = capacity.saturating_sub(base_wvs1_bytes);
    let per_photo_budget_bytes = if capacity > 0 && photo_count > 0 {
        remaining_bytes / photo_count
    } else {
        0
    };
    PackageFitBudget {
        capacity,
        base_wvs1_bytes,
        available_bytes,
        remaining_bytes,
        cover_budget_bytes,
        photo_count,
        per_photo_budget_bytes,
    }
}

pub fn build_package_sidecar_render_options_json(options_json: &str) -> Result<String> {
    let input: PackageSidecarRenderOptionsInput =
        serde_json::from_str(options_json).context("package sidecar render options are invalid")?;
    Ok(build_package_sidecar_render_options(&input).to_string())
}

pub fn build_package_sidecar_render_options(
    input: &PackageSidecarRenderOptionsInput,
) -> serde_json::Value {
    let payload_bytes = package_u64(input.payload_bytes.as_ref());
    let capacity_bytes = package_u64(input.capacity_bytes.as_ref());
    let seed = package_u64(input.seed.as_ref());
    let utilization = if capacity_bytes > 0 && payload_bytes > 0 {
        ((payload_bytes as f64) / (capacity_bytes as f64)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let strength = if capacity_bytes > 0 {
        0.12 + utilization * 0.36
    } else {
        0.22
    };
    let strength = ((strength.clamp(0.0, 0.5) * 100.0).round()) / 100.0;
    let grain = if utilization > 0.85 {
        5
    } else if utilization > 0.55 {
        4
    } else {
        3
    };

    let mut sidecar = serde_json::Map::new();
    sidecar.insert("seed".to_string(), serde_json::json!(seed));
    sidecar.insert(
        "carriers".to_string(),
        serde_json::json!(PACKAGE_SIDECAR_CARRIERS.to_vec()),
    );
    sidecar.insert(
        "scheme".to_string(),
        serde_json::json!(PACKAGE_SIDECAR_SCHEME),
    );
    sidecar.insert(
        "labelTuning".to_string(),
        serde_json::json!({
            "enabled": true,
            "targetLuma": 128,
            "strength": strength,
            "grain": grain,
        }),
    );

    if let Some(wvs1_base64) = input
        .wvs1_base64
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        sidecar.insert("wvs1Base64".to_string(), serde_json::json!(wvs1_base64));
    } else {
        sidecar.insert(
            "items".to_string(),
            input
                .items
                .clone()
                .unwrap_or_else(|| serde_json::Value::Array(Vec::new())),
        );
    }

    serde_json::json!({ "sidecar": serde_json::Value::Object(sidecar) })
}

fn package_quantizer_trials_by_quantizer(
    input: &PackageQuantizerSearchPlanInput,
    min_q: u8,
    max_q: u8,
) -> BTreeMap<u8, PackageQuantizerTrialInput> {
    let mut trials = BTreeMap::new();
    for trial in &input.trials {
        let q = package_photo_quantizer(trial.quantizer.as_ref()).clamp(min_q, max_q);
        trials.insert(q, trial.clone());
    }
    trials
}

fn best_package_quantizer_fit(trials: &BTreeMap<u8, PackageQuantizerTrialInput>) -> Option<u8> {
    let mut best = None;
    for (q, trial) in trials {
        if !trial.fits.unwrap_or(false) {
            continue;
        }
        let Some(current_q) = best else {
            best = Some(*q);
            continue;
        };
        if *q < current_q
            || (*q == current_q
                && package_trial_budget_ratio(trial)
                    > trials
                        .get(&current_q)
                        .map(package_trial_budget_ratio)
                        .unwrap_or(1.0))
        {
            best = Some(*q);
        }
    }
    best
}

fn next_missing_binary_quantizer(
    mut low: u8,
    mut high: u8,
    trials: &BTreeMap<u8, PackageQuantizerTrialInput>,
) -> Option<u8> {
    while high.saturating_sub(low) > 1 {
        let mid = low + (high - low) / 2;
        let Some(trial) = trials.get(&mid) else {
            return Some(mid);
        };
        if trial.fits.unwrap_or(false) {
            high = mid;
        } else {
            low = mid;
        }
    }
    None
}

fn next_missing_refinement_quantizer(
    best_q: Option<u8>,
    min_q: u8,
    radius: u8,
    trials: &BTreeMap<u8, PackageQuantizerTrialInput>,
) -> Option<u8> {
    let best_q = best_q?;
    let lower = best_q.saturating_sub(radius).max(min_q);
    (lower..best_q).find(|q| !trials.contains_key(q))
}

fn package_trial_budget_ratio(trial: &PackageQuantizerTrialInput) -> f64 {
    let budget = package_number(trial.budget_bytes.as_ref()).unwrap_or(0.0);
    let contribution = package_number(trial.contribution_bytes.as_ref())
        .or_else(|| package_number(trial.wvs1_bytes.as_ref()))
        .unwrap_or(0.0);
    if budget > 0.0 {
        contribution / budget
    } else {
        1.0
    }
}

fn package_file_cache_key(input: &PackageImageCacheKeyInput) -> String {
    package_file_cache_key_from_parts(
        input.file_name.as_deref(),
        input.file_size.as_ref(),
        input.file_last_modified.as_ref(),
    )
}

fn package_file_cache_key_from_parts(
    file_name: Option<&str>,
    file_size: Option<&serde_json::Value>,
    file_last_modified: Option<&serde_json::Value>,
) -> String {
    format!(
        "{}:{}:{}",
        file_name.unwrap_or(""),
        package_u64(file_size),
        package_u64(file_last_modified)
    )
}

fn package_photo_quantizer(value: Option<&serde_json::Value>) -> u8 {
    let Some(number) = package_number(value) else {
        return PACKAGE_PHOTO_DEFAULT_QUANTIZER;
    };
    number
        .round()
        .clamp(0.0, f64::from(PACKAGE_PHOTO_MAX_QUANTIZER)) as u8
}

fn package_effective_min_quantizer(value: Option<&serde_json::Value>) -> u8 {
    package_photo_quantizer(value).max(PACKAGE_PHOTO_SEARCH_MIN_QUANTIZER)
}

fn package_photo_inner(value: Option<&serde_json::Value>) -> u32 {
    let Some(number) = package_number(value) else {
        return PACKAGE_PHOTO_MAX_INNER;
    };
    number
        .round()
        .clamp(1.0, f64::from(PACKAGE_PHOTO_MAX_INNER)) as u32
}

fn normalize_package_crop(value: Option<&serde_json::Value>) -> PackageNormalizedCrop {
    let object = value.and_then(serde_json::Value::as_object);
    PackageNormalizedCrop {
        x: package_range(object.and_then(|object| object.get("x")), 0.0, 1.0, 0.5),
        y: package_range(object.and_then(|object| object.get("y")), 0.0, 1.0, 0.5),
        zoom: package_range(
            object.and_then(|object| object.get("zoom")),
            COVER_CROP_ZOOM_MIN,
            COVER_CROP_ZOOM_MAX,
            1.0,
        ),
    }
}

fn package_crop_cache_key(crop: &PackageNormalizedCrop) -> String {
    format!("crop-{:.4}-{:.4}-{:.4}", crop.x, crop.y, crop.zoom)
}

fn normalize_package_color_mode(value: Option<&str>) -> String {
    match value.unwrap_or("").to_ascii_lowercase().as_str() {
        PACKAGE_COLOR_MODE_RGB => PACKAGE_COLOR_MODE_RGB.to_string(),
        PACKAGE_COLOR_MODE_GRAYSCALE => PACKAGE_COLOR_MODE_GRAYSCALE.to_string(),
        _ => PACKAGE_COLOR_MODE_RGB.to_string(),
    }
}

fn package_color_mode_is_monochrome(value: &str) -> bool {
    value == PACKAGE_COLOR_MODE_GRAYSCALE
}

fn package_range(value: Option<&serde_json::Value>, min: f64, max: f64, fallback: f64) -> f64 {
    package_number(value)
        .filter(|number| number.is_finite())
        .unwrap_or(fallback)
        .clamp(min, max)
}

fn package_u64(value: Option<&serde_json::Value>) -> u64 {
    match value {
        Some(serde_json::Value::Number(number)) => number.as_u64().unwrap_or_else(|| {
            number
                .as_f64()
                .filter(|number| number.is_finite() && *number > 0.0)
                .map(|number| number.floor() as u64)
                .unwrap_or(0)
        }),
        Some(serde_json::Value::String(text)) => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite() && *number > 0.0)
            .map(|number| number.floor() as u64)
            .unwrap_or(0),
        _ => 0,
    }
}

fn package_number(value: Option<&serde_json::Value>) -> Option<f64> {
    match value {
        Some(serde_json::Value::Number(number)) => number.as_f64(),
        Some(serde_json::Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|number| number.is_finite())
}

fn sidecar_item_stored_bytes(
    input: &SidecarItemInput,
    item_type: u8,
    codec: u8,
) -> Result<(Vec<u8>, Option<u32>)> {
    if let Some(data_base64) = input.data_base64.as_deref() {
        let bytes = decode_base64_text(data_base64, "sidecar item dataBase64")?;
        return Ok((bytes, input.raw_byte_length));
    }
    if matches!(codec, SIDECAR_CODEC_RAW | SIDECAR_CODEC_DEFLATE_RAW) {
        if item_type == SIDECAR_TYPE_UTF8_TEXT {
            if let Some(text) = input.text.as_deref() {
                let raw = text.as_bytes();
                let raw_len =
                    u32::try_from(raw.len()).context("sidecar text item exceeds u32 length")?;
                return if codec == SIDECAR_CODEC_DEFLATE_RAW {
                    Ok((compress_deflate_raw(raw)?, Some(raw_len)))
                } else {
                    Ok((raw.to_vec(), Some(raw_len)))
                };
            }
        }
        if item_type == SIDECAR_TYPE_JSON {
            if let Some(json) = input.json.as_ref() {
                let raw = serde_json::to_vec(json).context("failed to serialize sidecar JSON item")?;
                let raw_len =
                    u32::try_from(raw.len()).context("sidecar JSON item exceeds u32 length")?;
                return if codec == SIDECAR_CODEC_DEFLATE_RAW {
                    Ok((compress_deflate_raw(&raw)?, Some(raw_len)))
                } else {
                    Ok((raw, Some(raw_len)))
                };
            }
        }
    }
    bail!("sidecar item requires dataBase64, except raw/deflate-raw text/json items may use text/json")
}

pub fn build_sidecar_container_from_items(items: &[SidecarItemInput]) -> Result<Vec<u8>> {
    if items.len() > u16::MAX as usize {
        bail!("sidecar item count exceeds u16 limit");
    }
    let mut item_bytes = Vec::new();
    for input in items {
        let item_type = parse_sidecar_item_type(&input.item_type)?;
        let codec = parse_sidecar_codec(&input.codec)?;
        if input.flags != 0 {
            bail!("sidecar item flags must be 0 in this version");
        }
        let (stored, inferred_raw_len) = sidecar_item_stored_bytes(input, item_type, codec)?;
        if stored.len() > u32::MAX as usize {
            bail!("sidecar item stored data exceeds u32 length limit");
        }
        let raw_byte_length = if codec == SIDECAR_CODEC_RAW {
            u32::try_from(stored.len()).context("sidecar raw item exceeds u32 length limit")?
        } else {
            input
                .raw_byte_length
                .or(inferred_raw_len)
                .unwrap_or(SIDECAR_RAW_LENGTH_ABSENT)
        };
        let name = input.name.as_deref().unwrap_or("");
        let mime = input
            .mime
            .as_deref()
            .unwrap_or(default_sidecar_mime(item_type, codec));
        validate_sidecar_name(name, "item name")?;
        validate_sidecar_name(mime, "MIME type")?;
        validate_sidecar_item_payload(item_type, codec, raw_byte_length, &stored, mime)?;
        let name_bytes = name.as_bytes();
        let mime_bytes = mime.as_bytes();
        if name_bytes.len() > u16::MAX as usize {
            bail!("sidecar item name exceeds u16 length limit");
        }
        if mime_bytes.len() > u16::MAX as usize {
            bail!("sidecar item MIME type exceeds u16 length limit");
        }
        item_bytes.push(item_type);
        item_bytes.push(codec);
        item_bytes.push(input.flags);
        item_bytes.push(0);
        item_bytes.extend_from_slice(&raw_byte_length.to_be_bytes());
        item_bytes.extend_from_slice(&(stored.len() as u32).to_be_bytes());
        item_bytes.extend_from_slice(&(name_bytes.len() as u16).to_be_bytes());
        item_bytes.extend_from_slice(&(mime_bytes.len() as u16).to_be_bytes());
        item_bytes.extend_from_slice(name_bytes);
        item_bytes.extend_from_slice(mime_bytes);
        item_bytes.extend_from_slice(&stored);
    }

    let total_length = 12usize
        .checked_add(item_bytes.len())
        .context("sidecar container length overflow")?;
    if total_length > u32::MAX as usize {
        bail!("sidecar container exceeds u32 length limit");
    }
    let mut out = Vec::with_capacity(total_length);
    out.extend_from_slice(SIDECAR_MAGIC);
    out.push(SIDECAR_CONTAINER_VERSION);
    out.push(0);
    out.extend_from_slice(&(items.len() as u16).to_be_bytes());
    out.extend_from_slice(&(total_length as u32).to_be_bytes());
    out.extend_from_slice(&item_bytes);
    validate_sidecar_container(&out)?;
    Ok(out)
}

pub fn build_sidecar_container_from_items_json(raw: &str) -> Result<Vec<u8>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SidecarItemsWrapper {
        items: Vec<SidecarItemInput>,
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("sidecar items JSON is empty");
    }
    let items = if trimmed.starts_with('[') {
        serde_json::from_str::<Vec<SidecarItemInput>>(trimmed)
            .context("sidecar items JSON must be an item array")?
    } else {
        serde_json::from_str::<SidecarItemsWrapper>(trimmed)
            .context("sidecar items JSON must be an item array or {\"items\": [...] }")?
            .items
    };
    build_sidecar_container_from_items(&items)
}

fn read_u16be(bytes: &[u8], offset: usize, label: &str) -> Result<u16> {
    if offset + 2 > bytes.len() {
        bail!("{label} is truncated");
    }
    Ok(u16::from_be_bytes(
        bytes[offset..offset + 2].try_into().expect("slice length"),
    ))
}

fn read_u32be(bytes: &[u8], offset: usize, label: &str) -> Result<u32> {
    if offset + 4 > bytes.len() {
        bail!("{label} is truncated");
    }
    Ok(u32::from_be_bytes(
        bytes[offset..offset + 4].try_into().expect("slice length"),
    ))
}

pub fn validate_sidecar_container(bytes: &[u8]) -> Result<SidecarContainerValidation> {
    if bytes.len() < 12 {
        bail!("sidecar container is too short");
    }
    if &bytes[..4] != SIDECAR_MAGIC {
        bail!("sidecar container magic is unsupported");
    }
    let version = bytes[4];
    if version != SIDECAR_CONTAINER_VERSION {
        bail!("unsupported sidecar container version {version}");
    }
    let flags = bytes[5];
    if flags != 0 {
        bail!("sidecar container flags must be 0 in this version");
    }
    let item_count = read_u16be(bytes, 6, "sidecar item count")? as usize;
    let total_length = read_u32be(bytes, 8, "sidecar total length")? as usize;
    if total_length != bytes.len() {
        bail!("sidecar total length does not match byte stream length");
    }

    let mut offset = 12usize;
    let mut items = Vec::with_capacity(item_count);
    for _ in 0..item_count {
        if offset + 16 > bytes.len() {
            bail!("sidecar item header is truncated");
        }
        let item_type = bytes[offset];
        let codec = bytes[offset + 1];
        let item_flags = bytes[offset + 2];
        let reserved = bytes[offset + 3];
        if item_flags != 0 {
            bail!("sidecar item flags must be 0 in this version");
        }
        if reserved != 0 {
            bail!("sidecar item reserved byte must be 0");
        }
        let raw_byte_length = read_u32be(bytes, offset + 4, "sidecar item raw length")?;
        let stored_byte_length = read_u32be(bytes, offset + 8, "sidecar item stored length")?;
        let name_len = read_u16be(bytes, offset + 12, "sidecar item name length")? as usize;
        let mime_len = read_u16be(bytes, offset + 14, "sidecar item MIME length")? as usize;
        offset += 16;
        let item_end = offset
            .checked_add(name_len)
            .and_then(|value| value.checked_add(mime_len))
            .and_then(|value| value.checked_add(stored_byte_length as usize))
            .context("sidecar item length overflow")?;
        if item_end > bytes.len() {
            bail!("sidecar item payload is truncated");
        }
        let name = std::str::from_utf8(&bytes[offset..offset + name_len])
            .context("sidecar item name is not valid UTF-8")?
            .to_string();
        offset += name_len;
        let mime = std::str::from_utf8(&bytes[offset..offset + mime_len])
            .context("sidecar item MIME type is not valid ASCII/UTF-8")?
            .to_string();
        offset += mime_len;
        let stored = &bytes[offset..offset + stored_byte_length as usize];
        offset += stored_byte_length as usize;

        validate_sidecar_name(&name, "item name")?;
        validate_sidecar_name(&mime, "MIME type")?;
        validate_sidecar_item_payload(item_type, codec, raw_byte_length, stored, &mime)?;
        items.push(SidecarItemValidation {
            item_type,
            item_type_name: sidecar_type_name(item_type),
            codec,
            codec_name: sidecar_codec_name(codec),
            flags: item_flags,
            raw_byte_length: (raw_byte_length != SIDECAR_RAW_LENGTH_ABSENT)
                .then_some(raw_byte_length),
            stored_byte_length,
            name,
            mime,
        });
    }
    if offset != bytes.len() {
        bail!("sidecar container has trailing bytes");
    }
    Ok(SidecarContainerValidation {
        ok: true,
        version,
        flags,
        item_count,
        total_length,
        items,
    })
}

fn decode_sidecar_item_payload(
    item_type: u8,
    codec: u8,
    raw_byte_length: u32,
    stored: &[u8],
) -> Result<Vec<u8>> {
    let decoded = match codec {
        SIDECAR_CODEC_RAW | SIDECAR_CODEC_AVIF => stored.to_vec(),
        SIDECAR_CODEC_DEFLATE_RAW => decompress_deflate_raw(stored, raw_byte_length)?,
        SIDECAR_CODEC_ZSTD => bail!("zstd sidecar item extraction is not implemented"),
        _ => stored.to_vec(),
    };
    if raw_byte_length != SIDECAR_RAW_LENGTH_ABSENT && decoded.len() != raw_byte_length as usize {
        bail!(
            "decoded sidecar item length {} does not match declared raw length {}",
            decoded.len(),
            raw_byte_length
        );
    }
    if item_type == SIDECAR_TYPE_UTF8_TEXT {
        std::str::from_utf8(&decoded)
            .context("decoded UTF-8 text sidecar item is not valid UTF-8")?;
    }
    if item_type == SIDECAR_TYPE_JSON {
        serde_json::from_slice::<serde_json::Value>(&decoded)
            .context("decoded JSON sidecar item is not valid JSON")?;
    }
    Ok(decoded)
}

pub fn decode_sidecar_container_items(bytes: &[u8]) -> Result<SidecarDecodedItems> {
    let validation = validate_sidecar_container(bytes)?;
    let item_count = read_u16be(bytes, 6, "sidecar item count")? as usize;
    let mut offset = 12usize;
    let mut items = Vec::with_capacity(item_count);
    for _ in 0..item_count {
        if offset + 16 > bytes.len() {
            bail!("sidecar item header is truncated");
        }
        let item_type = bytes[offset];
        let codec = bytes[offset + 1];
        let flags = bytes[offset + 2];
        let raw_byte_length = read_u32be(bytes, offset + 4, "sidecar item raw length")?;
        let stored_byte_length = read_u32be(bytes, offset + 8, "sidecar item stored length")?;
        let name_len = read_u16be(bytes, offset + 12, "sidecar item name length")? as usize;
        let mime_len = read_u16be(bytes, offset + 14, "sidecar item MIME length")? as usize;
        offset += 16;
        let item_end = offset
            .checked_add(name_len)
            .and_then(|value| value.checked_add(mime_len))
            .and_then(|value| value.checked_add(stored_byte_length as usize))
            .context("sidecar item length overflow")?;
        if item_end > bytes.len() {
            bail!("sidecar item payload is truncated");
        }
        let name = std::str::from_utf8(&bytes[offset..offset + name_len])
            .context("sidecar item name is not valid UTF-8")?
            .to_string();
        offset += name_len;
        let mime = std::str::from_utf8(&bytes[offset..offset + mime_len])
            .context("sidecar item MIME type is not valid ASCII/UTF-8")?
            .to_string();
        offset += mime_len;
        let stored_byte_offset = offset;
        let stored = &bytes[offset..offset + stored_byte_length as usize];
        offset += stored_byte_length as usize;
        let decoded = decode_sidecar_item_payload(item_type, codec, raw_byte_length, stored)?;
        let text = if item_type == SIDECAR_TYPE_UTF8_TEXT {
            Some(
                std::str::from_utf8(&decoded)
                    .context("decoded UTF-8 text sidecar item is not valid UTF-8")?
                    .to_string(),
            )
        } else {
            None
        };
        let json = if item_type == SIDECAR_TYPE_JSON {
            Some(
                serde_json::from_slice::<serde_json::Value>(&decoded)
                    .context("decoded JSON sidecar item is not valid JSON")?,
            )
        } else {
            None
        };
        items.push(SidecarDecodedItem {
            item_type,
            item_type_name: sidecar_type_name(item_type),
            codec,
            codec_name: sidecar_codec_name(codec),
            flags,
            raw_byte_length: (raw_byte_length != SIDECAR_RAW_LENGTH_ABSENT)
                .then_some(raw_byte_length),
            stored_byte_length,
            stored_byte_offset,
            decoded_byte_length: decoded.len(),
            name,
            mime,
            stored_data_base64: general_purpose::STANDARD.encode(stored),
            data_base64: general_purpose::STANDARD.encode(&decoded),
            text,
            json,
        });
    }
    if offset != bytes.len() {
        bail!("sidecar container has trailing bytes");
    }
    Ok(SidecarDecodedItems {
        ok: true,
        validation,
        items,
    })
}

pub fn parse_sidecar_carrier(raw: &str) -> Result<SidecarCarrier> {
    match raw
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '-', '_'], "")
        .as_str()
    {
        "label" => Ok(SidecarCarrier::Label),
        "intergroove" | "intragroove" | "groove" => Ok(SidecarCarrier::Intergroove),
        "leadin" => Ok(SidecarCarrier::LeadIn),
        // Normalized: the `_` is stripped above, so the spelling here must be
        // the joined one. `deadwax` is the same band under its other name.
        "silentgroove" | "deadwax" => Ok(SidecarCarrier::SilentGroove),
        "trailer" | "runout" | "leadout" | "lockedgroove" => Ok(SidecarCarrier::Trailer),
        // The rim band and the clearance above the label are intergroove. This
        // spelling named them when they were a region of their own, and it
        // named the lead-in groove alongside them, which is a carrier in its
        // own right now.
        "leadinsilentgroove" | "leadsilentgroove" => Ok(SidecarCarrier::Intergroove),
        _ => bail!("unknown sidecar carrier: {raw}"),
    }
}

pub fn sidecar_carrier_name(carrier: SidecarCarrier) -> &'static str {
    match carrier {
        SidecarCarrier::Label => "label",
        SidecarCarrier::Intergroove => "intergroove",
        SidecarCarrier::LeadIn => "leadIn",
        SidecarCarrier::SilentGroove => "silent_groove",
        SidecarCarrier::Trailer => "trailer",
    }
}

pub fn normalize_sidecar_carriers(raw: Option<&[String]>) -> Result<Vec<SidecarCarrier>> {
    let mut carriers = Vec::new();
    if let Some(raw) = raw {
        for value in raw {
            let carrier = parse_sidecar_carrier(value)?;
            if !carriers.contains(&carrier) {
                carriers.push(carrier);
            }
        }
    } else {
        carriers.push(SidecarCarrier::Label);
        carriers.push(SidecarCarrier::Intergroove);
    }
    if carriers.is_empty() {
        bail!("sidecar carriers must not be empty");
    }
    Ok(carriers)
}

pub fn default_sidecar_carriers() -> Vec<SidecarCarrier> {
    vec![SidecarCarrier::Label, SidecarCarrier::Intergroove]
}

fn optional_record_profile(record_profile: Option<&str>) -> Option<&str> {
    record_profile
        .map(str::trim)
        .filter(|profile| !profile.is_empty() && !profile.eq_ignore_ascii_case("auto"))
}

fn record_profile_candidates(record_profile: Option<&str>) -> Result<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut candidates = Vec::new();

    if let Some(profile) = optional_record_profile(record_profile) {
        let normalized = record_core::normalize_record_profile_name(profile)?;
        seen.insert(normalized.clone());
        candidates.push(normalized);
    }

    for &profile in record_core::known_record_profile_names() {
        let normalized = record_core::normalize_record_profile_name(profile)?;
        if seen.insert(normalized.clone()) {
            candidates.push(normalized);
        }
    }

    Ok(candidates)
}

/// The descriptor of a record, and the octets it occupies.
///
/// The length is what a carrier plan starts its groove runs past, so it is
/// carried alongside the fields rather than recovered a second time.
fn decode_record_descriptor_resolving_profile(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<(String, record_descriptor::RecordDescriptor, usize)> {
    let mut failures = Vec::new();

    for profile in record_profile_candidates(record_profile)? {
        match record_decode::decode_record_descriptor_bytes_from_png(png_bytes, Some(&profile)) {
            Ok((normalized_profile, bytes)) => {
                let descriptor = record_descriptor::decode_record_descriptor_bytes(&bytes)?;
                return Ok((normalized_profile, descriptor, bytes.len()));
            }
            Err(error) => failures.push(format!("{profile}: {error:#}")),
        }
    }

    bail!(
        "failed to decode record descriptor for known profiles; tried {}",
        failures.join(" | ")
    )
}

fn load_png_rgba(png_bytes: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    let image = load_from_memory(png_bytes)
        .context("failed to decode record PNG")?
        .to_rgba8();
    let (width, height) = image.dimensions();
    Ok((width as usize, height as usize, image.into_raw()))
}

fn decode_record_png_context(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<RecordPngContext> {
    let (width, height, rgba) = load_png_rgba(png_bytes)?;
    let (record_profile, descriptor, descriptor_bytes) =
        decode_record_descriptor_resolving_profile(png_bytes, record_profile)?;

    Ok(RecordPngContext {
        width,
        height,
        rgba,
        record_profile,
        descriptor,
        descriptor_bytes,
    })
}

fn write_rgba_png(width: usize, height: usize, rgba: &[u8]) -> Result<Vec<u8>> {
    if rgba.len() != width.saturating_mul(height).saturating_mul(4) {
        bail!("RGBA buffer length does not match width * height * 4");
    }

    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::NoFilter);
    encoder
        .write_image(rgba, width as u32, height as u32, ExtendedColorType::Rgba8)
        .context("failed to encode RGBA PNG")?;
    Ok(out)
}

fn sidecar_label_inner_radius(
    geometry: &record_core::RecordProfileGeometry,
    has_dink: bool,
) -> i32 {
    record_core::label_sidecar_inner_radius_for_centre(geometry, has_dink)
}

fn sidecar_label_outer_radius(geometry: &record_core::RecordProfileGeometry) -> i32 {
    record_core::label_sidecar_outer_radius_from_profile_geometry(geometry)
}

fn sidecar_lead_in_outer_radius(geometry: &record_core::RecordProfileGeometry) -> i32 {
    (geometry.outer_radius - record_core::LEAD_IN_OUTER_EDGE_INSET)
        .max(geometry.payload_outer_radius + 1)
}

#[inline]
fn pixel_center_dist_sq_q2(x: usize, y: usize, width: usize, height: usize) -> i64 {
    let dx2 = 2 * (x as i64) + 1 - (width as i64);
    let dy2 = 2 * (y as i64) + 1 - (height as i64);
    dx2 * dx2 + dy2 * dy2
}

fn sidecar_descriptor_geometry(
    width: usize,
    height: usize,
    b_value: f64,
    spiral_family: &record_core::SpiralFamily,
    record_profile: &str,
    has_dink: bool,
) -> Result<serde_json::Value> {
    let geometry = record_core::describe_record_profile(record_profile)?;
    Ok(serde_json::json!({
        "recordProfile": geometry.record_profile,
        "width": width,
        "height": height,
        "center": {
            "x": width as f64 / 2.0,
            "y": height as f64 / 2.0,
        },
        "bValue": b_value,
        "spiralFamily": spiral_family,
        "label": {
            "innerRadius": sidecar_label_inner_radius(&geometry, has_dink),
            "outerRadius": sidecar_label_outer_radius(&geometry),
            "dinkCutout": has_dink,
        },
        "intergroove": {
            "innerRadius": geometry.payload_inner_radius,
            "outerRadius": geometry.payload_outer_radius,
            "excludesPayloadSpiralPixels": true,
        },
        "leadIn": {
            "leadIn": {
                "innerRadius": geometry.payload_outer_radius,
                "outerRadius": sidecar_lead_in_outer_radius(&geometry),
            },
            "silent_groove": {
                "innerRadius": sidecar_label_outer_radius(&geometry),
                "outerRadius": geometry.payload_inner_radius,
            },
            "excludesMetadataSpiralPixels": true,
            "excludesPayloadSpiralPixels": true,
        },
    }))
}

/// The cut inner radius a sidecar traces the run-out with, from the
/// descriptor that the record carries.
///
/// Zero declares a programme that reached the label and left no lead-out, and
/// the compact band follows. Any other value is the radius the groove stopped
/// at, and the band that the cut left follows from it.
fn sidecar_cut_inner_radius(descriptor: &record_descriptor::RecordDescriptor) -> Option<i32> {
    match descriptor.cut_inner_radius {
        0 => None,
        radius => Some(i32::from(radius)),
    }
}

/// The pixels a sidecar must not write to: the lead-in band and the run-out.
///
/// The run-out is traced with the record's own cut inner radius. The band
/// begins at the ceiling that the cut left, so its outermost turn stands as
/// far out as the programme stopped. Tracing it with no radius gives the
/// compact band below the payload inner radius, which leaves every turn above
/// that radius unprotected on a record cut near the rim. A sidecar then writes
/// over live groove, and the descriptor bytes that the run-out carries are
/// lost.
fn build_sidecar_protected_metadata_pixels(
    width: usize,
    height: usize,
    record_profile: &str,
    b_value: f64,
    spiral_family: &record_core::SpiralFamily,
    cut_inner_radius: Option<i32>,
    clockwise: bool,
    revision: u8,
) -> Result<Vec<bool>> {
    let mut protected = vec![false; width * height];
    for pixel_index in
        record_core::build_lead_in_spiral_indices(width, height, record_profile, None, None, None)?
    {
        protected[pixel_index] = true;
    }
    for pixel_index in record_core::build_run_out_spiral_indices_at(
        width,
        height,
        b_value,
        spiral_family,
        record_profile,
        cut_inner_radius,
        clockwise,
        revision,
    )? {
        protected[pixel_index] = true;
    }
    // The silent groove is a band of its own. The spiral mask holds the programme's
    // groove, and the two bands are traced apart, so a silent groove pixel reads as
    // off-groove and falls into the intergroove pool. That pool is written by
    // pair-sign modulation, and the silent groove carries bytes, so a pixel in both
    // is written twice.
    if let Some(radius) = cut_inner_radius {
        for pixel_index in record_core::build_silent_groove_spiral_indices_at(
            width,
            height,
            b_value,
            spiral_family,
            record_profile,
            radius,
            clockwise,
            revision,
        )? {
            protected[pixel_index] = true;
        }
    }
    Ok(protected)
}

fn text_avoid_spec_from_descriptor(
    _descriptor: &record_descriptor::RecordDescriptor,
) -> Option<TextAvoidSpec> {
    None
}

fn apply_text_avoid_spec(
    _protected: &mut [bool],
    _width: usize,
    _height: usize,
    _text_avoid: Option<&TextAvoidSpec>,
) {
}

#[allow(clippy::too_many_arguments)]
fn label_sidecar_pixels(
    width: usize,
    height: usize,
    record_profile: &str,
    b_value: f64,
    spiral_family: &record_core::SpiralFamily,
    cut_inner_radius: Option<i32>,
    text_avoid: Option<&TextAvoidSpec>,
    clockwise: bool,
    revision: u8,
    has_dink: bool,
) -> Result<Vec<usize>> {
    let geometry = record_core::describe_record_profile(record_profile)?;
    let mut protected = build_sidecar_protected_metadata_pixels(
        width,
        height,
        &geometry.record_profile,
        b_value,
        spiral_family,
        cut_inner_radius,
        clockwise,
        revision,
    )?;
    apply_text_avoid_spec(&mut protected, width, height, text_avoid);
    let inner = i64::from(sidecar_label_inner_radius(&geometry, has_dink).max(0));
    let outer = i64::from(sidecar_label_outer_radius(&geometry).max(0));
    let inner_sq_q2 = 4 * inner * inner;
    let outer_sq_q2 = 4 * outer * outer;
    let mut pixels = Vec::new();

    for y in 0..height {
        for x in 0..width {
            let dist_sq_q2 = pixel_center_dist_sq_q2(x, y, width, height);
            if dist_sq_q2 <= inner_sq_q2 || dist_sq_q2 >= outer_sq_q2 {
                continue;
            }
            let pixel = y * width + x;
            if !protected[pixel] {
                pixels.push(pixel);
            }
        }
    }

    Ok(pixels)
}

#[allow(clippy::too_many_arguments)]
fn sidecar_pixel_in_carrier_regions(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    geometry: &record_core::RecordProfileGeometry,
    off_groove: bool,
    regions: SidecarCarrierRegions,
    has_dink: bool,
) -> bool {
    let dist_sq_q2 = pixel_center_dist_sq_q2(x, y, width, height);
    let label_inner = i64::from(sidecar_label_inner_radius(geometry, has_dink).max(0));
    let label_outer = i64::from(sidecar_label_outer_radius(geometry).max(0));
    let lead_in_outer = i64::from(sidecar_lead_in_outer_radius(geometry).max(0));
    let label_inner_sq_q2 = 4 * label_inner * label_inner;
    let label_outer_sq_q2 = 4 * label_outer * label_outer;
    let lead_in_outer_sq_q2 = 4 * lead_in_outer * lead_in_outer;

    let in_label =
        regions.label && dist_sq_q2 > label_inner_sq_q2 && dist_sq_q2 < label_outer_sq_q2;
    let in_intergroove = regions.intergroove
        && off_groove
        && dist_sq_q2 > label_outer_sq_q2
        && dist_sq_q2 < lead_in_outer_sq_q2;
    in_label || in_intergroove
}

/// How a run of groove pixels carries bytes.
///
/// All groove carrier bands (lead-in, silent groove, and run-out trailer) use
/// self-bootstrapping 6-bit 2-2-2 RGB-LSB coding, preserving each pixel's
/// visual colour to within ±2 per channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrooveEncoding {
    /// Six bits per pixel in the bottom two bits of R, G, and B.
    RgbLsb2,
}

impl GrooveEncoding {
    /// How many bytes `pixels` pixels hold.
    pub fn byte_capacity(&self, pixels: usize) -> usize {
        match self {
            Self::RgbLsb2 => record_descriptor::metadata_byte_capacity_for_pixel_count(pixels),
        }
    }

    /// How many pixels `bytes` bytes take.
    pub fn pixel_count(&self, bytes: usize) -> usize {
        match self {
            Self::RgbLsb2 => record_descriptor::metadata_pixel_count_for_byte_length(bytes),
        }
    }
}

/// One run of sidecar carrier, in fill order.
#[derive(Debug, Clone)]
pub enum SidecarRun {
    /// Groove pixels holding bytes directly.
    Groove {
        carrier: SidecarCarrier,
        indices: Vec<usize>,
        encoding: GrooveEncoding,
    },
    /// Off-groove pixel pairs holding bits by pair-sign modulation.
    Steg {
        carrier: SidecarCarrier,
        pairs: Vec<(usize, usize)>,
    },
}

impl SidecarRun {
    pub fn carrier(&self) -> SidecarCarrier {
        match self {
            Self::Groove { carrier, .. } | Self::Steg { carrier, .. } => *carrier,
        }
    }
}

/// The carriers a record offers, in fill order, with the bytes the descriptor
/// already holds taken off the front of each groove band.
///
/// The offsets are derived rather than declared. The lead-in fills first, to
/// its own capacity, and the trailer takes what spills. Both sides compute the
/// same split from the descriptor length, which a reader holds from the prefix
/// before it walks any band, so the wire carries no offset and the two cannot
/// disagree.
pub fn build_sidecar_plan(
    width: usize,
    height: usize,
    descriptor: &record_descriptor::RecordDescriptor,
    descriptor_byte_length: usize,
    carriers: &[SidecarCarrier],
    seed: u32,
    text_avoid: Option<&TextAvoidSpec>,
) -> Result<Vec<SidecarRun>> {
    let record_profile = descriptor.record_profile.as_str();
    let cut_inner_radius = sidecar_cut_inner_radius(descriptor);

    let lead_in_indices =
        record_core::build_lead_in_spiral_indices(width, height, record_profile, None, None, None)?;
    let lead_in_capacity =
        record_descriptor::metadata_byte_capacity_for_pixel_count(lead_in_indices.len());

    let mut runs = Vec::new();
    for carrier in SIDECAR_FILL_ORDER {
        if !carriers.contains(&carrier) {
            continue;
        }
        match carrier {
            SidecarCarrier::LeadIn => {
                // The descriptor fills this band from its first pixel. What is
                // left begins where those bytes end.
                let head = descriptor_byte_length.min(lead_in_capacity);
                let used = record_descriptor::metadata_pixel_count_for_byte_length(head);
                if used < lead_in_indices.len() {
                    runs.push(SidecarRun::Groove {
                        carrier,
                        indices: lead_in_indices[used..].to_vec(),
                        encoding: GrooveEncoding::RgbLsb2,
                    });
                }
            }
            SidecarCarrier::SilentGroove => {
                // The silent groove carries no programme and no descriptor, so
                // the whole band is free whenever the cut stopped short of the
                // run-out.
                let Some(radius) = cut_inner_radius else {
                    continue;
                };
                let indices = record_core::build_silent_groove_spiral_indices_at(
                    width,
                    height,
                    descriptor.b_value(),
                    &descriptor.spiral_family,
                    record_profile,
                    radius,
                    descriptor.spiral_clockwise,
                    descriptor.lead_out_geometry_revision,
                )?;
                if !indices.is_empty() {
                    runs.push(SidecarRun::Groove {
                        carrier,
                        indices,
                        encoding: GrooveEncoding::RgbLsb2,
                    });
                }
            }
            SidecarCarrier::Trailer => {
                let indices = record_core::build_run_out_spiral_indices_at(
                    width,
                    height,
                    descriptor.b_value(),
                    &descriptor.spiral_family,
                    record_profile,
                    cut_inner_radius,
                    descriptor.spiral_clockwise,
                    descriptor.lead_out_geometry_revision,
                )?;
                // What the descriptor spilled past the lead-in sits at the
                // front of this band.
                let spill = descriptor_byte_length.saturating_sub(lead_in_capacity);
                let used = record_descriptor::metadata_pixel_count_for_byte_length(spill);
                if used < indices.len() {
                    runs.push(SidecarRun::Groove {
                        carrier,
                        indices: indices[used..].to_vec(),
                        encoding: GrooveEncoding::RgbLsb2,
                    });
                }
            }
            SidecarCarrier::Intergroove | SidecarCarrier::Label => {
                let pairs = build_sidecar_carrier_region_pairs(
                    width,
                    height,
                    descriptor.b_value(),
                    &descriptor.spiral_family,
                    record_profile,
                    cut_inner_radius,
                    SidecarCarrierRegions {
                        label: carrier == SidecarCarrier::Label,
                        intergroove: carrier == SidecarCarrier::Intergroove,
                    },
                    seed,
                    text_avoid,
                    descriptor.spiral_clockwise,
                    descriptor.lead_out_geometry_revision,
                    descriptor.resolved_centre_hole().has_dink_cutout(),
                )?;
                if !pairs.is_empty() {
                    runs.push(SidecarRun::Steg { carrier, pairs });
                }
            }
        }
    }
    regions::protect_groove_and_carriers(width, height, descriptor, &mut runs)?;
    Ok(runs)
}

/// The bytes each run of a plan holds, in fill order.
///
/// A groove run holds a byte for every six to twelve pixels, which follows
/// from its encoding alone. A steg run holds a bit for every one or two pairs,
/// which follows from the picture under those pairs, so the raster decides it.
pub fn sidecar_plan_capacities(
    plan: &[SidecarRun],
    scheme: &str,
    rgba: &[u8],
) -> Result<Vec<(SidecarCarrier, usize)>> {
    let mut out = Vec::with_capacity(plan.len());
    for run in plan {
        let capacity = match run {
            SidecarRun::Groove {
                indices, encoding, ..
            } => encoding.byte_capacity(indices.len()),
            SidecarRun::Steg { pairs, .. } => {
                sidecar_bit_capacity_for_pairs(scheme, pairs, rgba)? / 8
            }
        };
        out.push((run.carrier(), capacity));
    }
    Ok(out)
}

/// The bytes a plan holds across every run.
pub fn sidecar_plan_capacity(plan: &[SidecarRun], scheme: &str, rgba: &[u8]) -> Result<usize> {
    Ok(sidecar_plan_capacities(plan, scheme, rgba)?
        .into_iter()
        .map(|(_, capacity)| capacity)
        .sum())
}

/// How a byte stream divides across a plan, run by run.
///
/// Each run takes what it holds until the stream runs out. The label is the
/// last run, so a writer reaches it when every carrier above it is full.
fn sidecar_plan_split(
    plan: &[SidecarRun],
    scheme: &str,
    rgba: &[u8],
    byte_length: usize,
) -> Result<Vec<(usize, usize)>> {
    let capacities = sidecar_plan_capacities(plan, scheme, rgba)?;
    let total: usize = capacities.iter().map(|(_, capacity)| capacity).sum();
    if byte_length > total {
        bail!("sidecar stream is {byte_length} bytes but the plan holds {total} bytes");
    }
    let mut spans = Vec::with_capacity(plan.len());
    let mut offset = 0usize;
    for (_, capacity) in capacities {
        let take = capacity.min(byte_length - offset);
        spans.push((offset, take));
        offset += take;
    }
    Ok(spans)
}

/// Paints `bytes` across a plan, in fill order.
///
/// The groove runs are written first and the steg runs after. The two sets of
/// pixels are disjoint: a groove pixel is protected from the steg pool, so a
/// groove write never moves a pair that a steg run is about to read.
pub fn paint_sidecar_bytes_into_plan(
    data: &mut [u8],
    _width: usize,
    _height: usize,
    plan: &[SidecarRun],
    scheme: &str,
    bytes: &[u8],
) -> Result<()> {
    let spans = sidecar_plan_split(plan, scheme, data, bytes.len())?;
    for (run, (offset, take)) in plan.iter().zip(spans) {
        if take == 0 {
            continue;
        }
        let slice = &bytes[offset..offset + take];
        match run {
            SidecarRun::Groove {
                indices, encoding, ..
            } => match encoding {
                GrooveEncoding::RgbLsb2 => {
                    record_cut::descriptor::paint_metadata_bytes_in_place(data, indices, slice);
                }
            },
            SidecarRun::Steg { pairs, .. } => {
                paint_bytes_into_pairs(data, pairs, scheme, slice)?;
            }
        }
    }
    Ok(())
}

/// Reads `byte_length` bytes back from a plan, in fill order.
pub fn read_sidecar_bytes_from_plan(
    rgba: &[u8],
    _width: usize,
    _height: usize,
    plan: &[SidecarRun],
    scheme: &str,
    byte_length: usize,
) -> Result<Vec<u8>> {
    let spans = sidecar_plan_split(plan, scheme, rgba, byte_length)?;
    let mut out = Vec::with_capacity(byte_length);
    for (run, (_, take)) in plan.iter().zip(spans) {
        if take == 0 {
            continue;
        }
        let label = sidecar_carrier_name(run.carrier());
        match run {
            SidecarRun::Groove {
                indices, encoding, ..
            } => match encoding {
                GrooveEncoding::RgbLsb2 => {
                    out.extend_from_slice(&record_descriptor::metadata_bytes_from_rgba(
                        rgba, indices, take, label,
                    )?)
                }
            },
            SidecarRun::Steg { pairs, .. } => out.extend_from_slice(
                &decode_pairsign_sidecar_bytes_from_pairs(rgba, pairs, scheme, take)?,
            ),
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn build_sidecar_carrier_region_pairs(
    width: usize,
    height: usize,
    b_value: f64,
    spiral_family: &record_core::SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    regions: SidecarCarrierRegions,
    seed: u32,
    text_avoid: Option<&TextAvoidSpec>,
    clockwise: bool,
    revision: u8,
    has_dink: bool,
) -> Result<Vec<(usize, usize)>> {
    let geometry = record_core::describe_record_profile(record_profile)?;
    let mask = if regions.intergroove {
        Some(record_core::build_spiral_mask_at(
            width,
            height,
            b_value,
            spiral_family,
            &geometry.record_profile,
            None,
            None,
            None,
            clockwise,
            revision,
        )?)
    } else {
        None
    };
    let mut protected = build_sidecar_protected_metadata_pixels(
        width,
        height,
        &geometry.record_profile,
        b_value,
        spiral_family,
        cut_inner_radius,
        clockwise,
        revision,
    )?;
    apply_text_avoid_spec(&mut protected, width, height, text_avoid);
    let mut pairs = Vec::new();

    for y in 0..height {
        let mut x = 0usize;
        while x + 1 < width {
            let first = y * width + x;
            let second = first + 1;
            if protected[first] || protected[second] {
                x += 1;
                continue;
            }

            let first_off_groove = mask
                .as_ref()
                .map(|mask| mask.kinds[first] == 0)
                .unwrap_or(false);
            let second_off_groove = mask
                .as_ref()
                .map(|mask| mask.kinds[second] == 0)
                .unwrap_or(false);

            let first_ok = sidecar_pixel_in_carrier_regions(
                x,
                y,
                width,
                height,
                &geometry,
                first_off_groove,
                regions,
                has_dink,
            );
            let second_ok = sidecar_pixel_in_carrier_regions(
                x + 1,
                y,
                width,
                height,
                &geometry,
                second_off_groove,
                regions,
                has_dink,
            );

            if first_ok && second_ok {
                pairs.push((first, second));
                x += 2;
            } else {
                x += 1;
            }
        }
    }

    shuffle_pairs_mulberry32(&mut pairs, seed);
    Ok(pairs)
}

#[allow(dead_code, clippy::too_many_arguments)]
fn build_sidecar_carrier_pairs(
    width: usize,
    height: usize,
    b_value: f64,
    spiral_family: &record_core::SpiralFamily,
    record_profile: &str,
    cut_inner_radius: Option<i32>,
    carriers: &[SidecarCarrier],
    seed: u32,
    text_avoid: Option<&TextAvoidSpec>,
) -> Result<Vec<(usize, usize)>> {
    build_sidecar_carrier_region_pairs(
        width,
        height,
        b_value,
        spiral_family,
        record_profile,
        cut_inner_radius,
        SidecarCarrierRegions {
            label: carriers.contains(&SidecarCarrier::Label),
            intergroove: carriers.contains(&SidecarCarrier::Intergroove),
        },
        seed,
        text_avoid,
        false,
        record_descriptor::LEAD_OUT_GEOMETRY_REVISION,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
/// What a set of carriers holds on this pressing.
///
/// The estimate is taken off the carrier plan, which is the same plan the
/// writer fills, so a groove carrier reports the octets its pixels hold rather
/// than nothing. A pair-only estimate reported nothing for the groove
/// carriers, which is what a caller sizing an image to the record would then
/// have believed.
fn sidecar_capacity_entry_json(
    context: &RecordPngContext,
    scheme: &str,
    carriers: Vec<SidecarCarrier>,
    text_avoid: Option<&TextAvoidSpec>,
) -> Result<serde_json::Value> {
    let plan = build_sidecar_plan(
        context.width,
        context.height,
        &context.descriptor,
        context.descriptor_bytes,
        &carriers,
        SIDECAR_DEFAULT_SEED,
        text_avoid,
    )?;
    let usage = sidecar_plan_capacities(&plan, scheme, &context.rgba)?;
    let capacity_bytes: usize = usage.iter().map(|(_, capacity)| capacity).sum();
    let mut carrier_pixels = 0usize;
    let mut carrier_pairs = 0usize;
    for run in &plan {
        match run {
            SidecarRun::Groove { indices, .. } => carrier_pixels += indices.len(),
            SidecarRun::Steg { pairs, .. } => {
                carrier_pairs += pairs.len();
                carrier_pixels += pairs.len() * 2;
            }
        }
    }
    let capacity = SidecarCapacity {
        scheme: normalize_sidecar_scheme(Some(scheme))?,
        carriers: carriers
            .iter()
            .map(|carrier| sidecar_carrier_name(*carrier).to_string())
            .collect(),
        carrier_pixels,
        carrier_pairs,
        capacity_bits: capacity_bytes * 8,
        capacity_bytes,
        bits_per_pair: if carrier_pairs > 0 {
            (capacity_bytes * 8) as f64 / carrier_pairs as f64
        } else {
            0.0
        },
        two_bit_pairs: 0,
        by_carrier: usage
            .into_iter()
            .map(|(carrier, bytes)| (sidecar_carrier_name(carrier).to_string(), bytes))
            .collect(),
    };
    serde_json::to_value(capacity).context("failed to serialize sidecar capacity")
}

fn sidecar_pointer_from_descriptor(
    descriptor: &record_descriptor::RecordDescriptor,
) -> Result<Option<SidecarHeaderPointer>> {
    descriptor
        .bsc_pointer
        .as_deref()
        .map(decode_sidecar_header_pointer)
        .transpose()
}

/// Appends an interleaved systematic `GF(256)` Reed-Solomon parity tail of
/// `fec_parity_len` bytes to `wvs1` for PNG carrier painting.
pub fn encode_sidecar_carrier_wire_bytes(wvs1: &[u8], fec_parity_len: usize) -> Result<Vec<u8>> {
    if fec_parity_len == 0 {
        return Ok(wvs1.to_vec());
    }
    if fec_parity_len > MAX_SIDECAR_FEC_PARITY_BYTES || fec_parity_len % 2 != 0 {
        bail!(
            "sidecar FEC parity length {fec_parity_len} must be an even integer <= {MAX_SIDECAR_FEC_PARITY_BYTES}"
        );
    }
    let parity = record_core::fec::encode_interleaved_rs_parity(wvs1, fec_parity_len)?;
    let mut wire = Vec::with_capacity(wvs1.len() + fec_parity_len);
    wire.extend_from_slice(wvs1);
    wire.extend_from_slice(&parity);
    Ok(wire)
}

/// Validates and, if damaged and `fec_parity_len > 0`, self-heals `wire` using
/// interleaved `GF(256)` Reed-Solomon decoding before checking `expected_sha256`.
pub fn decode_and_heal_sidecar_carrier_wire_bytes(
    wire: &[u8],
    length: usize,
    fec_parity_len: usize,
    expected_sha256: Option<&[u8; 32]>,
) -> Result<Vec<u8>> {
    let expected_total = length
        .checked_add(fec_parity_len)
        .context("sidecar carrier wire length overflow")?;
    if wire.len() < expected_total {
        bail!(
            "sidecar carrier stream truncated: got {} bytes, expected {expected_total}",
            wire.len()
        );
    }
    let matches_expected = |candidate: &[u8]| -> bool {
        if let Some(expected) = expected_sha256 {
            let actual: [u8; 32] = Sha256::digest(candidate).into();
            if &actual != expected {
                return false;
            }
        }
        validate_sidecar_container(candidate).is_ok()
    };

    if matches_expected(&wire[..length]) {
        return Ok(wire[..length].to_vec());
    }
    if fec_parity_len > 0 {
        let mut repaired = wire[..expected_total].to_vec();
        let healed_ok = {
            let (data_part, parity_part) = repaired.split_at_mut(length);
            record_core::fec::repair_interleaved_rs_in_place(data_part, parity_part).is_ok()
        };
        if healed_ok && matches_expected(&repaired[..length]) {
            return Ok(repaired[..length].to_vec());
        }
    }
    if let Some(expected) = expected_sha256 {
        let actual: [u8; 32] = Sha256::digest(&wire[..length]).into();
        if &actual != expected {
            bail!("record sidecar SHA-256 does not match header pointer");
        }
    }
    validate_sidecar_container(&wire[..length])?;
    Ok(wire[..length].to_vec())
}

fn decode_record_png_sidecar_with_context(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<(Vec<u8>, SidecarDecodeResult)> {
    let context = decode_record_png_context(png_bytes, record_profile)?;
    let pointer = sidecar_pointer_from_descriptor(&context.descriptor)?;
    let scheme = pointer
        .as_ref()
        .map(|pointer| pointer.scheme.clone())
        .unwrap_or_else(|| SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2.to_string());
    let carriers = pointer
        .as_ref()
        .map(|pointer| pointer.carriers.clone())
        .unwrap_or_else(default_sidecar_carriers);
    let seed = pointer
        .as_ref()
        .map(|pointer| pointer.seed)
        .unwrap_or(SIDECAR_DEFAULT_SEED);
    let text_avoid = text_avoid_spec_from_descriptor(&context.descriptor);
    let plan = build_sidecar_plan(
        context.width,
        context.height,
        &context.descriptor,
        context.descriptor_bytes,
        &carriers,
        seed,
        text_avoid.as_ref(),
    )?;
    let capacity_bytes = sidecar_plan_capacity(&plan, &scheme, &context.rgba)?;
    let (length, fec_parity_len) = if let Some(pointer) = pointer.as_ref() {
        (pointer.length, pointer.fec_parity_len)
    } else {
        let prefix = read_sidecar_bytes_from_plan(
            &context.rgba,
            context.width,
            context.height,
            &plan,
            &scheme,
            12,
        )?;
        if prefix.len() < 12 || &prefix[..4] != SIDECAR_MAGIC {
            bail!("record does not contain a typed sidecar stream");
        }
        (
            u32::from_be_bytes(prefix[8..12].try_into().expect("slice length")) as usize,
            0usize,
        )
    };

    let carrier_wire_len = length
        .checked_add(fec_parity_len)
        .context("sidecar carrier length overflow")?;
    if carrier_wire_len > capacity_bytes {
        bail!(
            "sidecar stream length {} (+ {} parity) exceeds carrier capacity {}",
            length,
            fec_parity_len,
            capacity_bytes
        );
    }

    let raw_wire = read_sidecar_bytes_from_plan(
        &context.rgba,
        context.width,
        context.height,
        &plan,
        &scheme,
        carrier_wire_len,
    )?;
    let expected_sha = pointer.as_ref().map(|p| &p.sha256_bytes);
    let wvs1 = decode_and_heal_sidecar_carrier_wire_bytes(
        &raw_wire,
        length,
        fec_parity_len,
        expected_sha,
    )?;
    let mut result = describe_sidecar_from_plan_with_fec(
        &wvs1,
        fec_parity_len,
        &scheme,
        &plan,
        &context.rgba,
    )?;
    result.fec_parity_byte_length = fec_parity_len;

    Ok((wvs1, result))
}

fn decode_base64url_field(value: &str, field: &str) -> Result<Vec<u8>> {
    general_purpose::URL_SAFE_NO_PAD
        .decode(value.trim())
        .with_context(|| format!("invalid base64url in {field}"))
}

fn descriptor_input_with_rewrite_options(
    descriptor: &record_descriptor::RecordDescriptor,
    options: &RecordRewriteOptions,
    pointer: &SidecarHeaderPointer,
) -> Result<record_cut::descriptor::RecordDescriptorInput> {
    let signed_release_reference = match (
        options.header_release_commitment_sha256.as_deref(),
        options.header_signature_key_id.as_deref(),
        options.header_signature.as_deref(),
    ) {
        (Some(commitment), Some(key_id), Some(signature)) => {
            let commitment = decode_base64url_field(commitment, "headerReleaseCommitmentSha256")?;
            let commitment: [u8; 32] = commitment.try_into().map_err(|value: Vec<u8>| {
                anyhow::anyhow!(
                    "headerReleaseCommitmentSha256 must decode to 32 bytes, got {}",
                    value.len()
                )
            })?;
            let key_id = key_id.as_bytes().to_vec();
            if key_id.is_empty() {
                bail!("headerSignatureKeyId must not be empty");
            }
            let signature = decode_base64url_field(signature, "headerSignature")?;
            if signature.len() != 64 {
                bail!(
                    "headerSignature must decode to 64 bytes, got {}",
                    signature.len()
                );
            }

            Some(record_descriptor::SignedReleaseReference::ed25519(
                commitment,
                key_id,
                signature,
            ))
        }
        (None, None, None) => descriptor.signed_release_reference.clone(),
        _ => bail!(
            "headerReleaseCommitmentSha256, headerSignatureKeyId, and headerSignature must be supplied together"
        ),
    };

    let mut input = descriptor_input_from(descriptor);
    input.canonical_url = options
        .header_canonical_url
        .clone()
        .or_else(|| descriptor.canonical_url.clone());
    input.created_at = options.header_created_at.or(descriptor.created_at);
    input.signed_release_reference = signed_release_reference;
    input.bsc_pointer = Some(encode_sidecar_header_pointer(pointer)?);
    Ok(input)
}

fn descriptor_input_from(
    descriptor: &record_descriptor::RecordDescriptor,
) -> record_cut::descriptor::RecordDescriptorInput {
    descriptor_input_with_cache_encryption_option(descriptor, descriptor.cache_encryption.clone())
}

fn descriptor_input_with_cache_encryption(
    descriptor: &record_descriptor::RecordDescriptor,
    cache_encryption: record_descriptor::CacheEncryptionDescriptor,
) -> record_cut::descriptor::RecordDescriptorInput {
    descriptor_input_with_cache_encryption_option(descriptor, Some(cache_encryption))
}

fn descriptor_input_with_cache_encryption_option(
    descriptor: &record_descriptor::RecordDescriptor,
    cache_encryption: Option<record_descriptor::CacheEncryptionDescriptor>,
) -> record_cut::descriptor::RecordDescriptorInput {
    let silent_b = if descriptor.silent_pitch_q16 > 0 {
        record_core::q16_spiral::pitch_per_turn_q16_to_b_value(descriptor.silent_pitch_q16)
    } else {
        f64::from_bits(descriptor.silent_groove_b_value_bits)
    };
    record_cut::descriptor::RecordDescriptorInput {
        spiral_clockwise: descriptor.spiral_clockwise,
        cut_inner_radius: descriptor.cut_inner_radius,
        lead_out_geometry_revision: Some(descriptor.lead_out_geometry_revision),
        run_out_tone: descriptor.run_out_tone,
        silent_groove_b_value: silent_b,
        record_profile: descriptor.record_profile.clone(),
        stream_byte_length: descriptor.stream_byte_length,
        payload_encoding: Some(descriptor.payload_encoding.clone()),
        title: descriptor.title.clone(),
        artist: descriptor.artist.clone(),
        release_id: descriptor
            .release_id
            .map(record_descriptor::release_id_to_text),
        catalog_number: descriptor.catalog_number.clone(),
        label: descriptor.label.clone(),
        artwork_credit: descriptor.artwork_credit.clone(),
        canonical_url: descriptor.canonical_url.clone(),
        license: descriptor.license.clone(),
        created_at: descriptor.created_at,
        copyright_year: descriptor.copyright_year,
        copyright_holder: descriptor.copyright_holder.clone(),
        signed_release_reference: descriptor.signed_release_reference.clone(),
        bsc_pointer: descriptor.bsc_pointer.clone(),
        tone_field: descriptor.tone_field.clone(),
        seek_points: descriptor.seek_points.clone(),
        waveform_overview: descriptor.waveform_overview.clone(),
        encryption_params: descriptor.encryption_params.clone(),
        cache_encryption,
        chain_anchor: descriptor.chain_anchor.clone(),
        isrcs: descriptor.isrcs.clone(),
        upc: descriptor.upc.clone(),
        deferred_attestation: descriptor.deferred_attestation.clone(),
        additional_signatures: descriptor.additional_signatures.clone(),
        spiral_family: descriptor.spiral_family.clone(),
        silent_groove: descriptor.silent_groove.clone(),
        playback_speed: descriptor.playback_speed,
        playback_rpm_centi: descriptor.playback_rpm_centi,
        side_topology: descriptor.side_topology.clone(),
        centre_hole: descriptor.centre_hole,
        matrix_number: descriptor.matrix_number.clone(),
        composition_copyright: descriptor.composition_copyright.clone(),
        track_credits: descriptor.track_credits.clone(),
        press_isrcs: descriptor.press_isrcs.clone(),
        press_upc: descriptor.press_upc.clone(),
        release_date: descriptor.release_date.clone(),
        iswcs: descriptor.iswcs.clone(),
        content_advisory: descriptor.content_advisory,
        genre: descriptor.genre.clone(),
        language: descriptor.language.clone(),
        fec_parity_len: Some(descriptor.fec_parity_len),
    }
}

/// The octets a descriptor takes on a record, before any of it is painted.
///
/// A carrier plan starts its groove runs past these octets, and the sidecar
/// is painted before the descriptor is, so the length has to be known ahead of
/// the paint. The BSC1 pointer is a fixed 48 octets whatever it carries, so
/// this length does not move once the sidecar's own segment is in the input.
fn encoded_descriptor_bytes(
    width: usize,
    height: usize,
    record_profile: &str,
    main_b_value: f64,
    descriptor: &record_cut::descriptor::RecordDescriptorInput,
) -> Result<Vec<u8>> {
    let lead_in_indices =
        record_core::build_lead_in_spiral_indices(width, height, record_profile, None, None, None)?;
    let lead_in_capacity =
        record_descriptor::metadata_byte_capacity_for_pixel_count(lead_in_indices.len());
    let trailer_indices = record_core::build_run_out_spiral_indices_at(
        width,
        height,
        main_b_value,
        &descriptor.spiral_family,
        record_profile,
        match descriptor.cut_inner_radius {
            0 => None,
            radius => Some(i32::from(radius)),
        },
        descriptor.spiral_clockwise,
        descriptor
            .lead_out_geometry_revision
            .unwrap_or(record_descriptor::LEAD_OUT_GEOMETRY_REVISION),
    )?;
    let trailer_capacity =
        record_descriptor::metadata_byte_capacity_for_pixel_count(trailer_indices.len());
    record_cut::descriptor::encode_record_descriptor_stream(
        main_b_value,
        descriptor,
        lead_in_capacity + trailer_capacity,
    )
}

fn paint_descriptor_spiral(
    data: &mut [u8],
    width: usize,
    height: usize,
    record_profile: &str,
    main_b_value: f64,
    descriptor: &record_cut::descriptor::RecordDescriptorInput,
) -> Result<record_descriptor::RecordDescriptor> {
    // The same two bands the press writes, in the same order, so a descriptor
    // rewritten onto a record lands where its reader looks for it while
    // preserving each pixel's painted artwork tone and dither.
    let lead_in_indices =
        record_core::build_lead_in_spiral_indices(width, height, record_profile, None, None, None)?;
    let trailer_indices = record_core::build_run_out_spiral_indices_at(
        width,
        height,
        main_b_value,
        &descriptor.spiral_family,
        record_profile,
        match descriptor.cut_inner_radius {
            0 => None,
            radius => Some(i32::from(radius)),
        },
        descriptor.spiral_clockwise,
        descriptor
            .lead_out_geometry_revision
            .unwrap_or(record_descriptor::LEAD_OUT_GEOMETRY_REVISION),
    )?;
    let lead_in_capacity =
        record_descriptor::metadata_byte_capacity_for_pixel_count(lead_in_indices.len());
    let trailer_capacity =
        record_descriptor::metadata_byte_capacity_for_pixel_count(trailer_indices.len());
    let descriptor_bytes = record_cut::descriptor::encode_record_descriptor_stream(
        main_b_value,
        descriptor,
        lead_in_capacity + trailer_capacity,
    )?;
    let head = descriptor_bytes.len().min(lead_in_capacity);
    record_cut::descriptor::paint_metadata_bytes_in_place(
        data,
        &lead_in_indices,
        &descriptor_bytes[..head],
    );
    if head < descriptor_bytes.len() {
        record_cut::descriptor::paint_metadata_bytes_in_place(
            data,
            &trailer_indices,
            &descriptor_bytes[head..],
        );
    }

    record_descriptor::decode_record_descriptor_bytes(&descriptor_bytes)
}

pub fn estimate_record_png_sidecar_capacity_json(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<String> {
    let context = decode_record_png_context(png_bytes, record_profile)?;
    let scheme = SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2;
    let text_avoid = text_avoid_spec_from_descriptor(&context.descriptor);
    let text_avoid = text_avoid.as_ref();
    serde_json::to_string(&serde_json::json!({
        "scheme": scheme,
        "container": "WVS1",
        "recordProfile": context.record_profile,
        "bValue": context.descriptor.b_value(),
        "geometry": sidecar_descriptor_geometry(
            context.width,
            context.height,
            context.descriptor.b_value(),
            &context.descriptor.spiral_family,
            &context.record_profile,
            context.descriptor.resolved_centre_hole().has_dink_cutout(),
        )?,
        "carrierOrdering": {
            "pairOrder": "safe-luma-desc-horizontal-adjacent",
            "shuffle": "seeded-safe-score-tiebreak",
        },
        "bitPacking": {
            "bitsPerPair": 2,
            "bitOrder": "msb-first",
            "one": "first-luma-greater-than-second",
            "zero": "first-luma-less-than-or-equal-to-second",
            "extraBit": "abs(first-luma-second-luma)>=threshold on sufficiently safe pairs",
            "extraZero": format!("pair-diff-q8 < {SIDECAR_PAIR_MAGNITUDE_THRESHOLD_Q8}"),
            "extraOne": format!("pair-diff-q8 >= {SIDECAR_PAIR_MAGNITUDE_THRESHOLD_Q8}"),
        },
        "luma": {
            "model": "rec709-q8",
            "coefficientsQ8": [54, 183, 19],
        },
        "writer": {
            "pairDelta": SIDECAR_PAIR_SIGN_DELTA,
            "pairMagnitudeDelta": SIDECAR_PAIR_MAGNITUDE_DELTA,
            "preserveLocalPairAverage": true,
        },
        "safePairScoring": {
            "score": "min(abs(luma-first-background-mid), abs(luma-second-background-mid))",
            "sort": "descending",
            "tieBreak": "seeded-safe-score-tiebreak",
            "twoBitThreshold": SIDECAR_SAFE_V2_MIN_SCORE,
        },
        "label": sidecar_capacity_entry_json(
            &context,
            scheme,
            vec![SidecarCarrier::Label],
            text_avoid,
        )?,
        "intergroove": sidecar_capacity_entry_json(
            &context,
            scheme,
            vec![SidecarCarrier::Intergroove],
            text_avoid,
        )?,
        "combined": sidecar_capacity_entry_json(
            &context,
            scheme,
            SIDECAR_FILL_ORDER.to_vec(),
            text_avoid,
        )?,
    }))
    .context("failed to serialize record PNG sidecar capacity")
}

pub fn decode_record_png_sidecar_items_json(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<String> {
    let (bts1, _) = decode_record_png_sidecar_with_context(png_bytes, record_profile)?;
    let decoded = decode_sidecar_container_items(&bts1)?;
    serde_json::to_string(&decoded).context("failed to serialize decoded record sidecar items")
}

pub fn decode_record_png_sidecar_bytes(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<Vec<u8>> {
    decode_record_png_sidecar_with_context(png_bytes, record_profile).map(|(bytes, _)| bytes)
}

/// Everything a pressed record carries in its sidecar, read back in one pass.
///
/// The sidecar is decoded in pieces all over this crate — the pointer out of
/// BRD1, the BSC1 stream off the carrier pairs, the container's framing, the
/// items inside it, the attestation over them. Every one of those is a place
/// a record can be wrong, and until now nothing gathered them, so a caller
/// wanting to *check* a sidecar rather than use one had to reimplement the
/// walk. This is that walk, once: what was found, and what it cost to find.
#[derive(Debug, Clone)]
pub struct SidecarInspection {
    /// The 48-byte pointer BRD1 carries, when the record carries one. A
    /// record can hold a sidecar without one — the stream is then found by
    /// its magic — and that is the difference between a sidecar that is
    /// declared and one that is merely present.
    pub pointer: Option<SidecarHeaderPointer>,
    /// The raw BSC1 stream, exactly as it came off the carrier pairs.
    pub bytes: Vec<u8>,
    /// The carriers it was read from, and what they could have held.
    pub decode: SidecarDecodeResult,
    /// The items, decompressed and typed.
    pub decoded: SidecarDecodedItems,
    /// The attestation over those items, if the sidecar carries one.
    pub attestation: Option<SidecarAttestation>,
    /// Whether the digest of that attestation matches the items that the
    /// sidecar holds and the descriptor of this record. `None` when the sidecar
    /// carries no attestation.
    ///
    /// This field reports the structural half. The caller decides the trust of
    /// the key.
    pub attestation_covers: Option<bool>,
    /// Whether the pointer's SHA-256 matched the stream that was read. A
    /// record with no pointer has nothing to match, and reports `None`.
    pub pointer_digest_matches: Option<bool>,
}

impl SidecarInspection {
    /// The item stored under `name`, if the sidecar carries one.
    pub fn item(&self, name: &str) -> Option<&SidecarDecodedItem> {
        self.decoded.items.iter().find(|item| item.name == name)
    }

    /// Every item that is not one of the reserved, structural ones: the
    /// arbitrary data a presser chose to carry.
    pub fn arbitrary_items(&self) -> Vec<&SidecarDecodedItem> {
        self.decoded
            .items
            .iter()
            .filter(|item| {
                item.name != SIDECAR_ATTESTATION_ITEM_NAME
                    && item.name != DISPLAY_HEADER_NAME
                    && item.name != PACKAGE_METADATA_ITEM_NAME
                    && item.name != PACKAGE_COVER_ITEM_NAME
            })
            .collect()
    }
}

/// Read and check a record's whole sidecar.
///
/// `Ok(None)` means the record carries no sidecar at all, which is a valid
/// record and not a failure. `Err` means it carries one that does not hold
/// together — a truncated container, an item whose payload contradicts its
/// declared type, a stream whose digest is not the one the header promised.
pub fn inspect_record_png_sidecar(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<Option<SidecarInspection>> {
    let context = decode_record_png_context(png_bytes, record_profile)?;
    let pointer = sidecar_pointer_from_descriptor(&context.descriptor)?;

    // No pointer and no stream is a record without a sidecar. Told apart
    // from a broken one by asking first and only then reporting: a record
    // that never had a sidecar must not read as a record whose sidecar
    // failed.
    let (bytes, decode) = match decode_record_png_sidecar_with_context(png_bytes, record_profile) {
        Ok(found) => found,
        Err(error) => {
            if pointer.is_none() {
                return Ok(None);
            }
            return Err(error)
                .context("the record's WVR1 declares a sidecar that would not decode");
        }
    };

    let decoded = decode_sidecar_container_items(&bytes)
        .context("the record's sidecar container is invalid")?;

    let pointer_digest_matches = pointer.as_ref().map(|pointer| {
        let actual: [u8; 32] = Sha256::digest(&bytes).into();
        actual == pointer.sha256_bytes
    });

    let attestation = sidecar_attestation(&decoded.items)?;
    let attestation_covers = match attestation.as_ref() {
        Some(attestation) => {
            let commitment = record_descriptor::descriptor_commitment(&context.descriptor)?;
            Some(sidecar_attestation_covers(
                attestation,
                &commitment,
                &decoded.items,
            )?)
        }
        None => None,
    };

    Ok(Some(SidecarInspection {
        pointer,
        bytes,
        decode,
        decoded,
        attestation,
        attestation_covers,
        pointer_digest_matches,
    }))
}

pub fn rewrite_record_png(
    png_bytes: &[u8],
    render_options_json: &str,
    record_profile: Option<&str>,
) -> Result<(Vec<u8>, SidecarRenderSummary)> {
    let render_options = if render_options_json.trim().is_empty() {
        RecordRewriteOptions::default()
    } else {
        serde_json::from_str::<RecordRewriteOptions>(render_options_json)
            .with_context(|| format!("Could not parse render options: {render_options_json}"))?
    };
    let mut context = decode_record_png_context(png_bytes, record_profile)?;
    let sidecar = prepare_sidecar_render(render_options.sidecar.as_ref())?
        .context("record sidecar embedding requires sidecar render options")?;
    let text_avoid = text_avoid_spec_from_descriptor(&context.descriptor);

    if sidecar.carriers.contains(&SidecarCarrier::Label) {
        if let Some(tuning) = sidecar.label_tuning.as_ref() {
            let pixels = label_sidecar_pixels(
                context.width,
                context.height,
                &context.record_profile,
                context.descriptor.b_value(),
                &context.descriptor.spiral_family,
                sidecar_cut_inner_radius(&context.descriptor),
                text_avoid.as_ref(),
                context.descriptor.spiral_clockwise,
                context.descriptor.lead_out_geometry_revision,
                context.descriptor.resolved_centre_hole().has_dink_cutout(),
            )?;
            tune_sidecar_pixels(&mut context.rgba, &pixels, tuning);
        }
    }

    // The 48-byte WVS1 pointer has fixed length regardless of `fec_parity_len`,
    // so we settle `descriptor_byte_length` and `plan` first, then size the
    // trailing RS parity tail to fit the available carrier slack.
    let provisional_pointer = sidecar_header_pointer_from_prepared(&sidecar);
    let provisional_descriptor_input = descriptor_input_with_rewrite_options(
        &context.descriptor,
        &render_options,
        &provisional_pointer,
    )?;
    let descriptor_byte_length = encoded_descriptor_bytes(
        context.width,
        context.height,
        &context.record_profile,
        context.descriptor.b_value(),
        &provisional_descriptor_input,
    )?
    .len();

    let plan = build_sidecar_plan(
        context.width,
        context.height,
        &context.descriptor,
        descriptor_byte_length,
        &sidecar.carriers,
        sidecar.seed,
        text_avoid.as_ref(),
    )?;
    let capacity_bytes = sidecar_plan_capacity(&plan, &sidecar.scheme, &context.rgba)?;
    if sidecar.bytes.len() > capacity_bytes {
        bail!(
            "sidecar stream is {} bytes but the selected carriers fit {} bytes",
            sidecar.bytes.len(),
            capacity_bytes
        );
    }
    let fec_parity_len = match sidecar.fec_parity_len {
        Some(explicit) => {
            if sidecar.bytes.len().saturating_add(explicit) > capacity_bytes {
                bail!(
                    "sidecar stream ({} bytes) + RS parity ({} bytes) exceeds carrier capacity {} bytes",
                    sidecar.bytes.len(),
                    explicit,
                    capacity_bytes
                );
            }
            explicit
        }
        None => {
            let slack = capacity_bytes - sidecar.bytes.len();
            let auto_even = (slack.min(DEFAULT_SIDECAR_FEC_PARITY_BYTES) / 2) * 2;
            auto_even
        }
    };
    let mut pointer = provisional_pointer;
    pointer.fec_parity_len = fec_parity_len;
    let descriptor_input =
        descriptor_input_with_rewrite_options(&context.descriptor, &render_options, &pointer)?;
    let carrier_wire_bytes = encode_sidecar_carrier_wire_bytes(&sidecar.bytes, fec_parity_len)?;

    // What the stream (+ parity) took of each run, for the summary reported.
    let spans = sidecar_plan_capacities(&plan, &sidecar.scheme, &context.rgba)?;
    let mut carrier_pixels = 0usize;
    let mut carrier_pairs = 0usize;
    let mut used_pairs = 0usize;
    let mut remaining = carrier_wire_bytes.len();
    for (run, (_, capacity)) in plan.iter().zip(spans) {
        let take = capacity.min(remaining);
        remaining -= take;
        match run {
            SidecarRun::Groove { indices, .. } => carrier_pixels += indices.len(),
            SidecarRun::Steg { pairs, .. } => {
                carrier_pairs += pairs.len();
                carrier_pixels += pairs.len() * 2;
                if capacity > 0 {
                    used_pairs += pairs.len() * take / capacity;
                }
            }
        }
    }

    paint_sidecar_bytes_into_plan(
        &mut context.rgba,
        context.width,
        context.height,
        &plan,
        &sidecar.scheme,
        &carrier_wire_bytes,
    )?;
    let summary = SidecarRenderSummary {
        container: "WVS1".to_string(),
        scheme: sidecar.scheme.clone(),
        carriers: sidecar
            .carriers
            .iter()
            .map(|carrier| sidecar_carrier_name(*carrier).to_string())
            .collect(),
        seed: sidecar.seed,
        wvs1_bytes: sidecar.bytes.len(),
        fec_parity_bytes: fec_parity_len,
        sha256: sidecar.sha256.clone(),
        capacity_bytes,
        carrier_pixels,
        carrier_pairs,
        used_pairs,
        unused_pairs: carrier_pairs.saturating_sub(used_pairs),
    };

    paint_descriptor_spiral(
        &mut context.rgba,
        context.width,
        context.height,
        &context.record_profile,
        context.descriptor.b_value(),
        &descriptor_input,
    )?;
    let rewritten = write_rgba_png(context.width, context.height, &context.rgba)?;
    Ok((rewritten, summary))
}

/// The release commitment of a record that already exists.
///
/// Everything the commitment is taken over is recoverable from the pressed
/// PNG: the descriptor's own identity, the BRS1 bytes, and each revolution's
/// ECDC entry. So a record cut without a signature is not a record that can
/// never have one — this is the digest to hand to whoever holds the key.
///
/// The descriptor identity deliberately excludes the signature segments, so
/// the digest computed here is the same digest before and after the
/// signature is written back in.
pub fn record_release_commitment(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<[u8; 32]> {
    let _ = record_profile;
    let decoded = record_decode::decode_record_png(png_bytes)?;
    let descriptor = &decoded.descriptor;
    let release_id = descriptor
        .release_id
        .context("a release cannot be committed to without a release ID")?;
    let stream = record_core::parse_record_stream(&decoded.chunk_stream.bytes)?;
    let entries = record_core::validate_payload_entries_metadata(&stream.metadata, None)?;
    let payload = stream
        .chunks
        .iter()
        .flat_map(|chunk| chunk.payload.iter().copied())
        .collect::<Vec<_>>();

    let mut revolutions = Vec::new();
    for entry in &entries {
        let descriptor_for_entry =
            &stream.metadata.payload_descriptors[entry.payload_descriptor_index as usize];
        if descriptor_for_entry
            .container
            .eq_ignore_ascii_case(record_core::PAYLOAD_CONTAINER_GAP)
        {
            continue;
        }
        let end = entry
            .byte_offset
            .checked_add(entry.byte_length)
            .context("payload entry range overflow")?;
        if end > payload.len() {
            bail!("payload entry {} runs past the stream", entry.index);
        }
        revolutions.push(record_core::commitment::revolution_commitment(
            release_id,
            u32::try_from(entry.index).context("revolution index exceeds u32")?,
            sha256_digest_bytes(&payload[entry.byte_offset..end]),
        ));
    }

    Ok(record_core::commitment::release_commitment_v2(
        release_id,
        record_descriptor::record_profile_code(&descriptor.record_profile)?,
        record_descriptor::payload_encoding_code(&descriptor.payload_encoding)?,
        sha256_digest_bytes(&decoded.chunk_stream.bytes),
        record_descriptor::descriptor_commitment(descriptor)?,
        &revolutions,
    ))
}

pub fn patch_record_png_signature(
    png_bytes: &[u8],
    key_id: &[u8],
    signature: &[u8],
    record_profile: Option<&str>,
) -> Result<Vec<u8>> {
    let commitment = record_release_commitment(png_bytes, record_profile)?;
    let reference = record_descriptor::SignedReleaseReference::ed25519(
        commitment,
        key_id.to_vec(),
        signature.to_vec(),
    );
    reference.validate()?;

    let mut context = decode_record_png_context(png_bytes, record_profile)?;
    let mut descriptor = descriptor_input_from(&context.descriptor);
    // A second signer joins the list; the first takes the primary segment.
    if context.descriptor.signed_release_reference.is_some() {
        descriptor.additional_signatures.push(reference);
    } else {
        descriptor.signed_release_reference = Some(reference);
    }
    paint_descriptor_spiral(
        &mut context.rgba,
        context.width,
        context.height,
        &context.record_profile,
        context.descriptor.b_value(),
        &descriptor,
    )?;
    write_rgba_png(context.width, context.height, &context.rgba)
}

/// Adds or replaces the cache-encryption descriptor without decoding or
/// re-encoding the record payload. Only the redundant descriptor spirals are
/// repainted; artwork, audio carriers, and sidecar carriers remain unchanged.
pub fn patch_record_png_cache_encryption_secret(
    png_bytes: &[u8],
    secret_base64url: &str,
    record_profile: Option<&str>,
) -> Result<Vec<u8>> {
    let mut context = decode_record_png_context(png_bytes, record_profile)?;
    let cache_encryption =
        record_descriptor::CacheEncryptionDescriptor::from_secret_base64url(secret_base64url)?;
    let descriptor = descriptor_input_with_cache_encryption(&context.descriptor, cache_encryption);
    paint_descriptor_spiral(
        &mut context.rgba,
        context.width,
        context.height,
        &context.record_profile,
        context.descriptor.b_value(),
        &descriptor,
    )?;
    write_rgba_png(context.width, context.height, &context.rgba)
}

pub fn normalize_sidecar_scheme(raw: Option<&str>) -> Result<String> {
    let Some(raw) = raw else {
        return Ok(SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2.to_string());
    };
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2 => Ok(normalized),
        _ => bail!("unsupported sidecar carrier scheme {raw}"),
    }
}

pub fn sidecar_pointer_scheme_id(scheme: &str) -> Result<u8> {
    match normalize_sidecar_scheme(Some(scheme))?.as_str() {
        SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2 => Ok(SIDECAR_POINTER_SCHEME_PAIRSIGN_SAFE_LUMA_V2),
        _ => unreachable!("scheme normalized"),
    }
}

pub fn sidecar_pointer_scheme_name(scheme_id: u8) -> Result<String> {
    match scheme_id {
        SIDECAR_POINTER_SCHEME_PAIRSIGN_SAFE_LUMA_V2 => {
            Ok(SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2.to_string())
        }
        _ => bail!("unsupported sidecar pointer scheme id {scheme_id}"),
    }
}

pub fn sidecar_pointer_carrier_flags(carriers: &[SidecarCarrier]) -> u8 {
    let mut flags = 0u8;
    if carriers.contains(&SidecarCarrier::Label) {
        flags |= SIDECAR_POINTER_CARRIER_LABEL;
    }
    if carriers.contains(&SidecarCarrier::Intergroove) {
        flags |= SIDECAR_POINTER_CARRIER_INTERGROOVE;
    }
    if carriers.contains(&SidecarCarrier::LeadIn) {
        flags |= SIDECAR_POINTER_CARRIER_LEAD_IN;
    }
    if carriers.contains(&SidecarCarrier::SilentGroove) {
        flags |= SIDECAR_POINTER_CARRIER_SILENT_GROOVE;
    }
    if carriers.contains(&SidecarCarrier::Trailer) {
        flags |= SIDECAR_POINTER_CARRIER_TRAILER;
    }
    flags
}

pub fn sidecar_pointer_carriers(flags: u8) -> Result<Vec<SidecarCarrier>> {
    if flags
        & !(SIDECAR_POINTER_CARRIER_LABEL
            | SIDECAR_POINTER_CARRIER_INTERGROOVE
            | SIDECAR_POINTER_CARRIER_LEAD_IN
            | SIDECAR_POINTER_CARRIER_SILENT_GROOVE
            | SIDECAR_POINTER_CARRIER_TRAILER)
        != 0
    {
        bail!("sidecar pointer has unsupported carrier flags {flags:#04x}");
    }
    // Fill order, not flag order: the plan a reader builds must run the
    // carriers in the order the writer filled them.
    let mut carriers = Vec::new();
    for carrier in SIDECAR_FILL_ORDER {
        let bit = match carrier {
            SidecarCarrier::Label => SIDECAR_POINTER_CARRIER_LABEL,
            SidecarCarrier::Intergroove => SIDECAR_POINTER_CARRIER_INTERGROOVE,
            SidecarCarrier::LeadIn => SIDECAR_POINTER_CARRIER_LEAD_IN,
            SidecarCarrier::SilentGroove => SIDECAR_POINTER_CARRIER_SILENT_GROOVE,
            SidecarCarrier::Trailer => SIDECAR_POINTER_CARRIER_TRAILER,
        };
        if flags & bit != 0 {
            carriers.push(carrier);
        }
    }
    if carriers.is_empty() {
        bail!("sidecar pointer has no carriers");
    }
    Ok(carriers)
}

pub fn encode_sidecar_header_pointer(pointer: &SidecarHeaderPointer) -> Result<Vec<u8>> {
    let length = u32::try_from(pointer.length).context("sidecar length exceeds u32")?;
    if pointer.fec_parity_len > MAX_SIDECAR_FEC_PARITY_BYTES || pointer.fec_parity_len % 2 != 0 {
        bail!(
            "sidecar pointer FEC parity length {} must be an even integer <= {MAX_SIDECAR_FEC_PARITY_BYTES}",
            pointer.fec_parity_len
        );
    }
    let fec_units = (pointer.fec_parity_len / 2) as u8;
    let mut out = Vec::with_capacity(SIDECAR_POINTER_LENGTH);
    out.extend_from_slice(SIDECAR_MAGIC);
    out.push(SIDECAR_POINTER_VERSION);
    out.push(sidecar_pointer_scheme_id(&pointer.scheme)?);
    out.push(sidecar_pointer_carrier_flags(&pointer.carriers));
    out.push(fec_units);
    out.extend_from_slice(&pointer.seed.to_be_bytes());
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(&pointer.sha256_bytes);
    debug_assert_eq!(out.len(), SIDECAR_POINTER_LENGTH);
    Ok(out)
}

pub fn decode_sidecar_header_pointer(payload: &[u8]) -> Result<SidecarHeaderPointer> {
    if payload.len() != SIDECAR_POINTER_LENGTH {
        bail!("sidecar pointer has invalid length {}", payload.len());
    }
    if &payload[..4] != SIDECAR_MAGIC {
        bail!("sidecar pointer magic is unsupported");
    }
    let version = payload[4];
    if version != SIDECAR_POINTER_VERSION {
        bail!("unsupported sidecar pointer version {version}");
    }
    let scheme = sidecar_pointer_scheme_name(payload[5])?;
    let carriers = sidecar_pointer_carriers(payload[6])?;
    let fec_parity_len = usize::from(payload[7]) * 2;
    let seed = u32::from_be_bytes(payload[8..12].try_into().expect("slice length"));
    if seed == 0 {
        bail!("sidecar seed must be nonzero");
    }
    let length = u32::from_be_bytes(payload[12..16].try_into().expect("slice length")) as usize;
    if length == 0 {
        bail!("sidecar length must be nonzero");
    }
    let mut sha256_bytes = [0u8; 32];
    sha256_bytes.copy_from_slice(&payload[16..48]);
    let sha256 = general_purpose::URL_SAFE_NO_PAD.encode(sha256_bytes);
    Ok(SidecarHeaderPointer {
        scheme,
        carriers,
        seed,
        length,
        fec_parity_len,
        sha256,
        sha256_bytes,
    })
}

pub fn sidecar_header_pointer_json(pointer: &SidecarHeaderPointer) -> serde_json::Value {
    serde_json::json!({
        "v": SIDECAR_POINTER_VERSION,
        "c": "WVS1",
        "s": pointer.scheme.as_str(),
        "r": pointer.carriers.iter().map(|carrier| sidecar_carrier_name(*carrier)).collect::<Vec<_>>(),
        "n": pointer.seed,
        "l": pointer.length,
        "f": pointer.fec_parity_len,
        "h": pointer.sha256.as_str(),
    })
}

pub fn sidecar_header_pointer_from_prepared(sidecar: &PreparedSidecar) -> SidecarHeaderPointer {
    SidecarHeaderPointer {
        scheme: sidecar.scheme.clone(),
        carriers: sidecar.carriers.clone(),
        seed: sidecar.seed,
        length: sidecar.bytes.len(),
        fec_parity_len: sidecar.fec_parity_len.unwrap_or(0),
        sha256: sidecar.sha256.clone(),
        sha256_bytes: sidecar.sha256_bytes,
    }
}

pub fn prepare_sidecar_label_tuning(
    raw: Option<&SidecarLabelTuningOptions>,
) -> Option<PreparedSidecarLabelTuning> {
    let raw = raw?;
    if !raw.enabled.unwrap_or(true) {
        return None;
    }
    Some(PreparedSidecarLabelTuning {
        strength: raw.strength.unwrap_or(0.22).clamp(0.0, 1.0),
        target_luma: raw.target_luma.unwrap_or(128.0).clamp(0.0, 255.0),
        grain: raw.grain.unwrap_or(3).clamp(0, 31),
    })
}

pub fn prepare_sidecar_render(
    options: Option<&SidecarRenderOptions>,
) -> Result<Option<PreparedSidecar>> {
    let Some(options) = options else {
        return Ok(None);
    };
    let has_raw = options
        .wvs1_base64
        .as_deref()
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    let has_items = options
        .items
        .as_ref()
        .map(|items| !items.is_empty())
        .unwrap_or(false);
    if has_raw == has_items {
        bail!("sidecar requires exactly one of wvs1Base64 or non-empty items");
    }
    if let Some(parity) = options.fec_parity_bytes {
        if parity > MAX_SIDECAR_FEC_PARITY_BYTES || parity % 2 != 0 {
            bail!(
                "sidecar fecParityBytes {parity} must be an even integer <= {MAX_SIDECAR_FEC_PARITY_BYTES}"
            );
        }
    }
    let bytes = if has_raw {
        let raw = options.wvs1_base64.as_deref().expect("checked has_raw");
        let bytes = decode_base64_text(raw, "sidecar wvs1Base64")?;
        validate_sidecar_container(&bytes)?;
        bytes
    } else {
        build_sidecar_container_from_items(options.items.as_deref().expect("checked has_items"))?
    };
    let carriers = normalize_sidecar_carriers(options.carriers.as_deref())?;
    let scheme = normalize_sidecar_scheme(options.scheme.as_deref())?;
    let label_tuning = prepare_sidecar_label_tuning(options.label_tuning.as_ref());
    let seed = options.seed.unwrap_or(SIDECAR_DEFAULT_SEED);
    if seed == 0 {
        bail!("sidecar seed must be nonzero");
    }
    if scheme != SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2 {
        bail!("sidecar stream uses a fixed carrier scheme in this version");
    }
    let sha256_bytes = sha256_digest_bytes(&bytes);
    let sha256 = general_purpose::URL_SAFE_NO_PAD.encode(sha256_bytes);
    Ok(Some(PreparedSidecar {
        bytes,
        fec_parity_len: options.fec_parity_bytes,
        scheme,
        label_tuning,
        carriers,
        seed,
        sha256,
        sha256_bytes,
    }))
}

pub fn mulberry32_next(state: &mut u32) -> u32 {
    *state = state.wrapping_add(0x6d2b_79f5);
    let mut t = *state;
    t = (t ^ (t >> 15)).wrapping_mul(t | 1);
    t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
    t ^ (t >> 14)
}

pub fn shuffle_pairs_mulberry32(pairs: &mut [(usize, usize)], seed: u32) {
    let mut state = seed;
    for i in (1..pairs.len()).rev() {
        let j = (mulberry32_next(&mut state) as usize) % (i + 1);
        pairs.swap(i, j);
    }
}

#[inline]
pub fn sidecar_luma_rec709(data: &[u8], pixel_index: usize) -> f64 {
    bytes2rgb::pixel_luma_rec709_q8(data, pixel_index) as f64 / 256.0
}

pub fn metadata_dither(pixel_index: usize, sequence_index: usize, salt: usize) -> u8 {
    let mut value = pixel_index as u64;
    value ^= (sequence_index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    value ^= (salt as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^= value >> 31;
    (value & 0xff) as u8
}

fn sidecar_transparent_pair_fallback_base(first_pixel: usize, second_pixel: usize) -> i16 {
    128i16 + (metadata_dither(first_pixel, second_pixel, 181) % 31) as i16 - 15i16
}

pub fn sidecar_capacity_bytes_for_scheme(scheme: &str, carrier_pairs: usize) -> Result<usize> {
    match normalize_sidecar_scheme(Some(scheme))?.as_str() {
        SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2 => Ok(carrier_pairs / 4),
        _ => unreachable!("scheme normalized"),
    }
}

pub fn sidecar_pair_bit_width_for_scheme(
    scheme: &str,
    _rgba: &[u8],
    _first_pixel: usize,
    _second_pixel: usize,
) -> Result<usize> {
    match normalize_sidecar_scheme(Some(scheme))?.as_str() {
        SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2 => Ok(2),
        _ => unreachable!("scheme normalized"),
    }
}

pub fn sidecar_bit_capacity_for_pairs(
    scheme: &str,
    pairs: &[(usize, usize)],
    _rgba: &[u8],
) -> Result<usize> {
    let bits_per_pair = match normalize_sidecar_scheme(Some(scheme))?.as_str() {
        SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2 => 2usize,
        _ => unreachable!("scheme normalized"),
    };
    pairs
        .len()
        .checked_mul(bits_per_pair)
        .context("sidecar pair bit capacity overflow")
}

pub fn sidecar_capacity_for_pairs(
    scheme: &str,
    carriers: &[SidecarCarrier],
    pairs: &[(usize, usize)],
    rgba: &[u8],
) -> Result<SidecarCapacity> {
    let bit_capacity = sidecar_bit_capacity_for_pairs(scheme, pairs, rgba)?;
    let two_bit_pairs = pairs
        .iter()
        .filter_map(|&(first, second)| {
            sidecar_pair_bit_width_for_scheme(scheme, rgba, first, second).ok()
        })
        .filter(|width| *width == 2)
        .count();
    Ok(SidecarCapacity {
        scheme: normalize_sidecar_scheme(Some(scheme))?,
        carriers: carriers
            .iter()
            .map(|carrier| sidecar_carrier_name(*carrier).to_string())
            .collect(),
        carrier_pixels: pairs.len() * 2,
        carrier_pairs: pairs.len(),
        capacity_bits: bit_capacity,
        capacity_bytes: bit_capacity / 8,
        bits_per_pair: if pairs.is_empty() {
            0.0
        } else {
            bit_capacity as f64 / pairs.len() as f64
        },
        by_carrier: Vec::new(),
        two_bit_pairs,
    })
}

fn clamp_sidecar_byte(value: i16) -> u8 {
    value.clamp(0, 255) as u8
}

pub fn tune_sidecar_pixels(
    data: &mut [u8],
    pixel_indices: &[usize],
    tuning: &PreparedSidecarLabelTuning,
) {
    let target_base_q8 = (tuning.target_luma * 256.0).round() as i32;
    let strength_q16 = (tuning.strength * 65_536.0).round() as i64;
    for &pixel in pixel_indices {
        let offset = pixel * 4;
        if offset + 3 >= data.len() || data[offset + 3] == 0 {
            continue;
        }
        let grain = if tuning.grain > 0 {
            let span = (tuning.grain as u8).saturating_mul(2).saturating_add(1);
            (metadata_dither(pixel, pixel, 223) % span) as i32 - i32::from(tuning.grain)
        } else {
            0
        };
        let target_q8 = (target_base_q8 + grain * 256).clamp(0, 255 * 256);
        let luma_q8 = bytes2rgb::pixel_luma_rec709_q8(data, pixel) as i32;
        let diff_q8 = i64::from(target_q8 - luma_q8);
        let scaled_q24 = diff_q8 * strength_q16;
        let delta = if scaled_q24 >= 0 {
            ((scaled_q24 + (1 << 23)) >> 24) as i16
        } else {
            (-(((-scaled_q24) + (1 << 23)) >> 24)) as i16
        };
        for channel in 0..3 {
            data[offset + channel] = clamp_sidecar_byte(data[offset + channel] as i16 + delta);
        }
        data[offset + 3] = 255;
    }
}

fn sidecar_payload_bit(bytes: &[u8], bit_index: usize) -> u8 {
    let byte = bytes[bit_index / 8];
    let shift = 7 - (bit_index % 8);
    (byte >> shift) & 0x01
}

fn push_sidecar_decoded_bit(out: &mut [u8], bit_index: usize, bit: u8) {
    if bit != 0 {
        let byte_index = bit_index / 8;
        let shift = 7 - (bit_index % 8);
        out[byte_index] |= 1 << shift;
    }
}

fn paint_sidecar_pair_bit(
    data: &mut [u8],
    first_pixel: usize,
    second_pixel: usize,
    bit: u8,
    magnitude_bit: Option<u8>,
) {
    let first_offset = first_pixel * 4;
    let second_offset = second_pixel * 4;
    let delta = if magnitude_bit == Some(1) {
        SIDECAR_PAIR_MAGNITUDE_DELTA
    } else {
        SIDECAR_PAIR_SIGN_DELTA
    };
    let first_delta = if bit == 1 { delta } else { -delta };
    let second_delta = -first_delta;
    let transparent = data[first_offset + 3] == 0 || data[second_offset + 3] == 0;
    let fallback_base = sidecar_transparent_pair_fallback_base(first_pixel, second_pixel);
    for channel in 0..3 {
        let average = if transparent {
            fallback_base
        } else {
            (data[first_offset + channel] as i16 + data[second_offset + channel] as i16 + 1) / 2
        }
        .clamp(delta, 255 - delta);
        data[first_offset + channel] = clamp_sidecar_byte(average + first_delta);
        data[second_offset + channel] = clamp_sidecar_byte(average + second_delta);
    }
    if data[first_offset + 3] == 0 {
        data[first_offset + 3] = 255;
    }
    if data[second_offset + 3] == 0 {
        data[second_offset + 3] = 255;
    }
}

pub fn decode_pairsign_sidecar_bytes_from_pairs(
    rgba: &[u8],
    pairs: &[(usize, usize)],
    scheme: &str,
    byte_length: usize,
) -> Result<Vec<u8>> {
    let bit_capacity = sidecar_bit_capacity_for_pairs(scheme, pairs, rgba)?;
    if byte_length.saturating_mul(8) > bit_capacity {
        bail!(
            "sidecar descriptor length {} exceeds pair-sign carrier capacity {}",
            byte_length,
            bit_capacity / 8
        );
    }
    let target_bits = byte_length
        .checked_mul(8)
        .context("sidecar decode bit length overflow")?;
    let mut out = vec![0u8; byte_length];
    let mut bit_index = 0usize;
    for &(first, second) in pairs {
        if bit_index >= target_bits {
            break;
        }
        let first_luma_q8 = bytes2rgb::pixel_luma_rec709_q8(rgba, first);
        let second_luma_q8 = bytes2rgb::pixel_luma_rec709_q8(rgba, second);
        let sign_bit = if first_luma_q8 > second_luma_q8 {
            1u8
        } else {
            0u8
        };
        push_sidecar_decoded_bit(&mut out, bit_index, sign_bit);
        bit_index += 1;
        if bit_index < target_bits
            && sidecar_pair_bit_width_for_scheme(scheme, rgba, first, second)? == 2
        {
            let diff_q8 = first_luma_q8.abs_diff(second_luma_q8);
            let magnitude_bit = if diff_q8 >= SIDECAR_PAIR_MAGNITUDE_THRESHOLD_Q8 {
                1u8
            } else {
                0u8
            };
            push_sidecar_decoded_bit(&mut out, bit_index, magnitude_bit);
            bit_index += 1;
        }
    }
    if bit_index < target_bits {
        bail!("sidecar carrier did not provide enough bits to decode descriptor length");
    }
    Ok(out)
}

/// Paints `bytes` across `pairs` by pair-sign modulation.
///
/// The bit stream is the caller's. [`paint_sidecar_bytes_into_pairs`] paints a
/// whole sidecar this way, and a tiered plan paints the run that reaches the
/// intergroove or the label. Returns how many pairs the bytes took.
pub fn paint_bytes_into_pairs(
    data: &mut [u8],
    pairs: &[(usize, usize)],
    scheme: &str,
    bytes: &[u8],
) -> Result<usize> {
    let bit_capacity = sidecar_bit_capacity_for_pairs(scheme, pairs, data)?;
    let payload_bits = bytes
        .len()
        .checked_mul(8)
        .context("sidecar payload bit length overflow")?;
    if payload_bits > bit_capacity {
        bail!(
            "sidecar run is {} bytes but its pairs only fit {} bytes",
            bytes.len(),
            bit_capacity / 8
        );
    }

    let mut pair_index = 0usize;
    let mut bit_index = 0usize;
    while bit_index < payload_bits {
        let (first_pixel, second_pixel) = pairs[pair_index];
        let sign_bit = sidecar_payload_bit(bytes, bit_index);
        bit_index += 1;
        let pair_bit_width =
            sidecar_pair_bit_width_for_scheme(scheme, data, first_pixel, second_pixel)?;
        let magnitude_bit = if pair_bit_width == 2 {
            let bit = if bit_index < payload_bits {
                let bit = sidecar_payload_bit(bytes, bit_index);
                bit_index += 1;
                bit
            } else {
                0
            };
            Some(bit)
        } else {
            None
        };
        paint_sidecar_pair_bit(data, first_pixel, second_pixel, sign_bit, magnitude_bit);
        pair_index += 1;
    }
    Ok(pair_index)
}

pub fn paint_sidecar_bytes_into_pairs(
    data: &mut [u8],
    pairs: &[(usize, usize)],
    sidecar: &PreparedSidecar,
) -> Result<SidecarRenderSummary> {
    let carrier_pair_count = pairs.len();
    let bit_capacity = sidecar_bit_capacity_for_pairs(&sidecar.scheme, pairs, data)?;
    let capacity_bytes = bit_capacity / 8;
    if sidecar.bytes.len() > capacity_bytes {
        bail!(
            "sidecar stream is {} bytes but selected carriers only fit {} bytes",
            sidecar.bytes.len(),
            capacity_bytes
        );
    }
    let pair_index = paint_bytes_into_pairs(data, pairs, &sidecar.scheme, &sidecar.bytes)?;
    let carriers = sidecar
        .carriers
        .iter()
        .map(|carrier| sidecar_carrier_name(*carrier).to_string())
        .collect::<Vec<_>>();
    Ok(SidecarRenderSummary {
        container: "WVS1".to_string(),
        scheme: sidecar.scheme.clone(),
        carriers,
        seed: sidecar.seed,
        wvs1_bytes: sidecar.bytes.len(),
        fec_parity_bytes: 0,
        sha256: sidecar.sha256.clone(),
        carrier_pixels: carrier_pair_count * 2,
        carrier_pairs: carrier_pair_count,
        capacity_bytes,
        used_pairs: pair_index,
        unused_pairs: carrier_pair_count.saturating_sub(pair_index),
    })
}

/// The decode result of a sidecar already read off a carrier plan.
pub fn describe_sidecar_from_plan(
    wvs1: &[u8],
    scheme: &str,
    plan: &[SidecarRun],
    rgba: &[u8],
) -> Result<SidecarDecodeResult> {
    describe_sidecar_from_plan_with_fec(wvs1, 0, scheme, plan, rgba)
}

fn describe_sidecar_from_plan_with_fec(
    wvs1: &[u8],
    fec_parity_len: usize,
    scheme: &str,
    plan: &[SidecarRun],
    rgba: &[u8],
) -> Result<SidecarDecodeResult> {
    let validation = validate_sidecar_container(wvs1)?;
    let sha256 = sha256_base64url(wvs1);
    let capacities = sidecar_plan_capacities(plan, scheme, rgba)?;
    let capacity_bytes: usize = capacities.iter().map(|(_, capacity)| capacity).sum();
    let mut carrier_pairs = 0usize;
    let mut carrier_pixels = 0usize;
    let mut carriers = Vec::with_capacity(plan.len());
    let mut remaining = wvs1.len().saturating_add(fec_parity_len);
    for (run, (carrier, capacity)) in plan.iter().zip(capacities) {
        let used = capacity.min(remaining);
        remaining -= used;
        let (kind, units) = match run {
            SidecarRun::Groove { indices, .. } => {
                carrier_pixels += indices.len();
                ("groove", indices.len())
            }
            SidecarRun::Steg { pairs, .. } => {
                carrier_pairs += pairs.len();
                carrier_pixels += pairs.len() * 2;
                ("pairs", pairs.len())
            }
        };
        carriers.push(SidecarCarrierUsage {
            carrier: sidecar_carrier_name(carrier).to_string(),
            kind: kind.to_string(),
            units,
            capacity_bytes: capacity,
            used_bytes: used,
        });
    }
    Ok(SidecarDecodeResult {
        carriers,
        ok: true,
        descriptor: serde_json::json!({
            "container": "WVS1",
            "scheme": normalize_sidecar_scheme(Some(scheme))?,
            "length": wvs1.len(),
            "fecParityLength": fec_parity_len,
        }),
        validation,
        wvs1_byte_length: wvs1.len(),
        fec_parity_byte_length: fec_parity_len,
        sha256,
        carrier_pixels,
        carrier_pairs,
        capacity_bytes,
    })
}

pub fn decode_sidecar_from_pairs(
    rgba: &[u8],
    pairs: &[(usize, usize)],
    scheme: &str,
    byte_length: usize,
) -> Result<(Vec<u8>, SidecarDecodeResult)> {
    let wvs1 = decode_pairsign_sidecar_bytes_from_pairs(rgba, pairs, scheme, byte_length)?;
    let validation = validate_sidecar_container(&wvs1)?;
    let sha256 = sha256_base64url(&wvs1);
    let capacity = sidecar_capacity_bytes_for_scheme(scheme, pairs.len())?;
    let descriptor = serde_json::json!({
        "container": "WVS1",
        "scheme": normalize_sidecar_scheme(Some(scheme))?,
        "length": byte_length,
    });
    let result = SidecarDecodeResult {
        ok: true,
        descriptor,
        validation,
        wvs1_byte_length: wvs1.len(),
        fec_parity_byte_length: 0,
        sha256,
        carrier_pixels: pairs.len() * 2,
        carrier_pairs: pairs.len(),
        capacity_bytes: capacity,
        carriers: Vec::new(),
    };
    Ok((wvs1, result))
}

#[cfg(test)]
mod attestation_tests {
    use super::*;

    fn item(name: &str, data: &str) -> SidecarDecodedItem {
        SidecarDecodedItem {
            item_type: 1,
            item_type_name: "json".to_string(),
            codec: 0,
            codec_name: "raw".to_string(),
            flags: 0,
            raw_byte_length: None,
            stored_byte_length: data.len() as u32,
            stored_byte_offset: 0,
            decoded_byte_length: data.len(),
            name: name.to_string(),
            mime: "application/json".to_string(),
            stored_data_base64: data.to_string(),
            data_base64: data.to_string(),
            text: None,
            json: None,
        }
    }

    #[test]
    fn a_repaint_keeps_what_the_record_already_says() {
        let reference = record_descriptor::SignedReleaseReference::ed25519(
            [2; 32],
            b"yl.vin".to_vec(),
            vec![3; record_descriptor::SIGNED_RELEASE_REFERENCE_SIGNATURE_LENGTH],
        );
        let descriptor = record_descriptor::RecordDescriptor {
            run_out_tone: None,
            version: record_descriptor::RECORD_DESCRIPTOR_VERSION,
            checksum_protected: true,
            b_value_bits: 1.0f64.to_bits(),
            base_pitch_q16: 0,
            cut_inner_radius: 0,
            silent_groove_b_value_bits: 0,
            silent_pitch_q16: 0,
            fec_parity_len: 64,
            silent_groove: None,
            lead_out_geometry_revision: record_descriptor::LEAD_OUT_GEOMETRY_REVISION,
            spiral_clockwise: true,
            spiral_family: record_core::SpiralFamily::Archimedean,
            record_profile: record_descriptor::RECORD_PROFILE_SINGLE45.to_string(),
            stream_byte_length: 4096,
            payload_encoding: record_descriptor::PAYLOAD_ENCODING_RGB.to_string(),
            title: Some("Title".to_string()),
            artist: Some("Artist".to_string()),
            release_id: Some([1; record_descriptor::RELEASE_ID_LENGTH]),
            catalog_number: None,
            label: None,
            artwork_credit: None,
            canonical_url: None,
            license: Some("CC0-1.0".to_string()),
            created_at: None,
            copyright_year: None,
            copyright_holder: None,
            signed_release_reference: None,
            bsc_pointer: None,
            tone_field: None,
            seek_points: Vec::new(),
            waveform_overview: None,
            encryption_params: None,
            cache_encryption: None,
            chain_anchor: Some(vec![9; 8]),
            additional_signatures: Vec::new(),
            isrcs: vec![record_descriptor::TrackIsrc {
                track_index: 0,
                code: "GBABC2400001".to_string(),
            }],
            upc: Some("5060204800016".to_string()),
            deferred_attestation: Some(reference),
            playback_speed: Some(record_core::PlaybackSpeed::Rpm45),
            playback_rpm_centi: None,
            side_topology: None,
            centre_hole: None,
            matrix_number: None,
            composition_copyright: None,
            track_credits: Vec::new(),
            press_isrcs: Vec::new(),
            press_upc: None,
            release_date: None,
            iswcs: Vec::new(),
            content_advisory: None,
            genre: None,
            language: None,
        };

        let input = descriptor_input_from(&descriptor);
        assert_eq!(input.chain_anchor, descriptor.chain_anchor);
        assert_eq!(input.upc, descriptor.upc);
        assert_eq!(input.license, descriptor.license);
        assert_eq!(input.isrcs.len(), 1);
        assert_eq!(input.isrcs[0].code, "GBABC2400001");
        assert!(input.deferred_attestation.is_some());
        assert_eq!(input.title, descriptor.title);
    }

    #[test]
    fn the_attestation_covers_every_item_but_itself() {
        let record = [3u8; 32];
        let items = vec![item("press", "one"), item("photo", "two")];
        let commitment = sidecar_attestation_commitment(&record, &items);

        // Adding the attestation item does not change what it signs.
        let mut with_attestation = items.clone();
        with_attestation.push(item(SIDECAR_ATTESTATION_ITEM_NAME, "signature"));
        assert_eq!(
            commitment,
            sidecar_attestation_commitment(&record, &with_attestation),
            "an attestation cannot be part of what it attests"
        );
    }

    #[test]
    fn rewriting_an_item_breaks_the_attestation() {
        let record = [3u8; 32];
        let items = vec![item("press", "one")];
        let commitment = sidecar_attestation_commitment(&record, &items);
        let rewritten = vec![item("press", "one, edited")];
        assert_ne!(
            commitment,
            sidecar_attestation_commitment(&record, &rewritten),
            "editing a sidecar must invalidate the signature over it"
        );
    }

    #[test]
    fn an_attestation_does_not_travel_between_records() {
        let items = vec![item("press", "one")];
        assert_ne!(
            sidecar_attestation_commitment(&[3u8; 32], &items),
            sidecar_attestation_commitment(&[4u8; 32], &items),
            "the same sidecar on another record is another commitment"
        );
    }

    #[test]
    fn coverage_is_answered_without_asking_about_trust() {
        let record = [3u8; 32];
        let items = vec![item("press", "one")];
        let attestation = SidecarAttestation {
            version: SIDECAR_ATTESTATION_VERSION,
            commitment: general_purpose::URL_SAFE_NO_PAD
                .encode(sidecar_attestation_commitment(&record, &items)),
            key_id: "yl.vin".to_string(),
            signature: general_purpose::URL_SAFE_NO_PAD.encode([1u8; 64]),
        };
        attestation.validate().expect("a well formed attestation");
        assert!(sidecar_attestation_covers(&attestation, &record, &items).expect("checks"));

        let rewritten = vec![item("press", "edited")];
        assert!(!sidecar_attestation_covers(&attestation, &record, &rewritten).expect("checks"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_text_container_round_trips() {
        let json = r#"[{"type":"text","codec":"raw","name":"liner.txt","text":"hello"}]"#;
        let bsc1 = build_sidecar_container_from_items_json(json).unwrap();
        let validation = validate_sidecar_container(&bsc1).unwrap();
        assert_eq!(validation.item_count, 1);
        let decoded = decode_sidecar_container_items(&bsc1).unwrap();
        assert_eq!(decoded.items[0].text.as_deref(), Some("hello"));
        let item = &decoded.items[0];
        assert_eq!(
            &bsc1[item.stored_byte_offset
                ..item.stored_byte_offset + item.stored_byte_length as usize],
            b"hello"
        );
    }

    #[test]
    fn pointer_round_trips() {
        let options: SidecarRenderOptions = serde_json::from_str(
            r#"{"seed":324508639,"items":[{"type":"text","codec":"raw","text":"hello"}]}"#,
        )
        .unwrap();
        let sidecar = prepare_sidecar_render(Some(&options)).unwrap().unwrap();
        let pointer = sidecar_header_pointer_from_prepared(&sidecar);
        let encoded = encode_sidecar_header_pointer(&pointer).unwrap();
        let decoded = decode_sidecar_header_pointer(&encoded).unwrap();
        assert_eq!(decoded.seed, 324508639);
        assert_eq!(decoded.length, sidecar.bytes.len());
        assert_eq!(decoded.sha256, sidecar.sha256);
    }

    /// A pointer names a set of carriers, and a plan fills them in one order.
    /// The carriers therefore come back in fill order however they were
    /// written, so a reader walks the runs as the writer filled them.
    #[test]
    fn pointer_round_trips_carriers_in_fill_order() {
        let options: SidecarRenderOptions = serde_json::from_str(
            r#"{"carriers":["label","intergroove","leadIn"],"items":[{"type":"text","codec":"raw","text":"hello"}]}"#,
        )
        .unwrap();
        let sidecar = prepare_sidecar_render(Some(&options)).unwrap().unwrap();
        let pointer = sidecar_header_pointer_from_prepared(&sidecar);
        let encoded = encode_sidecar_header_pointer(&pointer).unwrap();
        let decoded = decode_sidecar_header_pointer(&encoded).unwrap();
        assert_eq!(
            decoded.carriers,
            vec![
                SidecarCarrier::LeadIn,
                SidecarCarrier::Intergroove,
                SidecarCarrier::Label,
            ],
            "written label, intergroove, leadIn; read back in fill order"
        );
    }

    #[test]
    fn package_display_header_builder_owns_layout_and_checksums() {
        let json = r##"{
            "coverShown": true,
            "coverEffects": true,
            "coverRgbGrain": true,
            "innerSleeveShown": true,
            "coverEmbedded": true,
            "designLabel": "Design Ω",
            "designClassName": "posterized",
            "posterize": 18,
            "saturation": 0.72,
            "contrast": 0.64,
            "rgbGrainOpacity": 0.86,
            "rgbGrainBlendIndex": 3,
            "crop": { "x": 0.5, "y": 0.25, "zoom": 1.25 },
            "quantizer": null,
            "inner": null,
            "sleeveToneColor": "#abc",
            "sleeveSparkleOpacity": 0.5
        }"##;
        let bytes = build_package_display_header_bytes_from_json(json).unwrap();
        assert_eq!(bytes.len(), DISPLAY_HEADER_LENGTH);
        assert_eq!(&bytes[0..4], DISPLAY_HEADER_MAGIC);
        assert_eq!(bytes[4], DISPLAY_HEADER_VERSION);
        assert_eq!(bytes[5], 0x1f);
        assert_eq!(bytes[6], 1); // posterized
        assert_eq!(bytes[7], 18);
        assert_eq!(bytes[8], 3);
        assert_eq!(bytes[9], 255);
        assert_eq!(read_u16be(&bytes, 10, "saturation").unwrap(), 720);
        assert_eq!(read_u16be(&bytes, 12, "contrast").unwrap(), 640);
        assert_eq!(read_u16be(&bytes, 14, "grain").unwrap(), 860);
        assert_eq!(read_u16be(&bytes, 16, "crop x").unwrap(), 32768);
        assert_eq!(read_u16be(&bytes, 18, "crop y").unwrap(), 16384);
        assert_eq!(read_u16be(&bytes, 20, "crop zoom").unwrap(), 1250);
        assert_eq!(read_u16be(&bytes, 22, "inner").unwrap(), 0);
        assert_eq!(bytes[24], 128);
        assert_eq!(&bytes[25..28], &[0xAA, 0xBB, 0xCC]);

        let header_crc = read_u32be(&bytes, 28, "header CRC").unwrap();
        assert_eq!(header_crc, record_core::crc32_ieee(&bytes[0..28]));

        let decoded = decode_package_display_header_bytes(&bytes).unwrap();
        assert!(decoded.cover_shown);
        assert_eq!(decoded.design_preset_name, "posterized");
        assert_eq!(decoded.posterize_levels, 18);
        assert_eq!(decoded.quantizer, None);
        assert_eq!(decoded.inner_px, None);
        assert_eq!(decoded.sleeve_tone_rgb, [0xAA, 0xBB, 0xCC]);

        let mut corrupted = bytes.clone();
        corrupted[10] ^= 1;
        assert!(decode_package_display_header_bytes(&corrupted).is_err());

        let item: serde_json::Value =
            serde_json::from_str(&build_package_display_header_item_json(json).unwrap()).unwrap();
        assert_eq!(item["type"], "opaque");
        assert_eq!(item["codec"], "raw");
        assert_eq!(item["name"], DISPLAY_HEADER_NAME);
        assert_eq!(item["mime"], DISPLAY_HEADER_MIME);
        assert_eq!(item["rawByteLength"], DISPLAY_HEADER_LENGTH);
        let item_bytes = general_purpose::STANDARD
            .decode(item["dataBase64"].as_str().unwrap())
            .unwrap();
        assert_eq!(item_bytes, bytes);
    }

    #[test]
    fn package_metadata_item_builder_owns_cover_and_credit_metadata() {
        let json = r#"{
            "photos": [
                {
                    "id": "insert-1",
                    "name": "Insert One.jpg",
                    "status": "ready",
                    "hasAvif": true,
                    "credit": "  Alice   B.  "
                },
                {
                    "id": "insert-2",
                    "name": "Insert Two.png",
                    "status": "ready",
                    "hasAvif": true,
                    "credit": ""
                },
                {
                    "id": "insert-3",
                    "name": "Draft.png",
                    "status": "queued",
                    "hasAvif": false,
                    "credit": "Skipped"
                }
            ],
            "cover": {
                "hasFile": true,
                "hasPreview": true,
                "sourcePhotoId": "insert-1",
                "sourceWidth": 1200,
                "sourceHeight": 800,
                "inner": 576,
                "crop": { "x": 0.25, "y": 0.5, "zoom": 2 },
                "embedded": false,
                "shown": true,
                "designLabel": "Poster",
                "effectsEnabled": true,
                "name": "cover.png"
            }
        }"#;
        let items = build_package_metadata_items_json_from_input(
            &serde_json::from_str::<PackageMetadataInput>(json).unwrap(),
        );
        let item = items.as_array().unwrap().first().unwrap();
        assert_eq!(item["type"], "json");
        assert_eq!(item["codec"], "raw");
        assert_eq!(item["name"], PACKAGE_METADATA_ITEM_NAME);
        assert_eq!(item["mime"], PACKAGE_METADATA_MIME);

        let metadata = &item["json"];
        assert_eq!(metadata["kind"], "wavey.packageMetadata");
        assert_eq!(metadata["version"], 1);
        assert_eq!(metadata["photoCredits"].as_array().unwrap().len(), 1);
        assert_eq!(metadata["photoCredits"][0]["position"], 1);
        assert_eq!(metadata["photoCredits"][0]["sourceName"], "Insert One.jpg");
        assert_eq!(metadata["photoCredits"][0]["itemName"], "Insert One.avif");
        assert_eq!(metadata["photoCredits"][0]["credit"], "Alice B.");

        assert_eq!(metadata["cover"]["role"], "cover");
        assert_eq!(metadata["cover"]["source"]["type"], "photoInsert");
        assert_eq!(metadata["cover"]["source"]["position"], 1);
        assert_eq!(metadata["cover"]["source"]["itemName"], "Insert One.avif");
        assert_eq!(metadata["cover"]["display"]["shown"], true);
        assert_eq!(metadata["cover"]["display"]["design"], "Poster");
        assert_eq!(metadata["cover"]["display"]["effectsEnabled"], true);
        assert_eq!(metadata["cover"]["crop"]["normalized"]["x"], 0.25);
        assert_eq!(metadata["cover"]["crop"]["normalized"]["y"], 0.5);
        assert_eq!(metadata["cover"]["crop"]["normalized"]["zoom"], 2.0);
        assert_eq!(metadata["cover"]["crop"]["source"]["width"], 1200);
        assert_eq!(metadata["cover"]["crop"]["source"]["height"], 800);
        assert_eq!(metadata["cover"]["crop"]["rectangle"]["x"], 200);
        assert_eq!(metadata["cover"]["crop"]["rectangle"]["y"], 200);
        assert_eq!(metadata["cover"]["crop"]["rectangle"]["width"], 400);
        assert_eq!(metadata["cover"]["crop"]["rectangle"]["height"], 400);
        assert_eq!(metadata["cover"]["crop"]["output"]["width"], 576);
        assert_eq!(metadata["cover"]["crop"]["output"]["height"], 576);
    }

    #[test]
    fn package_metadata_item_builder_omits_empty_metadata() {
        let items = build_package_metadata_items_json(r#"{"photos":[]}"#).unwrap();
        assert_eq!(items, "[]");
    }

    #[test]
    fn package_image_item_builders_own_names_and_payload_shape() {
        let photo_item = build_package_photo_item_json(
            r#"{"name":" Insert One.final.png "}"#,
            &[0xde, 0xad, 0xbe, 0xef],
        )
        .unwrap();
        let photo: serde_json::Value = serde_json::from_str(&photo_item).unwrap();
        assert_eq!(photo["type"], "image");
        assert_eq!(photo["codec"], "avif");
        assert_eq!(photo["name"], "Insert One.final.avif");
        assert_eq!(photo["mime"], PACKAGE_PHOTO_MIME);
        assert_eq!(photo["dataBase64"], "3q2+7w==");

        let cover_item = build_package_cover_item_json(&[1, 2, 3]);
        let cover: serde_json::Value = serde_json::from_str(&cover_item).unwrap();
        assert_eq!(cover["type"], "image");
        assert_eq!(cover["codec"], "avif");
        assert_eq!(cover["name"], PACKAGE_COVER_ITEM_NAME);
        assert_eq!(cover["mime"], PACKAGE_PHOTO_MIME);
        assert_eq!(cover["dataBase64"], "AQID");
    }

    #[test]
    fn package_encode_cache_key_resolver_owns_normalization() {
        let key = resolve_package_image_encode_cache_key_json(
            r#"{
                "kind": "cover",
                "fileName": "cover.png",
                "fileSize": 12,
                "fileLastModified": "34",
                "quantizer": 47.4,
                "inner": 999,
                "crop": { "x": 1.5, "y": -1, "zoom": 9 },
                "colorMode": "sepia"
            }"#,
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&key).unwrap();
        assert_eq!(
            parsed["key"],
            "cover.png:12:34:cover:47:576:crop-1.0000-0.0000-6.0000:rgb"
        );
        assert_eq!(parsed["fileKey"], "cover.png:12:34");
        assert_eq!(parsed["cropKey"], "crop-1.0000-0.0000-6.0000");
        assert_eq!(parsed["quantizer"], 47);
        assert_eq!(parsed["inner"], 576);
        assert_eq!(parsed["crop"]["x"], 1.0);
        assert_eq!(parsed["crop"]["y"], 0.0);
        assert_eq!(parsed["crop"]["zoom"], 6.0);
        assert_eq!(parsed["colorMode"], "rgb");
        assert_eq!(parsed["monochrome"], false);

        let grayscale_key = resolve_package_image_encode_cache_key_json(
            r#"{
                "kind": "photo",
                "fileName": "insert.jpg",
                "colorMode": "grayscale"
            }"#,
        )
        .unwrap();
        let grayscale: serde_json::Value = serde_json::from_str(&grayscale_key).unwrap();
        assert_eq!(grayscale["colorMode"], "grayscale");
        assert_eq!(grayscale["monochrome"], true);
    }

    #[test]
    fn package_best_fit_cache_key_resolver_owns_cache_protocol() {
        let key = resolve_package_best_fit_cache_key_json(
            r#"{
                "kind": "photo",
                "fileName": "insert.jpg",
                "fileSize": 100,
                "fileLastModified": 200,
                "budgetBytes": "12.9",
                "inner": 128,
                "cropKey": "crop-0.2500-0.5000-2.0000",
                "colorMode": "grayscale"
            }"#,
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&key).unwrap();
        assert_eq!(
            parsed["key"],
            "photo:fit-v7-square-crop-qbest47-35-63:insert.jpg:100:200:12:128:crop-0.2500-0.5000-2.0000:grayscale"
        );
        assert_eq!(parsed["fileKey"], "insert.jpg:100:200");
        assert_eq!(parsed["budgetBytes"], 12);
        assert_eq!(parsed["inner"], 128);
        assert_eq!(parsed["cropKey"], "crop-0.2500-0.5000-2.0000");
        assert_eq!(parsed["colorMode"], "grayscale");
    }

    #[test]
    fn package_quantizer_search_planner_drives_floor_and_binary_search() {
        let plan = package_quantizer_search_plan(
            &serde_json::from_str::<PackageQuantizerSearchPlanInput>(
                r#"{"minQuantizer":0,"maxQuantizer":63,"startQuantizer":47,"trials":[]}"#,
            )
            .unwrap(),
        );
        assert_eq!(plan.next_quantizer, Some(47));
        assert_eq!(plan.note, "start");
        assert!(!plan.done);

        let plan = package_quantizer_search_plan(
            &serde_json::from_str::<PackageQuantizerSearchPlanInput>(
                r#"{
                    "minQuantizer":0,
                    "maxQuantizer":63,
                    "startQuantizer":47,
                    "trials":[{"quantizer":47,"fits":true}]
                }"#,
            )
            .unwrap(),
        );
        assert_eq!(plan.next_quantizer, Some(35));
        assert_eq!(plan.note, "floor");

        let plan = package_quantizer_search_plan(
            &serde_json::from_str::<PackageQuantizerSearchPlanInput>(
                r#"{
                    "minQuantizer":0,
                    "maxQuantizer":63,
                    "startQuantizer":47,
                    "trials":[
                        {"quantizer":47,"fits":true},
                        {"quantizer":35,"fits":false}
                    ]
                }"#,
            )
            .unwrap(),
        );
        assert_eq!(plan.next_quantizer, Some(41));
        assert_eq!(plan.note, "bisect");
        assert_eq!(plan.best_quantizer, Some(47));
    }

    #[test]
    fn package_quantizer_search_planner_drives_ceiling_and_refinement() {
        let plan = package_quantizer_search_plan(
            &serde_json::from_str::<PackageQuantizerSearchPlanInput>(
                r#"{
                    "minQuantizer":0,
                    "maxQuantizer":63,
                    "startQuantizer":47,
                    "trials":[{"quantizer":47,"fits":false}]
                }"#,
            )
            .unwrap(),
        );
        assert_eq!(plan.next_quantizer, Some(63));
        assert_eq!(plan.note, "ceiling");
        assert_eq!(plan.best_quantizer, None);

        let plan = package_quantizer_search_plan(
            &serde_json::from_str::<PackageQuantizerSearchPlanInput>(
                r#"{
                    "minQuantizer":0,
                    "maxQuantizer":63,
                    "startQuantizer":47,
                    "trials":[
                        {"quantizer":47,"fits":false},
                        {"quantizer":63,"fits":true}
                    ]
                }"#,
            )
            .unwrap(),
        );
        assert_eq!(plan.next_quantizer, Some(55));
        assert_eq!(plan.note, "bisect");

        let plan = package_quantizer_search_plan(
            &serde_json::from_str::<PackageQuantizerSearchPlanInput>(
                r#"{
                    "minQuantizer":0,
                    "maxQuantizer":63,
                    "startQuantizer":47,
                    "trials":[
                        {"quantizer":47,"fits":false},
                        {"quantizer":63,"fits":true},
                        {"quantizer":55,"fits":true},
                        {"quantizer":51,"fits":true},
                        {"quantizer":49,"fits":true},
                        {"quantizer":48,"fits":true}
                    ]
                }"#,
            )
            .unwrap(),
        );
        assert_eq!(plan.next_quantizer, Some(46));
        assert_eq!(plan.note, "refine");
        assert_eq!(plan.best_quantizer, Some(48));
    }

    #[test]
    fn package_fit_budget_owns_cover_and_photo_budget_policy() {
        let budget = package_fit_budget(
            &serde_json::from_str::<PackageFitBudgetInput>(
                r#"{"capacity":9000,"baseWvs1Bytes":3000,"photoCount":4}"#,
            )
            .unwrap(),
        );
        assert_eq!(budget.capacity, 9000);
        assert_eq!(budget.base_wvs1_bytes, 3000);
        assert_eq!(budget.available_bytes, 6000);
        assert_eq!(budget.cover_budget_bytes, 2000);
        assert_eq!(budget.remaining_bytes, 6000);
        assert_eq!(budget.photo_count, 4);
        assert_eq!(budget.per_photo_budget_bytes, 1500);

        let over_budget = package_fit_budget(
            &serde_json::from_str::<PackageFitBudgetInput>(
                r#"{"capacity":100,"baseBsc1Bytes":250,"photoCount":2}"#,
            )
            .unwrap(),
        );
        assert_eq!(over_budget.available_bytes, 0);
        assert_eq!(over_budget.cover_budget_bytes, 0);
        assert_eq!(over_budget.remaining_bytes, 0);
        assert_eq!(over_budget.per_photo_budget_bytes, 0);
    }

    #[test]
    fn package_sidecar_render_options_own_protocol_and_label_tuning() {
        let options = build_package_sidecar_render_options(
            &serde_json::from_str::<PackageSidecarRenderOptionsInput>(
                r#"{"seed":42,"capacityBytes":1000,"payloadBytes":600,"items":[{"type":"text"}]}"#,
            )
            .unwrap(),
        );
        assert_eq!(options["sidecar"]["seed"], 42);
        assert_eq!(
            options["sidecar"]["carriers"],
            serde_json::json!(["label", "intergroove"])
        );
        assert_eq!(options["sidecar"]["scheme"], "pairsign-safe-luma-v2");
        assert_eq!(options["sidecar"]["labelTuning"]["enabled"], true);
        assert_eq!(options["sidecar"]["labelTuning"]["targetLuma"], 128);
        assert_eq!(options["sidecar"]["labelTuning"]["strength"], 0.34);
        assert_eq!(options["sidecar"]["labelTuning"]["grain"], 4);
        assert_eq!(options["sidecar"]["items"][0]["type"], "text");
        assert!(options["sidecar"]["wvs1Base64"].is_null());

        let wvs1_options = build_package_sidecar_render_options(
            &serde_json::from_str::<PackageSidecarRenderOptionsInput>(
                r#"{"seed":7,"capacityBytes":0,"payloadBytes":1200,"wvs1Base64":"AAAA"}"#,
            )
            .unwrap(),
        );
        assert_eq!(wvs1_options["sidecar"]["labelTuning"]["strength"], 0.22);
        assert_eq!(wvs1_options["sidecar"]["labelTuning"]["grain"], 3);
        assert_eq!(wvs1_options["sidecar"]["wvs1Base64"], "AAAA");
        assert!(wvs1_options["sidecar"]["items"].is_null());
    }

    #[test]
    fn deflate_raw_and_first_class_item_types_round_trip() {
        let repeated = "Wavey Record Format 1.0 liner notes. ".repeat(24);
        let items_json = serde_json::json!([
            {
                "type": "text",
                "codec": "deflate-raw",
                "name": "liner.txt",
                "text": repeated,
            },
            {
                "type": "tapeCapsule",
                "codec": "raw",
                "name": "master.btd",
                "dataBase64": general_purpose::STANDARD.encode([0x42u8; 32]),
            },
            {
                "type": "pqSignatureTail",
                "codec": "raw",
                "name": "press-pq.sig",
                "dataBase64": general_purpose::STANDARD.encode([0x99u8; 48]),
            },
            {
                "type": "waveformSkwv",
                "codec": "raw",
                "name": "overview.skwv",
                "dataBase64": general_purpose::STANDARD.encode([0x11u8; 24]),
            }
        ])
        .to_string();

        let wvs1 = build_sidecar_container_from_items_json(&items_json).unwrap();
        assert_eq!(&wvs1[..4], b"WVS1");
        let decoded = decode_sidecar_container_items(&wvs1).unwrap();
        assert_eq!(decoded.items.len(), 4);
        assert_eq!(decoded.items[0].codec_name, "deflate-raw");
        assert!(
            (decoded.items[0].stored_byte_length as usize) < repeated.len() / 4,
            "DeflateRaw should compress repeated UTF-8 text tightly"
        );
        assert_eq!(decoded.items[0].text.as_deref(), Some(repeated.as_str()));
        assert_eq!(decoded.items[1].item_type, SIDECAR_TYPE_TAPE_CAPSULE);
        assert_eq!(decoded.items[2].item_type, SIDECAR_TYPE_PQ_SIGNATURE_TAIL);
        assert_eq!(decoded.items[3].item_type, SIDECAR_TYPE_WAVEFORM_SKWV);
    }

    #[test]
    fn optional_us45_dink_excludes_inner_label_pairs_while_uk_spindle_uses_full_label() {
        let uk_pairs = build_sidecar_carrier_region_pairs(
            576,
            576,
            0.5,
            &record_core::SpiralFamily::Archimedean,
            "single45",
            None,
            SidecarCarrierRegions {
                label: true,
                intergroove: false,
            },
            SIDECAR_DEFAULT_SEED,
            None,
            false,
            record_descriptor::LEAD_OUT_GEOMETRY_REVISION,
            false,
        )
        .unwrap();
        let dink_pairs = build_sidecar_carrier_region_pairs(
            576,
            576,
            0.5,
            &record_core::SpiralFamily::Archimedean,
            "single45",
            None,
            SidecarCarrierRegions {
                label: true,
                intergroove: false,
            },
            SIDECAR_DEFAULT_SEED,
            None,
            false,
            record_descriptor::LEAD_OUT_GEOMETRY_REVISION,
            true,
        )
        .unwrap();
        assert!(uk_pairs.len() > dink_pairs.len() + 4000);
        // Every pixel in `dink_pairs` must have r > 66 px (`dist_sq_q2 > 4 * 66^2`).
        let min_dink_sq_q2 = 4 * 66 * 66;
        for &(a, b) in &dink_pairs {
            for px in [a, b] {
                let x = px % 576;
                let y = px / 576;
                assert!(pixel_center_dist_sq_q2(x, y, 576, 576) > min_dink_sq_q2);
            }
        }
    }

    #[test]
    fn sidecar_reed_solomon_heals_burst_corrupted_carrier_bytes() {
        let wvs1 = build_sidecar_container_from_items_json(
            r#"[{"type":"text","codec":"deflate-raw","name":"notes.txt","text":"Sidecar RS parity test payload"}]"#,
        )
        .unwrap();
        let expected_sha = sha256_digest_bytes(&wvs1);
        let mut wire = encode_sidecar_carrier_wire_bytes(&wvs1, 32).unwrap();
        for b in &mut wire[0..14] {
            *b ^= 0xFF;
        }
        let healed =
            decode_and_heal_sidecar_carrier_wire_bytes(&wire, wvs1.len(), 32, Some(&expected_sha))
                .unwrap();
        assert_eq!(healed, wvs1);
    }

    #[test]
    fn pair_sign_round_trips_bytes() {
        let options: SidecarRenderOptions =
            serde_json::from_str(r#"{"items":[{"type":"text","codec":"raw","text":"hello"}]}"#)
                .unwrap();
        let sidecar = prepare_sidecar_render(Some(&options)).unwrap().unwrap();
        let mut rgba = vec![128u8; 512 * 4];
        for pixel in 0..512 {
            rgba[pixel * 4 + 3] = 255;
        }
        let pairs = (0..256)
            .map(|index| (index * 2, index * 2 + 1))
            .collect::<Vec<_>>();
        paint_sidecar_bytes_into_pairs(&mut rgba, &pairs, &sidecar).unwrap();
        let decoded = decode_pairsign_sidecar_bytes_from_pairs(
            &rgba,
            &pairs,
            SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2,
            sidecar.bytes.len(),
        )
        .unwrap();
        assert_eq!(decoded, sidecar.bytes);
    }
}
