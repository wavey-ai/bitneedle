// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Authoring facade converting [`RecordDescriptorInput`] into canonical `WVR1`
//! wire bytes with automatic interleaved `GF(256)` Reed-Solomon parity sizing.

use anyhow::{bail, Context, Result};
use record_core::q16_spiral::b_value_to_pitch_per_turn_q16;
use record_core::{PlaybackSpeed, SpiralFamily};
use record_descriptor::{
    encode_record_descriptor_with_fec, encode_signed_release_reference, normalize_isrc,
    normalize_iswc, normalize_language_tag, normalize_release_date, normalize_upc,
    payload_encoding_code, record_profile_code, release_id_to_bytes, CacheEncryptionDescriptor,
    CentreHoleKind, CompositionCopyright, ContentAdvisory, RecordDescriptor, SeekCheckpoint,
    SideTopology, SignedReleaseReference, SilentGrooveExtent, ToneFieldDescriptor, TrackCredit,
    TrackIsrc, TrackIswc, Wvr1EncryptionParams, DEFAULT_WVR1_FEC_PARITY_BYTES,
    LEAD_OUT_GEOMETRY_REVISION, PAYLOAD_ENCODING_RGB, RECORD_DESCRIPTOR_VERSION,
};

pub const RECORD_DESCRIPTOR_TEXT_LIMIT: usize = 256;
pub const RECORD_DESCRIPTOR_CREATOR_TEXT_LIMIT: usize = 1024;

#[derive(Debug, Clone, Default)]
pub struct RecordDescriptorInput {
    pub cut_inner_radius: u16,
    pub lead_out_geometry_revision: Option<u8>,
    pub silent_groove_b_value: f64,
    pub record_profile: String,
    pub stream_byte_length: usize,
    pub payload_encoding: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub release_id: Option<String>,
    pub catalog_number: Option<String>,
    pub label: Option<String>,
    pub artwork_credit: Option<String>,
    pub canonical_url: Option<String>,
    pub license: Option<String>,
    pub created_at: Option<u64>,
    pub copyright_year: Option<u16>,
    pub copyright_holder: Option<String>,
    pub signed_release_reference: Option<SignedReleaseReference>,
    pub bsc_pointer: Option<Vec<u8>>,
    pub tone_field: Option<ToneFieldDescriptor>,
    pub seek_points: Vec<SeekCheckpoint>,
    pub waveform_overview: Option<Vec<u8>>,
    pub encryption_params: Option<Wvr1EncryptionParams>,
    pub cache_encryption: Option<CacheEncryptionDescriptor>,
    pub chain_anchor: Option<Vec<u8>>,
    pub isrcs: Vec<TrackIsrc>,
    pub upc: Option<String>,
    pub deferred_attestation: Option<SignedReleaseReference>,
    pub additional_signatures: Vec<SignedReleaseReference>,
    pub silent_groove: Option<SilentGrooveExtent>,
    pub run_out_tone: Option<[u8; 3]>,
    pub spiral_family: SpiralFamily,
    pub spiral_clockwise: bool,
    pub playback_speed: Option<PlaybackSpeed>,
    pub playback_rpm_centi: Option<u16>,
    pub side_topology: Option<SideTopology>,
    pub centre_hole: Option<CentreHoleKind>,
    pub matrix_number: Option<String>,
    pub composition_copyright: Option<CompositionCopyright>,
    pub track_credits: Vec<TrackCredit>,
    pub press_isrcs: Vec<TrackIsrc>,
    pub press_upc: Option<String>,
    pub release_date: Option<String>,
    pub iswcs: Vec<TrackIswc>,
    pub content_advisory: Option<ContentAdvisory>,
    pub genre: Option<String>,
    pub language: Option<String>,
    pub fec_parity_len: Option<u16>,
}

pub fn optional_text(raw: Option<&str>, limit: usize, label: &str) -> Result<Vec<u8>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.chars().any(char::is_control) {
        bail!("record descriptor {label} contains control characters");
    }
    if trimmed.len() > limit {
        bail!("record descriptor {label} exceeds {limit}-byte limit");
    }
    Ok(trimmed.as_bytes().to_vec())
}

fn normalized_opt_string(raw: Option<&str>, limit: usize, label: &str) -> Result<Option<String>> {
    let bytes = optional_text(raw, limit, label)?;
    if bytes.is_empty() {
        Ok(None)
    } else {
        Ok(Some(String::from_utf8(bytes).expect("validated UTF-8")))
    }
}

pub fn encode_additional_signatures(references: &[SignedReleaseReference]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    record_core::varuint::encode_varuint(&mut out, references.len() as u64);
    for reference in references {
        let encoded = encode_signed_release_reference(reference)?;
        record_core::varuint::encode_varuint(&mut out, encoded.len() as u64);
        out.extend_from_slice(&encoded);
    }
    Ok(out)
}

impl RecordDescriptorInput {
    /// Converts this authoring input into a validated [`RecordDescriptor`] ready
    /// for commitment computation or `WVR1` wire serialization.
    pub fn to_record_descriptor(&self, b_value: f64) -> Result<RecordDescriptor> {
        if !(b_value.is_finite() && b_value > 0.0) {
            bail!("a positive finite b_value is required");
        }
        let silent_b = if self.cut_inner_radius == 0 {
            0.0
        } else {
            if !(self.silent_groove_b_value.is_finite() && self.silent_groove_b_value > 0.0) {
                bail!("a cut that stops short of the label must declare a positive silent_groove feed");
            }
            self.silent_groove_b_value
        };

        if self.stream_byte_length == 0 {
            bail!("stream byte length must not be zero");
        }
        let _ = record_profile_code(&self.record_profile)?;
        let payload_encoding = self
            .payload_encoding
            .as_deref()
            .unwrap_or(PAYLOAD_ENCODING_RGB)
            .to_owned();
        let _ = payload_encoding_code(&payload_encoding)?;

        let release_id = self
            .release_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(release_id_to_bytes)
            .transpose()
            .context("release ID")?;

        let upc = self
            .upc
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_upc)
            .transpose()?;

        let press_upc = self
            .press_upc
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_upc)
            .transpose()?;

        let press_isrcs = self
            .press_isrcs
            .iter()
            .map(|entry| {
                Ok(TrackIsrc {
                    track_index: entry.track_index,
                    code: normalize_isrc(&entry.code)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        let release_date = self
            .release_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_release_date)
            .transpose()?;

        let iswcs = self
            .iswcs
            .iter()
            .map(|entry| {
                Ok(TrackIswc {
                    track_index: entry.track_index,
                    code: normalize_iswc(&entry.code)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        let genre = normalized_opt_string(self.genre.as_deref(), 128, "genre")?;
        let language = self
            .language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_language_tag)
            .transpose()?;

        let matrix_number = normalized_opt_string(self.matrix_number.as_deref(), 256, "matrix number")?;
        let base_pitch_q16 = b_value_to_pitch_per_turn_q16(b_value);
        let silent_pitch_q16 = if silent_b > 0.0 {
            b_value_to_pitch_per_turn_q16(silent_b)
        } else {
            0
        };

        Ok(RecordDescriptor {
            version: RECORD_DESCRIPTOR_VERSION,
            checksum_protected: true,
            b_value_bits: record_core::q16_spiral::pitch_per_turn_q16_to_b_value(base_pitch_q16)
                .to_bits(),
            base_pitch_q16,
            cut_inner_radius: self.cut_inner_radius,
            silent_groove_b_value_bits: if silent_pitch_q16 > 0 {
                record_core::q16_spiral::pitch_per_turn_q16_to_b_value(silent_pitch_q16).to_bits()
            } else {
                0.0f64.to_bits()
            },
            silent_pitch_q16,
            fec_parity_len: self
                .fec_parity_len
                .unwrap_or(DEFAULT_WVR1_FEC_PARITY_BYTES),
            spiral_family: self.spiral_family.clone(),
            spiral_clockwise: self.spiral_clockwise,
            record_profile: self.record_profile.clone(),
            stream_byte_length: self.stream_byte_length,
            payload_encoding,
            title: normalized_opt_string(
                self.title.as_deref(),
                RECORD_DESCRIPTOR_TEXT_LIMIT,
                "title",
            )?,
            artist: normalized_opt_string(
                self.artist.as_deref(),
                RECORD_DESCRIPTOR_TEXT_LIMIT,
                "artist",
            )?,
            release_id,
            catalog_number: normalized_opt_string(
                self.catalog_number.as_deref(),
                RECORD_DESCRIPTOR_CREATOR_TEXT_LIMIT,
                "catalog number",
            )?,
            label: normalized_opt_string(
                self.label.as_deref(),
                RECORD_DESCRIPTOR_CREATOR_TEXT_LIMIT,
                "label",
            )?,
            artwork_credit: normalized_opt_string(
                self.artwork_credit.as_deref(),
                RECORD_DESCRIPTOR_CREATOR_TEXT_LIMIT,
                "artwork credit",
            )?,
            canonical_url: normalized_opt_string(
                self.canonical_url.as_deref(),
                RECORD_DESCRIPTOR_CREATOR_TEXT_LIMIT,
                "canonical URL",
            )?,
            license: normalized_opt_string(
                self.license.as_deref(),
                RECORD_DESCRIPTOR_CREATOR_TEXT_LIMIT,
                "license",
            )?,
            created_at: self.created_at,
            copyright_year: self.copyright_year,
            copyright_holder: normalized_opt_string(
                self.copyright_holder.as_deref(),
                RECORD_DESCRIPTOR_CREATOR_TEXT_LIMIT,
                "copyright holder",
            )?,
            signed_release_reference: self.signed_release_reference.clone(),
            bsc_pointer: self.bsc_pointer.clone().filter(|v| !v.is_empty()),
            tone_field: self.tone_field.clone(),
            seek_points: self.seek_points.clone(),
            waveform_overview: self.waveform_overview.clone(),
            encryption_params: self.encryption_params.clone(),
            cache_encryption: self.cache_encryption.clone(),
            chain_anchor: self.chain_anchor.clone().filter(|v| !v.is_empty()),
            additional_signatures: self.additional_signatures.clone(),
            isrcs: self.isrcs.clone(),
            upc,
            deferred_attestation: self.deferred_attestation.clone(),
            lead_out_geometry_revision: LEAD_OUT_GEOMETRY_REVISION,
            run_out_tone: self.run_out_tone,
            silent_groove: self.silent_groove.clone(),
            playback_speed: self.playback_speed,
            playback_rpm_centi: self.playback_rpm_centi,
            side_topology: self.side_topology.clone(),
            centre_hole: self.centre_hole,
            matrix_number,
            composition_copyright: self.composition_copyright.clone(),
            track_credits: self.track_credits.clone(),
            press_isrcs,
            press_upc,
            release_date,
            iswcs,
            content_advisory: self.content_advisory,
            genre,
            language,
        })
    }
}

/// Encodes a [`RecordDescriptorInput`] into canonical `WVR1` wire bytes bounded
/// by `byte_capacity`, automatically attaching interleaved `GF(256)` Reed-Solomon
/// parity when `byte_capacity` has headroom.
pub fn encode_record_descriptor_stream(
    b_value: f64,
    descriptor_input: &RecordDescriptorInput,
    byte_capacity: usize,
) -> Result<Vec<u8>> {
    let desc = descriptor_input.to_record_descriptor(b_value)?;
    let requested_fec = descriptor_input
        .fec_parity_len
        .unwrap_or(DEFAULT_WVR1_FEC_PARITY_BYTES);

    let full = encode_record_descriptor_with_fec(&desc, requested_fec)?;
    if full.len() <= byte_capacity {
        return Ok(full);
    }

    // If requested FEC pushed us past tight test capacity, fall back to smaller FEC or 0 FEC.
    let no_fec = encode_record_descriptor_with_fec(&desc, 0)?;
    if no_fec.len() > byte_capacity {
        bail!("record descriptor exceeds combined lead-in and trailer capacity");
    }
    let spare = byte_capacity - no_fec.len();
    let stripes = byte_capacity.div_ceil(255).max(1);
    if spare >= stripes * 2 {
        let fitted_fec = (spare.min(usize::from(requested_fec))) as u16;
        let cand = encode_record_descriptor_with_fec(&desc, fitted_fec)?;
        if cand.len() <= byte_capacity {
            return Ok(cand);
        }
    }
    Ok(no_fec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use record_descriptor::decode_record_descriptor_bytes;

    #[test]
    fn authoring_facade_emits_valid_wvr1_with_rs_fec() {
        let input = RecordDescriptorInput {
            record_profile: "single45".to_owned(),
            stream_byte_length: 12_345,
            title: Some("Wavey 1.0 Cut".to_owned()),
            artist: Some("Dubplate Lab".to_owned()),
            release_id: Some("rel_01JXWQ7H6K8V4Z2T9M3N5C1BPA".to_owned()),
            ..Default::default()
        };
        let bytes = encode_record_descriptor_stream(0.35, &input, 2_428).unwrap();
        assert_eq!(&bytes[0..4], b"WVR1");
        let decoded = decode_record_descriptor_bytes(&bytes).unwrap();
        assert_eq!(decoded.title.as_deref(), Some("Wavey 1.0 Cut"));
        assert!(decoded.fec_parity_len >= 64);
    }
}
