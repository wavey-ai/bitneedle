// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! `WVA1` integration helpers for opaque `ECDC` payload entries, including a
//! 10-byte compact binary wire codec-config format that eliminates JSON bloat
//! from the groove stream while round-tripping seamlessly with `encodec-rs`.

use anyhow::{bail, ensure, Context, Result};
use encodec_rs::binary::{prepend_ecdc_header, split_ecdc_header};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::varuint::{decode_varuint, encode_varuint};
use crate::{PayloadDescriptor, PAYLOAD_CONTAINER_ECDC};

pub const ECDC_BLOCK_SAMPLES: u32 = 64_960;
pub const ECDC_OUTPUT_OFFSET_SAMPLES: u32 = 480;
pub const ECDC_OUTPUT_SAMPLES: u32 = 64_000;

const ECDC_COMPACT_CONFIG_MAGIC: [u8; 2] = [0xEC, 0xDC];
const ECDC_COMPACT_CONFIG_VERSION: u8 = 1;

/// Codec-specific ECDC metadata stored once in the shared `WVA1` descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcdcCodecMetadata {
    #[serde(rename = "m")]
    pub model: String,
    #[serde(rename = "nc")]
    pub num_codebooks: u32,
    #[serde(rename = "lm")]
    pub lm: bool,
    #[serde(rename = "fp")]
    pub fp_scale: u32,
    #[serde(rename = "mr")]
    pub min_range: u32,
    #[serde(rename = "acv")]
    pub bitstream_version: u8,
    #[serde(rename = "fl")]
    pub lm_frame_length: u32,
}

/// Serialize [`EcdcCodecMetadata`] to deterministic compact UTF-8 JSON bytes
/// for in-memory `PayloadDescriptor` inspection and `encodec-rs` header rebuilds.
pub fn ecdc_codec_metadata_json(metadata: &EcdcCodecMetadata) -> Result<Vec<u8>> {
    serde_json::to_vec(metadata).context("failed to serialize ECDC codec metadata")
}

/// Encodes [`EcdcCodecMetadata`] into a ~10-byte binary wire representation for
/// `WVA1` stream headers when all fields match the standard `EcdcCodecMetadata`
/// schema. Returns `None` if `json_bytes` carries custom extension keys.
pub fn try_pack_ecdc_binary_config(json_bytes: &[u8]) -> Option<Vec<u8>> {
    let obj: serde_json::Map<String, Value> = serde_json::from_slice(json_bytes).ok()?;
    if obj.len() != 7 {
        return None;
    }
    let meta: EcdcCodecMetadata = serde_json::from_slice(json_bytes).ok()?;
    let mut out = Vec::with_capacity(16);
    out.extend_from_slice(&ECDC_COMPACT_CONFIG_MAGIC);
    out.push(ECDC_COMPACT_CONFIG_VERSION);
    let model_code: u8 = match meta.model.as_str() {
        "encodec_48khz" => 1,
        "encodec_24khz" => 2,
        _ => 0,
    };
    let flags = u8::from(meta.lm) | ((model_code & 0x07) << 1);
    out.push(flags);
    out.push(meta.bitstream_version);
    encode_varuint(&mut out, u64::from(meta.num_codebooks));
    encode_varuint(&mut out, u64::from(meta.fp_scale));
    encode_varuint(&mut out, u64::from(meta.min_range));
    encode_varuint(&mut out, u64::from(meta.lm_frame_length));
    if model_code == 0 {
        encode_varuint(&mut out, meta.model.len() as u64);
        out.extend_from_slice(meta.model.as_bytes());
    }
    Some(out)
}

/// Unpacks a compact binary `ECDC` wire config produced by
/// [`try_pack_ecdc_binary_config`] back into canonical JSON `codec_metadata`.
pub fn unpack_ecdc_binary_config_to_json(packed: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        packed.len() >= 9 && packed[0..2] == ECDC_COMPACT_CONFIG_MAGIC,
        "invalid compact ECDC binary config magic"
    );
    ensure!(
        packed[2] == ECDC_COMPACT_CONFIG_VERSION,
        "unsupported compact ECDC binary config version {}",
        packed[2]
    );
    let flags = packed[3];
    if (flags & 0xF0) != 0 {
        bail!("unknown flags in compact ECDC binary config");
    }
    let lm = (flags & 0x01) != 0;
    let model_code = (flags >> 1) & 0x07;
    let bitstream_version = packed[4];
    let mut cursor = 5usize;

    let (nc, len) = decode_varuint(packed, cursor, "ECDC num_codebooks")?;
    cursor += len;
    let (fp, len) = decode_varuint(packed, cursor, "ECDC fp_scale")?;
    cursor += len;
    let (mr, len) = decode_varuint(packed, cursor, "ECDC min_range")?;
    cursor += len;
    let (fl, len) = decode_varuint(packed, cursor, "ECDC lm_frame_length")?;
    cursor += len;

    let model = match model_code {
        1 => "encodec_48khz".to_owned(),
        2 => "encodec_24khz".to_owned(),
        0 => {
            let (str_len, len) = decode_varuint(packed, cursor, "ECDC model length")?;
            cursor += len;
            let str_len = usize::try_from(str_len).context("ECDC model length overflow")?;
            let slice = packed
                .get(cursor..cursor + str_len)
                .context("ECDC model name truncated")?;
            cursor += str_len;
            let s = std::str::from_utf8(slice).context("ECDC model name is not UTF-8")?;
            ensure!(!s.is_empty(), "ECDC model name must not be empty");
            s.to_owned()
        }
        other => bail!("unknown ECDC model code {other}"),
    };
    ensure!(
        cursor == packed.len(),
        "trailing bytes in compact ECDC binary config"
    );

    let meta = EcdcCodecMetadata {
        model,
        num_codebooks: u32::try_from(nc).context("ECDC nc exceeds u32")?,
        lm,
        fp_scale: u32::try_from(fp).context("ECDC fp exceeds u32")?,
        min_range: u32::try_from(mr).context("ECDC mr exceeds u32")?,
        bitstream_version,
        lm_frame_length: u32::try_from(fl).context("ECDC fl exceeds u32")?,
    };
    ecdc_codec_metadata_json(&meta)
}

/// Build the fixed `ECDC` payload descriptor.
pub fn ecdc_payload_descriptor(
    sample_rate: u32,
    channels: u8,
    codec_metadata: &EcdcCodecMetadata,
) -> Result<PayloadDescriptor> {
    let descriptor = PayloadDescriptor {
        container: PAYLOAD_CONTAINER_ECDC.to_owned(),
        codec: Some(PAYLOAD_CONTAINER_ECDC.to_owned()),
        sample_rate: Some(sample_rate),
        channels: Some(channels),
        block_samples: Some(ECDC_BLOCK_SAMPLES),
        output_offset_samples: Some(ECDC_OUTPUT_OFFSET_SAMPLES),
        output_samples: Some(ECDC_OUTPUT_SAMPLES),
        codec_metadata: Some(ecdc_codec_metadata_json(codec_metadata)?),
    };

    validate_ecdc_descriptor(&descriptor)?;
    Ok(descriptor)
}

/// Split a standalone ECDC stream into raw header JSON and opaque codec bytes.
pub fn split_standalone_ecdc(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    let parts =
        split_ecdc_header::<Value>(bytes).context("failed to split standalone ECDC header")?;
    Ok((parts.header_json, parts.payload))
}

fn header_json_into_codec_metadata(header_json: &[u8]) -> Result<(u32, Vec<u8>)> {
    let mut object: serde_json::Map<String, Value> =
        serde_json::from_slice(header_json).context("ECDC header is not a JSON object")?;

    let block_samples = object
        .get("al")
        .and_then(Value::as_u64)
        .context("ECDC header is missing numeric \"al\" (audio length)")?;
    let block_samples = u32::try_from(block_samples).context("ECDC \"al\" exceeds u32")?;

    object.remove("al");

    let codec_metadata = if let Ok(typed) = serde_json::from_value::<EcdcCodecMetadata>(
        Value::Object(object.clone()),
    ) {
        if object.len() == 7 {
            ecdc_codec_metadata_json(&typed)?
        } else {
            serde_json::to_vec(&Value::Object(object))
                .context("failed to serialize ECDC codec metadata")?
        }
    } else {
        serde_json::to_vec(&Value::Object(object))
            .context("failed to serialize ECDC codec metadata")?
    };

    Ok((block_samples, codec_metadata))
}

pub fn ecdc_payload_descriptor_from_header_json(
    sample_rate: u32,
    channels: u8,
    header_json: &[u8],
) -> Result<PayloadDescriptor> {
    let (block_samples, codec_metadata) = header_json_into_codec_metadata(header_json)?;

    let descriptor = PayloadDescriptor {
        container: PAYLOAD_CONTAINER_ECDC.to_owned(),
        codec: Some(PAYLOAD_CONTAINER_ECDC.to_owned()),
        sample_rate: Some(sample_rate),
        channels: Some(channels),
        block_samples: Some(block_samples),
        output_offset_samples: Some(0),
        output_samples: Some(block_samples),
        codec_metadata: Some(codec_metadata),
    };

    validate_ecdc_descriptor(&descriptor)?;
    Ok(descriptor)
}

pub fn standalone_ecdc_to_payload(
    sample_rate: u32,
    channels: u8,
    ecdc_bytes: &[u8],
) -> Result<(PayloadDescriptor, Vec<u8>)> {
    let parts =
        split_ecdc_header::<Value>(ecdc_bytes).context("failed to split standalone ECDC stream")?;

    if parts.payload.is_empty() {
        bail!("standalone ECDC stream contains no codec payload bytes");
    }

    let descriptor =
        ecdc_payload_descriptor_from_header_json(sample_rate, channels, parts.header_json)?;

    Ok((descriptor, parts.payload.to_vec()))
}

pub fn payload_to_standalone_ecdc(
    descriptor: &PayloadDescriptor,
    payload: &[u8],
) -> Result<Vec<u8>> {
    validate_ecdc_descriptor(descriptor)?;

    if payload.is_empty() {
        bail!("ECDC payload entry must not be empty");
    }

    let raw_meta = descriptor
        .codec_metadata
        .as_deref()
        .context("ECDC descriptor has no codec metadata")?;
    let json_cow: Vec<u8>;
    let codec_metadata = if raw_meta.starts_with(&ECDC_COMPACT_CONFIG_MAGIC) {
        json_cow = unpack_ecdc_binary_config_to_json(raw_meta)?;
        json_cow.as_slice()
    } else {
        raw_meta
    };

    let audio_length = descriptor
        .output_samples
        .filter(|samples| *samples > 0)
        .or_else(|| descriptor.block_samples.filter(|samples| *samples > 0))
        .context("ECDC descriptor has no positive output or block sample count")?;

    let mut object: serde_json::Map<String, Value> = serde_json::from_slice(codec_metadata)
        .context("ECDC codec metadata is not a JSON object")?;
    object.insert("al".to_owned(), Value::from(audio_length));

    let header_json = serde_json::to_vec(&Value::Object(object))
        .context("failed to serialize reconstructed ECDC header")?;

    prepend_ecdc_header(&header_json, payload).context("failed to prepend standalone ECDC header")
}

pub fn validate_ecdc_descriptor(descriptor: &PayloadDescriptor) -> Result<()> {
    if !descriptor
        .container
        .eq_ignore_ascii_case(PAYLOAD_CONTAINER_ECDC)
    {
        bail!(
            "expected ECDC payload container, got `{}`",
            descriptor.container
        );
    }

    match descriptor.codec.as_deref() {
        Some(codec) if codec.eq_ignore_ascii_case(PAYLOAD_CONTAINER_ECDC) => {}
        Some(codec) => bail!("ECDC payload descriptor codec must be ECDC, got `{codec}`"),
        None => bail!("ECDC payload descriptor requires the ECDC codec"),
    }

    match descriptor.sample_rate {
        Some(sample_rate) if sample_rate > 0 => {}
        Some(_) => bail!("ECDC payload descriptor sample rate must be greater than zero"),
        None => bail!("ECDC payload descriptor requires a sample rate"),
    }

    match descriptor.channels {
        Some(channels) if channels > 0 => {}
        Some(_) => bail!("ECDC payload descriptor channel count must be greater than zero"),
        None => bail!("ECDC payload descriptor requires a channel count"),
    }

    crate::validate_payload_descriptor(descriptor).context("invalid ECDC payload descriptor")?;

    if descriptor.codec_metadata.is_none() {
        bail!("ECDC payload descriptor requires codec metadata");
    }

    Ok(())
}

pub fn headerless_entry_sample_count(
    entry_bytes: &[u8],
    descriptor: &PayloadDescriptor,
) -> Result<u64> {
    validate_ecdc_descriptor(descriptor)?;

    if entry_bytes.is_empty() {
        bail!("ECDC payload entry must not be empty");
    }

    let output_samples = descriptor
        .output_samples
        .filter(|samples| *samples > 0)
        .context("ECDC payload descriptor requires positive output_samples")?;

    Ok(u64::from(output_samples))
}

#[cfg(test)]
mod tests {
    use super::*;
    use encodec_rs::binary::write_ecdc_header;

    fn metadata() -> EcdcCodecMetadata {
        EcdcCodecMetadata {
            model: "encodec_48khz".to_owned(),
            num_codebooks: 8,
            lm: true,
            fp_scale: 8192,
            min_range: 2,
            bitstream_version: 2,
            lm_frame_length: 203,
        }
    }

    fn standalone_ecdc(al: u32, payload: &[u8]) -> Vec<u8> {
        let header = serde_json::json!({
            "m": "encodec_48khz",
            "al": al,
            "nc": 8,
            "lm": true,
            "fp": 8192,
            "mr": 2,
            "acv": 2,
            "fl": 203
        });

        let mut out = Vec::new();
        write_ecdc_header(&mut out, &header).unwrap();
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn compact_binary_config_packs_to_ten_bytes_and_round_trips() {
        let json = ecdc_codec_metadata_json(&metadata()).unwrap();
        let packed = try_pack_ecdc_binary_config(&json).unwrap();
        assert_eq!(packed.len(), 11);
        let unpacked = unpack_ecdc_binary_config_to_json(&packed).unwrap();
        assert_eq!(unpacked, json);
    }

    #[test]
    fn encodec_rs_splits_and_rebuilds_the_envelope() {
        let original = standalone_ecdc(64_000, b"opaque codec payload bytes");
        let (descriptor, payload) = standalone_ecdc_to_payload(48_000, 2, &original).unwrap();
        assert_eq!(descriptor.output_samples, Some(64_000));
        assert_eq!(payload, b"opaque codec payload bytes");

        let rebuilt = payload_to_standalone_ecdc(&descriptor, &payload).unwrap();
        let parts = split_ecdc_header::<Value>(&rebuilt).unwrap();
        assert_eq!(parts.metadata.get("al").and_then(Value::as_u64), Some(64_000));
        assert_eq!(parts.payload, payload);
    }
}
