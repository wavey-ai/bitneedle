// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Decoder for Bitneedle 1.0 (`WVR1` + `WVA1`) picture records across PNG and
//! optional lossless raster formats, including automatic Reed-Solomon rim
//! self-healing and `WVG1` Cauchy audio-packet healing.

use anyhow::{bail, Context, Result};
use bytes2rgb::rgba_to_bytes as track_rgba_to_bytes;
use bytes2rgb::{decode_toned_field, ToneField};
use record_core::q16_spiral::pitch_per_turn_q16_to_b_value;
use record_core::{
    build_lead_in_spiral_indices, known_record_profile_names, normalize_record_profile_name,
    SpiralFamily, RECORD_STREAM_MAGIC,
};
use record_descriptor::{RecordDescriptor, WVR1_FLAG_CLOCKWISE};

pub const PAYLOAD_ENCODING_TONED_V3: &str = "toned-v3";

#[derive(Debug, Clone)]
pub struct DecodedChunkStream {
    pub bytes: Vec<u8>,
    pub pixel_count: usize,
}

#[derive(Debug, Clone)]
pub struct DecodedRecord {
    pub record_profile: String,
    pub descriptor: RecordDescriptor,
    pub chunk_stream: DecodedChunkStream,
}

fn decode_field_toned_track_to_bytes(
    track_data: &[u8],
    pixel_indices: &[usize],
    width: usize,
    height: usize,
    field: &record_descriptor::ToneFieldDescriptor,
    expected_byte_length: Option<usize>,
) -> Result<Vec<u8>> {
    record_descriptor::validate_tone_field(field, expected_byte_length)
        .context("invalid toned-v3 tone field")?;
    let groove_field = ToneField {
        grid_size: field.grid_size,
        bits_per_pixel: u32::from(field.bits_per_pixel),
        feedback_q8: field.feedback_q8,
        gap_lightness_q8: field.gap_lightness_q8,
        raw_8bit_cells: field.raw_8bit_cells,
        cells: field.cells.clone(),
        gap_switch_offsets: field.gap_switch_offsets.clone(),
    };
    let needed = expected_byte_length
        .map(|length| record_descriptor::tone_field_pixel_count(field, length))
        .transpose()?
        .unwrap_or(pixel_indices.len())
        .min(pixel_indices.len());
    let coords: Vec<(usize, usize)> = pixel_indices[..needed]
        .iter()
        .map(|&idx| (idx % width, idx / width))
        .collect();
    decode_toned_field(
        &track_data[..needed * 4],
        &groove_field,
        &coords,
        width,
        height,
        expected_byte_length,
    )
    .context("failed to decode toned-v3 groove pixels")
}

#[cfg(feature = "rgba")]
pub const RGBA_SIDECAR_MAGIC: &[u8; 8] = b"WVRGBA\0\0";

#[cfg(feature = "rgba")]
pub const RGBA_SIDECAR_HEADER_LENGTH: usize = 16;

pub fn load_record_rgba(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    #[cfg(feature = "rgba")]
    if bytes.starts_with(RGBA_SIDECAR_MAGIC) {
        return load_rgba_sidecar(bytes);
    }

    let image = match image::load_from_memory(bytes) {
        Ok(image) => image,
        #[cfg(feature = "tga")]
        Err(_) => image::load_from_memory_with_format(bytes, image::ImageFormat::Tga)
            .context("failed to decode record image")?,
        #[cfg(not(feature = "tga"))]
        Err(error) => {
            return Err(anyhow::Error::new(error).context("failed to decode record image"))
        }
    }
    .to_rgba8();

    let (width, height) = image.dimensions();
    Ok((width as usize, height as usize, image.into_raw()))
}

#[cfg(feature = "rgba")]
fn load_rgba_sidecar(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    if bytes.len() < RGBA_SIDECAR_HEADER_LENGTH {
        bail!("raw record is shorter than its own header");
    }
    let width = u32::from_le_bytes(bytes[8..12].try_into().expect("slice length")) as usize;
    let height = u32::from_le_bytes(bytes[12..16].try_into().expect("slice length")) as usize;
    let pixels = &bytes[RGBA_SIDECAR_HEADER_LENGTH..];
    let expected = width
        .checked_mul(height)
        .and_then(|count| count.checked_mul(4))
        .context("raw record dimensions overflow")?;

    if pixels.len() != expected {
        bail!(
            "raw record says {width}x{height} and carries {} bytes, not {expected}",
            pixels.len()
        );
    }
    Ok((width, height, pixels.to_vec()))
}

fn load_png_rgba(png_bytes: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    load_record_rgba(png_bytes)
}

/// Peeks the total `WVR1` wire length (`32 + core_len + trailer_len + fec_parity_len`)
/// from the 32-byte prefix. Even if 1–2 bytes inside the 32-byte prefix were
/// scratched on the rim (failing `prefix_crc32`), peeking `core_len`, `trailer_len`,
/// and `fec_parity_len` lets [`record_descriptor::decode_and_repair_record_descriptor_bytes`]
/// lift the trailing RS parity block and self-heal the rim scratch!
fn wvr1_total_wire_len_from_prefix(prefix: &[u8]) -> Result<usize> {
    if prefix.len() < record_descriptor::RECORD_DESCRIPTOR_PREFIX_LENGTH {
        bail!("WVR1 descriptor prefix is too short");
    }
    if let Ok(parsed) = record_descriptor::decode_descriptor_prefix(prefix) {
        return Ok(parsed.total_wire_len());
    }
    // Tolerate up to 2 corrupted magic bytes when trailing FEC parity is declared.
    let magic_matches = prefix[..4]
        .iter()
        .zip(record_descriptor::RECORD_DESCRIPTOR_MAGIC)
        .filter(|(a, b)| a == b)
        .count();
    if magic_matches < 2 {
        bail!("record descriptor magic mismatch (expected WVR1)");
    }
    let core_len = usize::from(u16::from_be_bytes([prefix[8], prefix[9]]));
    let trailer_len = usize::from(u16::from_be_bytes([prefix[10], prefix[11]]));
    let fec_len = usize::from(u16::from_be_bytes([prefix[22], prefix[23]]));
    let total = record_descriptor::RECORD_DESCRIPTOR_PREFIX_LENGTH
        .checked_add(core_len)
        .and_then(|v| v.checked_add(trailer_len))
        .and_then(|v| v.checked_add(fec_len))
        .context("WVR1 wire length overflow")?;
    if core_len < 4 || fec_len < 2 {
        bail!("WVR1 prefix CRC32 mismatch with no valid FEC recovery tail");
    }
    Ok(total)
}

fn descriptor_from_rgba(
    rgba: &[u8],
    width: usize,
    height: usize,
    record_profile: Option<&str>,
) -> Result<(String, RecordDescriptor, Vec<u8>)> {
    let read = |profile: &str| -> Result<_> {
        let bytes = record_descriptor_bytes_from_rgba(rgba, width, height, profile)?;
        let descriptor = record_descriptor::decode_record_descriptor_bytes(&bytes)?;
        let actual = normalize_record_profile_name(&descriptor.record_profile)?;
        if actual != profile {
            bail!("record descriptor profile {actual} does not match inferred profile {profile}");
        }
        Ok((actual, descriptor, bytes))
    };
    if let Some(profile) = record_profile {
        return read(&normalize_record_profile_name(profile)?);
    }
    for &candidate in known_record_profile_names() {
        if let Ok(found) = read(candidate) {
            return Ok(found);
        }
    }
    bail!("failed to infer record profile from WVR1 descriptor spirals")
}

fn record_descriptor_bytes_from_rgba(
    rgba: &[u8],
    width: usize,
    height: usize,
    record_profile: &str,
) -> Result<Vec<u8>> {
    let lead_in_indices =
        build_lead_in_spiral_indices(width, height, record_profile, None, None, None)?;

    let prefix_bytes = record_descriptor::metadata_bytes_from_rgba(
        rgba,
        &lead_in_indices,
        record_descriptor::RECORD_DESCRIPTOR_PREFIX_LENGTH,
        "WVR1 descriptor prefix",
    )?;

    let total_wire_len = wvr1_total_wire_len_from_prefix(&prefix_bytes)?;
    let lead_in_capacity =
        record_descriptor::metadata_byte_capacity_for_pixel_count(lead_in_indices.len());

    if total_wire_len <= lead_in_capacity {
        return record_descriptor::metadata_bytes_from_rgba(
            rgba,
            &lead_in_indices,
            total_wire_len,
            "WVR1 descriptor",
        );
    }

    let head = record_descriptor::metadata_bytes_from_rgba(
        rgba,
        &lead_in_indices,
        lead_in_capacity,
        "WVR1 descriptor head",
    )?;

    let cut_inner_radius = match u16::from_be_bytes([prefix_bytes[20], prefix_bytes[21]]) {
        0 => None,
        radius => Some(i32::from(radius)),
    };
    let base_pitch_q16 = u32::from_be_bytes([
        prefix_bytes[16],
        prefix_bytes[17],
        prefix_bytes[18],
        prefix_bytes[19],
    ]);
    let main_b_value = pitch_per_turn_q16_to_b_value(base_pitch_q16);
    let clockwise = (prefix_bytes[5] & WVR1_FLAG_CLOCKWISE) != 0;
    let spiral_family = record_descriptor::spiral_family_from_partial_stream(&head)
        .unwrap_or(record_core::SpiralFamily::Archimedean);

    let trailer_indices = record_core::build_run_out_spiral_indices(
        width,
        height,
        main_b_value,
        &spiral_family,
        record_profile,
        cut_inner_radius,
        clockwise,
    )?;

    let mut bytes = head;
    bytes.extend_from_slice(&record_descriptor::metadata_bytes_from_rgba(
        rgba,
        &trailer_indices,
        total_wire_len - lead_in_capacity,
        "WVR1 descriptor trailer",
    )?);

    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
fn decode_record_groove_to_track_data(
    rgba: &[u8],
    width: usize,
    height: usize,
    record_profile: &str,
    b_value: f64,
    spiral_family: &SpiralFamily,
    clockwise: bool,
    revision: u8,
) -> Result<(Vec<u8>, usize, Vec<usize>)> {
    let expected_rgba_len = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .context("record dimensions overflow")?;

    if rgba.len() != expected_rgba_len {
        bail!("record RGBA length does not match width * height * 4");
    }

    let mask = record_core::build_spiral_mask_at(
        width,
        height,
        b_value,
        spiral_family,
        record_profile,
        None,
        None,
        None,
        clockwise,
        revision,
    )?;
    let mut track_data = Vec::with_capacity(mask.ordered_pixel_indices.len().saturating_mul(4));
    let mut lifted_indices = Vec::with_capacity(mask.ordered_pixel_indices.len());

    for &pixel_index in &mask.ordered_pixel_indices {
        let rgba_index = pixel_index
            .checked_mul(4)
            .context("groove RGBA index overflow")?;
        if rgba_index + 3 >= rgba.len() {
            bail!("groove pixel index is outside RGBA buffer");
        }
        if rgba[rgba_index + 3] == 0 {
            break;
        }
        track_data.extend_from_slice(&rgba[rgba_index..rgba_index + 4]);
        lifted_indices.push(pixel_index);
    }

    if track_data.is_empty() {
        bail!("groove-ordered decode found no written groove pixels");
    }

    let pixel_count = track_data.len() / 4;
    Ok((track_data, pixel_count, lifted_indices))
}

pub fn infer_record_profile_from_png(png_bytes: &[u8]) -> Result<String> {
    let (width, height, rgba) = load_png_rgba(png_bytes)?;
    Ok(descriptor_from_rgba(&rgba, width, height, None)?.0)
}

pub fn decode_record_descriptor_from_png(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<(String, RecordDescriptor)> {
    let (width, height, rgba) = load_png_rgba(png_bytes)?;
    let (profile, descriptor, _) = descriptor_from_rgba(&rgba, width, height, record_profile)?;
    Ok((profile, descriptor))
}

pub fn decode_record_descriptor_bytes_from_png(
    png_bytes: &[u8],
    record_profile: Option<&str>,
) -> Result<(String, Vec<u8>)> {
    let (width, height, rgba) = load_png_rgba(png_bytes)?;
    let (profile, _, bytes) = descriptor_from_rgba(&rgba, width, height, record_profile)?;
    Ok((profile, bytes))
}

pub fn decode_record_png_to_chunk_stream_for_profile_with_length(
    png_bytes: &[u8],
    record_profile: &str,
    byte_length: Option<usize>,
) -> Result<DecodedChunkStream> {
    let (width, height, rgba) = load_png_rgba(png_bytes)?;
    let (profile, descriptor, _) =
        descriptor_from_rgba(&rgba, width, height, Some(record_profile))?;
    chunk_stream_from_rgba(&rgba, width, height, &profile, &descriptor, byte_length)
}

fn chunk_stream_from_rgba(
    rgba: &[u8],
    width: usize,
    height: usize,
    record_profile: &str,
    descriptor: &RecordDescriptor,
    byte_length: Option<usize>,
) -> Result<DecodedChunkStream> {
    let resolved_byte_length = byte_length.or(Some(descriptor.stream_byte_length));

    let (track_data, pixel_count, pixel_indices) = decode_record_groove_to_track_data(
        rgba,
        width,
        height,
        record_profile,
        descriptor.b_value(),
        &descriptor.spiral_family,
        descriptor.spiral_clockwise,
        descriptor.lead_out_geometry_revision,
    )?;

    let mut bytes = match descriptor.payload_encoding.as_str() {
        record_core::PAYLOAD_ENCODING_RGB => {
            track_rgba_to_bytes(&track_data, resolved_byte_length)?
        }
        PAYLOAD_ENCODING_TONED_V3 => {
            let field = descriptor
                .tone_field
                .as_ref()
                .context("toned-v3 record descriptor has no tone field")?;
            decode_field_toned_track_to_bytes(
                &track_data,
                &pixel_indices,
                width,
                height,
                field,
                resolved_byte_length,
            )?
        }
        other => bail!("unsupported record payload encoding: {other}"),
    };

    if bytes.len() < RECORD_STREAM_MAGIC.len()
        || &bytes[..RECORD_STREAM_MAGIC.len()] != RECORD_STREAM_MAGIC
    {
        bail!("decoded groove does not start with WVA1 record stream magic");
    }

    // If any FrameHeaderV2 packet suffered byte corruption inside a valid pixel window
    // and a clean WVG1 Cauchy FEC gap ring is present, heal the packet payload in place!
    if let Ok((ranges, (healed_stream, healed_count))) = record_core::chunk_all_ranges(&bytes)
        .and_then(|r| record_core::parse_and_heal_record_stream(&bytes).map(|h| (r, h)))
    {
        if healed_count > 0 && ranges.len() == healed_stream.chunks.len() {
            for (range, chunk) in ranges.iter().zip(&healed_stream.chunks) {
                if range.payload_end - range.payload_start == chunk.payload.len() {
                    bytes[range.payload_start..range.payload_end]
                        .copy_from_slice(&chunk.payload);
                }
            }
        }
    }

    Ok(DecodedChunkStream { bytes, pixel_count })
}

pub fn decode_record_png_to_chunk_stream_for_profile(
    png_bytes: &[u8],
    record_profile: &str,
) -> Result<DecodedChunkStream> {
    decode_record_png_to_chunk_stream_for_profile_with_length(png_bytes, record_profile, None)
}

pub fn decode_record_png_to_chunk_stream_with_length(
    png_bytes: &[u8],
    byte_length: Option<usize>,
) -> Result<(String, DecodedChunkStream)> {
    let (width, height, rgba) = load_png_rgba(png_bytes)?;
    let (profile, descriptor, _) = descriptor_from_rgba(&rgba, width, height, None)?;
    let decoded = chunk_stream_from_rgba(&rgba, width, height, &profile, &descriptor, byte_length)?;
    Ok((profile, decoded))
}

pub fn decode_record_png_to_chunk_stream(png_bytes: &[u8]) -> Result<(String, DecodedChunkStream)> {
    decode_record_png_to_chunk_stream_with_length(png_bytes, None)
}

pub fn decode_record_png(png_bytes: &[u8]) -> Result<DecodedRecord> {
    let (width, height, rgba) = load_png_rgba(png_bytes)?;
    let (record_profile, descriptor, _) = descriptor_from_rgba(&rgba, width, height, None)?;
    let chunk_stream =
        chunk_stream_from_rgba(&rgba, width, height, &record_profile, &descriptor, None)?;

    Ok(DecodedRecord {
        record_profile,
        descriptor,
        chunk_stream,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes2rgb::encode_toned_field;
    use record_core::chunk::{encode_wva1_packet, WvaPacketHeaderSpec};
    use record_core::{
        encode_record_stream_metadata, PayloadDescriptor, PayloadEntryDescriptor,
        RecordStreamMetadata, TrackDescriptor, RECORD_STREAM_METADATA_VERSION,
    };

    fn paint_6bpp(rgba: &mut [u8], indices: &[usize], bytes: &[u8]) {
        let mut acc = 0u32;
        let mut acc_bits = 0u32;
        let mut px_pos = 0usize;
        for &b in bytes {
            acc = (acc << 8) | u32::from(b);
            acc_bits += 8;
            while acc_bits >= 6 {
                let sym = (acc >> (acc_bits - 6)) & 0x3F;
                acc_bits -= 6;
                acc &= (1 << acc_bits) - 1;
                let at = indices[px_pos] * 4;
                rgba[at] = (128 & !3) | (((sym >> 4) & 3) as u8);
                rgba[at + 1] = (128 & !3) | (((sym >> 2) & 3) as u8);
                rgba[at + 2] = (128 & !3) | ((sym & 3) as u8);
                rgba[at + 3] = 255;
                px_pos += 1;
            }
        }
        if acc_bits > 0 {
            let sym = (acc << (6 - acc_bits)) & 0x3F;
            let at = indices[px_pos] * 4;
            rgba[at] = (128 & !3) | (((sym >> 4) & 3) as u8);
            rgba[at + 1] = (128 & !3) | (((sym >> 2) & 3) as u8);
            rgba[at + 2] = (128 & !3) | ((sym & 3) as u8);
            rgba[at + 3] = 255;
        }
    }

    fn encode_rgba_png(width: usize, height: usize, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(rgba).unwrap();
        out
    }

    #[test]
    fn decodes_wvr1_and_wva1_toned_v3_png_and_self_heals_rim_scratches() {
        let (w, h) = (576, 576);
        let mut rgba = vec![40u8; w * h * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }

        let audio_pkt = b"opus-dubplate-packet-bytes".to_vec();
        let meta = RecordStreamMetadata {
            version: RECORD_STREAM_METADATA_VERSION,
            encrypted: false,
            nte1: None,
            payload_descriptors: vec![PayloadDescriptor {
                container: "OPUS".to_owned(),
                codec: Some("OPUS".to_owned()),
                sample_rate: Some(48_000),
                channels: Some(2),
                block_samples: Some(960),
                output_offset_samples: Some(0),
                output_samples: Some(960),
                codec_metadata: None,
            }],
            payload_entries: vec![PayloadEntryDescriptor {
                byte_length: audio_pkt.len(),
                payload_descriptor_index: 0,
            }],
            tracks: vec![TrackDescriptor {
                title: "Dubplate 1.0".to_owned(),
                first_revolution_index: 0,
                revolution_count: 1,
            }],
            track_gaps: vec![],
        };
        let meta_bytes = encode_record_stream_metadata(&meta).unwrap();
        let mut wva1 = Vec::new();
        wva1.extend_from_slice(b"WVA1");
        wva1.extend_from_slice(&(meta_bytes.len() as u32).to_be_bytes());
        wva1.extend_from_slice(&meta_bytes);
        wva1.extend_from_slice(
            &encode_wva1_packet(
                WvaPacketHeaderSpec {
                    frame_count: 960,
                    ..WvaPacketHeaderSpec::default()
                },
                &audio_pkt,
            )
            .unwrap(),
        );

        let base_pitch_q16 = 131_072u32;
        let b_val = pitch_per_turn_q16_to_b_value(base_pitch_q16);
        let tf_desc = record_descriptor::ToneFieldDescriptor {
            grid_size: 1,
            bits_per_pixel: 16,
            feedback_q8: 168,
            gap_lightness_q8: 0,
            raw_8bit_cells: true,
            cells: vec![[32, 34, 40]],
            gap_switch_offsets: vec![],
        };
        let desc = RecordDescriptor {
            version: 1,
            checksum_protected: true,
            b_value_bits: b_val.to_bits(),
            base_pitch_q16,
            cut_inner_radius: 260,
            silent_groove_b_value_bits: b_val.to_bits(),
            silent_pitch_q16: base_pitch_q16,
            fec_parity_len: 64,
            spiral_family: SpiralFamily::Archimedean,
            spiral_clockwise: false,
            record_profile: "single45".to_owned(),
            stream_byte_length: wva1.len(),
            payload_encoding: "toned-v3".to_owned(),
            title: Some("Dubplate 1.0".to_owned()),
            artist: Some("Wavey".to_owned()),
            release_id: None,
            catalog_number: None,
            label: None,
            artwork_credit: None,
            canonical_url: None,
            license: None,
            created_at: None,
            copyright_year: None,
            copyright_holder: None,
            signed_release_reference: None,
            bsc_pointer: None,
            tone_field: Some(tf_desc.clone()),
            seek_points: vec![],
            waveform_overview: None,
            encryption_params: None,
            cache_encryption: None,
            chain_anchor: None,
            additional_signatures: vec![],
            isrcs: vec![],
            upc: None,
            deferred_attestation: None,
            lead_out_geometry_revision: 4,
            run_out_tone: None,
            silent_groove: None,
            playback_speed: None,
            playback_rpm_centi: None,
            side_topology: None,
            centre_hole: None,
            matrix_number: None,
            composition_copyright: None,
            track_credits: vec![],
            press_isrcs: vec![],
            press_upc: None,
            release_date: None,
            iswcs: vec![],
            content_advisory: None,
            genre: None,
            language: None,
        };
        let wvr1 = record_descriptor::encode_record_descriptor_bytes(&desc).unwrap();
        let lead_in = build_lead_in_spiral_indices(w, h, "single45", None, None, None).unwrap();
        paint_6bpp(&mut rgba, &lead_in, &wvr1);

        let mask = record_core::build_spiral_mask(w, h, b_val, "single45", None, None, None).unwrap();
        let field = record_descriptor::tone_field_from_map(&tf_desc);
        let needed = field.pixel_count(wva1.len());
        let coords: Vec<(usize, usize)> = mask.ordered_pixel_indices[..needed]
            .iter()
            .map(|&idx| (idx % w, idx / w))
            .collect();
        let painted = encode_toned_field(&wva1, &field, &coords, w, h).unwrap();
        for (i, &px_idx) in mask.ordered_pixel_indices[..needed].iter().enumerate() {
            rgba[px_idx * 4..px_idx * 4 + 4].copy_from_slice(&painted[i * 4..i * 4 + 4]);
        }

        // Scratch 12 consecutive rim pixels right inside the WVR1 core!
        for &px_idx in &lead_in[60..72] {
            rgba[px_idx * 4] ^= 3;
            rgba[px_idx * 4 + 1] ^= 3;
            rgba[px_idx * 4 + 2] ^= 3;
        }

        let png = encode_rgba_png(w, h, &rgba);
        let decoded = decode_record_png(&png).unwrap();
        assert_eq!(decoded.record_profile, "single45");
        assert_eq!(decoded.descriptor.title.as_deref(), Some("Dubplate 1.0"));
        assert_eq!(decoded.chunk_stream.bytes, wva1);
    }
}
