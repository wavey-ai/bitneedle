// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Optional `WVP1` (`.wvp`) transport container for exact Bitneedle 1.0 record components.
//!
//! `WVP1` preserves one `WVR1` rim descriptor, one `WVA1` audio stream, an
//! optional `WVS1` sidecar, and an optional `ARTWORK` (`ArtworkBase`) `576x576`
//! lossless PNG base canvas (with active high-entropy audio groove pixels zeroed
//! so DEFLATE compresses the non-groove artwork tightly while enabling exact
//! pixel-for-pixel reconstruction of the pressed `576x576` record PNG).

use anyhow::{bail, Context, Result};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{load_from_memory, ExtendedColorType, ImageEncoder};
use record_descriptor::{
    decode_record_descriptor_bytes, metadata_byte_capacity_for_pixel_count, RecordDescriptor,
    PAYLOAD_ENCODING_RGB, PAYLOAD_ENCODING_TONED_V3,
};
use record_sidecar::{
    build_sidecar_plan, decode_sidecar_header_pointer, encode_sidecar_carrier_wire_bytes,
    live_groove_pixels, paint_sidecar_bytes_into_plan, validate_sidecar_container,
    SidecarContainerValidation,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub const PACKAGE_MAGIC: &[u8; 4] = b"WVP1";
pub const PACKAGE_VERSION: u8 = 1;
pub const PACKAGE_FILE_EXTENSION: &str = ".wvp";
pub const PACKAGE_MEDIA_TYPE: &str = "application/vnd.wavey.record-package";
pub const PACKAGE_PREFIX_LENGTH: usize = 24;
pub const PACKAGE_DIRECTORY_ENTRY_LENGTH: usize = 52;
pub const PACKAGE_OVERHEAD_WITHOUT_WVS1: usize =
    PACKAGE_PREFIX_LENGTH + 2 * PACKAGE_DIRECTORY_ENTRY_LENGTH;
pub const PACKAGE_OVERHEAD_WITH_WVS1: usize =
    PACKAGE_PREFIX_LENGTH + 3 * PACKAGE_DIRECTORY_ENTRY_LENGTH;
pub const PACKAGE_OVERHEAD_WITH_WVS1_AND_ARTWORK: usize =
    PACKAGE_PREFIX_LENGTH + 4 * PACKAGE_DIRECTORY_ENTRY_LENGTH;

pub const PACKAGE_FLAG_HAS_WVS1: u8 = 0x01;
pub const PACKAGE_FLAG_HAS_ARTWORK_BASE: u8 = 0x02;
pub const PACKAGE_KNOWN_FLAGS: u8 = PACKAGE_FLAG_HAS_WVS1 | PACKAGE_FLAG_HAS_ARTWORK_BASE;

pub const PACKAGE_SECTION_WVR1: u8 = 1;
pub const PACKAGE_SECTION_WVA1: u8 = 2;
pub const PACKAGE_SECTION_WVS1: u8 = 3;
pub const PACKAGE_SECTION_ARTWORK_BASE: u8 = 4;

const PACKAGE_HEADER_CRC32_OFFSET: usize = 20;
const PACKAGE_HEADER_CRC32_END: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageSectionKind {
    Wvr1,
    Wva1,
    Wvs1,
    ArtworkBase,
}

impl PackageSectionKind {
    pub fn wire_code(self) -> u8 {
        match self {
            Self::Wvr1 => PACKAGE_SECTION_WVR1,
            Self::Wva1 => PACKAGE_SECTION_WVA1,
            Self::Wvs1 => PACKAGE_SECTION_WVS1,
            Self::ArtworkBase => PACKAGE_SECTION_ARTWORK_BASE,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Wvr1 => "WVR1",
            Self::Wva1 => "WVA1",
            Self::Wvs1 => "WVS1",
            Self::ArtworkBase => "ARTWORK",
        }
    }

    pub fn from_name(name: &str) -> Result<Self> {
        match name.trim().to_ascii_uppercase().as_str() {
            "WVR1" => Ok(Self::Wvr1),
            "WVA1" => Ok(Self::Wva1),
            "WVS1" => Ok(Self::Wvs1),
            "ARTWORK" | "ARTWORK_BASE" | "ARTWORKBASE" => Ok(Self::ArtworkBase),
            other => bail!("unsupported WVP1 section name {other}"),
        }
    }

    fn from_wire_code(code: u8) -> Result<Self> {
        match code {
            PACKAGE_SECTION_WVR1 => Ok(Self::Wvr1),
            PACKAGE_SECTION_WVA1 => Ok(Self::Wva1),
            PACKAGE_SECTION_WVS1 => Ok(Self::Wvs1),
            PACKAGE_SECTION_ARTWORK_BASE => Ok(Self::ArtworkBase),
            _ => bail!("unsupported WVP1 section type {code}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSectionDescriptor {
    pub kind: PackageSectionKind,
    pub byte_offset: usize,
    pub byte_length: usize,
    pub sha256: [u8; 32],
}

#[derive(Debug)]
pub struct ParsedPackage<'a> {
    pub version: u8,
    pub flags: u8,
    pub header_byte_length: usize,
    pub sections: Vec<PackageSectionDescriptor>,
    pub record_descriptor: RecordDescriptor,
    pub sidecar_validation: Option<SidecarContainerValidation>,
    wvr1: &'a [u8],
    wva1: &'a [u8],
    wvs1: Option<&'a [u8]>,
    artwork_base: Option<&'a [u8]>,
}

impl<'a> ParsedPackage<'a> {
    pub fn wvr1(&self) -> &'a [u8] {
        self.wvr1
    }

    pub fn wva1(&self) -> &'a [u8] {
        self.wva1
    }

    pub fn wvs1(&self) -> Option<&'a [u8]> {
        self.wvs1
    }

    pub fn artwork_base(&self) -> Option<&'a [u8]> {
        self.artwork_base
    }

    pub fn section(&self, kind: PackageSectionKind) -> Option<&'a [u8]> {
        match kind {
            PackageSectionKind::Wvr1 => Some(self.wvr1),
            PackageSectionKind::Wva1 => Some(self.wva1),
            PackageSectionKind::Wvs1 => self.wvs1,
            PackageSectionKind::ArtworkBase => self.artwork_base,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageSectionInspection {
    pub section_type: u8,
    pub name: &'static str,
    pub byte_offset: usize,
    pub byte_length: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageDescriptorInspection {
    pub record_profile: String,
    pub stream_byte_length: usize,
    pub payload_encoding: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub catalog_number: Option<String>,
    pub label: Option<String>,
    pub artwork_credit: Option<String>,
    pub canonical_url: Option<String>,
    pub copyright_year: Option<u16>,
    pub copyright_holder: Option<String>,
    pub has_sidecar_pointer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInspection {
    pub format: &'static str,
    pub version: u8,
    pub flags: u8,
    pub header_byte_length: usize,
    pub total_byte_length: usize,
    pub container_overhead_bytes: usize,
    pub section_count: usize,
    pub has_artwork_base: bool,
    pub sections: Vec<PackageSectionInspection>,
    pub descriptor: PackageDescriptorInspection,
    pub sidecar_item_count: Option<usize>,
}

/// Build a canonical `WVP1` package from exact `WVR1`, `WVA1`, and optional `WVS1` bytes.
pub fn encode_package(wvr1: &[u8], wva1: &[u8], wvs1: Option<&[u8]>) -> Result<Vec<u8>> {
    encode_package_with_artwork(wvr1, wva1, wvs1, None)
}

/// Build a canonical `WVP1` package including an optional `576x576` `ArtworkBase` PNG section.
pub fn encode_package_with_artwork(
    wvr1: &[u8],
    wva1: &[u8],
    wvs1: Option<&[u8]>,
    artwork_base: Option<&[u8]>,
) -> Result<Vec<u8>> {
    validate_components(wvr1, wva1, wvs1, artwork_base)?;

    let components = [
        Some((PackageSectionKind::Wvr1, wvr1)),
        Some((PackageSectionKind::Wva1, wva1)),
        wvs1.map(|bytes| (PackageSectionKind::Wvs1, bytes)),
        artwork_base.map(|bytes| (PackageSectionKind::ArtworkBase, bytes)),
    ];
    let sections = components.into_iter().flatten().collect::<Vec<_>>();
    let section_count = u16::try_from(sections.len()).context("WVP1 section count exceeds u16")?;
    let header_byte_length = PACKAGE_PREFIX_LENGTH
        .checked_add(
            sections
                .len()
                .checked_mul(PACKAGE_DIRECTORY_ENTRY_LENGTH)
                .context("WVP1 directory length overflow")?,
        )
        .context("WVP1 header length overflow")?;
    let component_byte_length = sections.iter().try_fold(0usize, |total, (_, bytes)| {
        total
            .checked_add(bytes.len())
            .context("WVP1 component length overflow")
    })?;
    let total_byte_length = header_byte_length
        .checked_add(component_byte_length)
        .context("WVP1 total length overflow")?;

    let mut flags = 0u8;
    if wvs1.is_some() {
        flags |= PACKAGE_FLAG_HAS_WVS1;
    }
    if artwork_base.is_some() {
        flags |= PACKAGE_FLAG_HAS_ARTWORK_BASE;
    }

    let mut output = Vec::with_capacity(total_byte_length);
    output.extend_from_slice(PACKAGE_MAGIC);
    output.push(PACKAGE_VERSION);
    output.push(flags);
    output.extend_from_slice(&section_count.to_be_bytes());
    output.extend_from_slice(
        &u32::try_from(header_byte_length)
            .context("WVP1 header length exceeds u32")?
            .to_be_bytes(),
    );
    output.extend_from_slice(
        &u64::try_from(total_byte_length)
            .context("WVP1 total length exceeds u64")?
            .to_be_bytes(),
    );
    output.extend_from_slice(&0u32.to_be_bytes());

    let mut byte_offset = header_byte_length;
    for (kind, bytes) in &sections {
        output.push(kind.wire_code());
        output.push(0);
        output.extend_from_slice(&0u16.to_be_bytes());
        output.extend_from_slice(
            &u64::try_from(byte_offset)
                .context("WVP1 section offset exceeds u64")?
                .to_be_bytes(),
        );
        output.extend_from_slice(
            &u64::try_from(bytes.len())
                .context("WVP1 section length exceeds u64")?
                .to_be_bytes(),
        );
        output.extend_from_slice(&Sha256::digest(bytes));
        byte_offset = byte_offset
            .checked_add(bytes.len())
            .context("WVP1 section end overflow")?;
    }
    debug_assert_eq!(output.len(), header_byte_length);

    let header_crc32 = package_header_crc32(&output)?;
    output[PACKAGE_HEADER_CRC32_OFFSET..PACKAGE_HEADER_CRC32_END]
        .copy_from_slice(&header_crc32.to_be_bytes());
    for (_, bytes) in sections {
        output.extend_from_slice(bytes);
    }
    debug_assert_eq!(output.len(), total_byte_length);

    parse_package(&output).context("encoded WVP1 package failed validation")?;
    Ok(output)
}

/// Recover exact record components (`WVR1`, `WVA1`, optional `WVS1`) from a
/// `576x576` picture-record PNG and package them without `ArtworkBase`.
pub fn encode_package_from_png(png: &[u8]) -> Result<Vec<u8>> {
    encode_package_from_png_inner(png, false)
}

/// Recover exact record components AND the stripped `576x576` `ArtworkBase`
/// canvas from a picture-record PNG so [`reconstruct_png_from_package`] can
/// reproduce the exact `576x576` pressed PNG pixel-for-pixel.
pub fn encode_package_from_png_with_artwork(png: &[u8]) -> Result<Vec<u8>> {
    encode_package_from_png_inner(png, true)
}

fn encode_package_from_png_inner(png: &[u8], include_artwork: bool) -> Result<Vec<u8>> {
    let decoded = record_decode::decode_record_png(png)
        .context("failed to decode picture-record PNG for WVP1")?;
    let (_, wvr1) =
        record_decode::decode_record_descriptor_bytes_from_png(png, Some(&decoded.record_profile))
            .context("failed to recover exact WVR1 descriptor")?;
    let wvs1 = if decoded.descriptor.bsc_pointer.is_some() {
        Some(
            record_sidecar::decode_record_png_sidecar_bytes(png, Some(&decoded.record_profile))
                .context("failed to recover exact WVS1 sidecar")?,
        )
    } else {
        None
    };

    let artwork_png = if include_artwork {
        let img = load_from_memory(png)
            .context("failed to decode record PNG for ArtworkBase")?
            .to_rgba8();
        let (width, height) = img.dimensions();
        if width as usize != record_core::DEFAULT_WIDTH
            || height as usize != record_core::DEFAULT_HEIGHT
        {
            bail!(
                "ArtworkBase requires a {}x{} canonical record raster, got {width}x{height}",
                record_core::DEFAULT_WIDTH,
                record_core::DEFAULT_HEIGHT
            );
        }
        let mut rgba = img.into_raw();
        let live_groove =
            live_groove_pixels(width as usize, height as usize, &decoded.descriptor)?;
        for (pixel, is_live) in live_groove.into_iter().enumerate() {
            if is_live {
                let idx = pixel * 4;
                rgba[idx..idx + 4].fill(0);
            }
        }
        Some(encode_rgba_png(
            width as usize,
            height as usize,
            &rgba,
            CompressionType::Best,
        )?)
    } else {
        None
    };

    encode_package_with_artwork(
        &wvr1,
        &decoded.chunk_stream.bytes,
        wvs1.as_deref(),
        artwork_png.as_deref(),
    )
}

/// Reconstructs the exact `576x576` pressed record PNG pixel-for-pixel from a
/// `WVP1` package carrying an `ARTWORK` (`ArtworkBase`) section.
pub fn reconstruct_png_from_package(package_bytes: &[u8]) -> Result<Vec<u8>> {
    let parsed = parse_package(package_bytes)?;
    let artwork_bytes = parsed
        .artwork_base()
        .context("WVP1 package has no ARTWORK section to reconstruct a 576x576 PNG")?;
    let img = load_from_memory(artwork_bytes)
        .context("failed to decode WVP1 ARTWORK PNG")?
        .to_rgba8();
    let (width_u32, height_u32) = img.dimensions();
    let width = width_u32 as usize;
    let height = height_u32 as usize;
    if width != record_core::DEFAULT_WIDTH || height != record_core::DEFAULT_HEIGHT {
        bail!(
            "WVP1 ARTWORK section must be {}x{}, got {width}x{height}",
            record_core::DEFAULT_WIDTH,
            record_core::DEFAULT_HEIGHT
        );
    }
    let mut rgba = img.into_raw();
    let descriptor = &parsed.record_descriptor;

    // 1. Repaint exact active groove pixels from WVA1.
    let mask = record_core::build_spiral_mask_at(
        width,
        height,
        descriptor.b_value(),
        &descriptor.spiral_family,
        &descriptor.record_profile,
        None,
        None,
        None,
        descriptor.spiral_clockwise,
        descriptor.lead_out_geometry_revision,
    )?;
    match descriptor.payload_encoding.as_str() {
        PAYLOAD_ENCODING_RGB => {
            let count = bytes2rgb::pixel_count_for_byte_length(parsed.wva1().len());
            if count > mask.ordered_pixel_indices.len() {
                bail!("WVA1 RGB stream exceeds spiral groove capacity");
            }
            let encoded = bytes2rgb::bytes_to_rgba(parsed.wva1());
            for (i, &pixel) in mask.ordered_pixel_indices.iter().take(count).enumerate() {
                let dst = pixel * 4;
                let src = i * 4;
                rgba[dst..dst + 4].copy_from_slice(&encoded[src..src + 4]);
            }
        }
        PAYLOAD_ENCODING_TONED_V3 => {
            let tf_desc = descriptor
                .tone_field
                .as_ref()
                .context("toned-v3 WVR1 descriptor is missing its ToneField")?;
            let field = record_groove::ToneField {
                grid_size: tf_desc.grid_size,
                bits_per_pixel: u32::from(tf_desc.bits_per_pixel),
                feedback_q8: tf_desc.feedback_q8,
                gap_lightness_q8: tf_desc.gap_lightness_q8,
                raw_8bit_cells: tf_desc.raw_8bit_cells,
                cells: tf_desc.cells.clone(),
                gap_switch_offsets: tf_desc.gap_switch_offsets.clone(),
            };
            let count = field.pixel_count(parsed.wva1().len());
            if count > mask.ordered_pixel_indices.len() {
                bail!("WVA1 toned-v3 stream exceeds spiral groove capacity");
            }
            let coords: Vec<(usize, usize)> = mask
                .ordered_pixel_indices
                .iter()
                .take(count)
                .map(|&px| (px % width, px / width))
                .collect();
            let encoded =
                record_groove::encode_toned_field(parsed.wva1(), &field, &coords, width, height)?;
            for (i, &pixel) in mask.ordered_pixel_indices.iter().take(count).enumerate() {
                let dst = pixel * 4;
                let src = i * 4;
                rgba[dst..dst + 4].copy_from_slice(&encoded[src..src + 4]);
            }
        }
        other => bail!("unsupported WVR1 payload encoding {other}"),
    }

    // 2. Repaint WVS1 sidecar (+ any Reed-Solomon carrier parity tail) if present.
    if let Some(wvs1) = parsed.wvs1() {
        let pointer_bytes = descriptor
            .bsc_pointer
            .as_deref()
            .context("WVP1 carries WVS1 without a WVR1 sidecar pointer")?;
        let pointer = decode_sidecar_header_pointer(pointer_bytes)?;
        let carrier_wire = encode_sidecar_carrier_wire_bytes(wvs1, pointer.fec_parity_len)?;
        let plan = build_sidecar_plan(
            width,
            height,
            descriptor,
            parsed.wvr1().len(),
            &pointer.carriers,
            pointer.seed,
            None,
        )?;
        paint_sidecar_bytes_into_plan(&mut rgba, width, height, &plan, &pointer.scheme, &carrier_wire)?;
    }

    // 3. Repaint WVR1 rim descriptor into lead-in (+ run-out trailer spill).
    let lead_in_indices = record_core::build_lead_in_spiral_indices(
        width,
        height,
        &descriptor.record_profile,
        None,
        None,
        None,
    )?;
    let trailer_indices = record_core::build_run_out_spiral_indices_at(
        width,
        height,
        descriptor.b_value(),
        &descriptor.spiral_family,
        &descriptor.record_profile,
        match descriptor.cut_inner_radius {
            0 => None,
            r => Some(i32::from(r)),
        },
        descriptor.spiral_clockwise,
        descriptor.lead_out_geometry_revision,
    )?;
    let lead_in_cap = metadata_byte_capacity_for_pixel_count(lead_in_indices.len());
    let head = parsed.wvr1().len().min(lead_in_cap);
    record_cut::descriptor::paint_metadata_bytes_in_place(
        &mut rgba,
        &lead_in_indices,
        &parsed.wvr1()[..head],
    );
    if head < parsed.wvr1().len() {
        record_cut::descriptor::paint_metadata_bytes_in_place(
            &mut rgba,
            &trailer_indices,
            &parsed.wvr1()[head..],
        );
    }

    encode_rgba_png(width, height, &rgba, CompressionType::Fast)
}

/// Parse and validate a complete `WVP1` package.
pub fn parse_package(bytes: &[u8]) -> Result<ParsedPackage<'_>> {
    if bytes.len() < PACKAGE_PREFIX_LENGTH {
        bail!("WVP1 package is too short");
    }
    if bytes.get(..4) != Some(PACKAGE_MAGIC.as_slice()) {
        bail!("WVP1 package magic is unsupported");
    }

    let version = bytes[4];
    if version != PACKAGE_VERSION {
        bail!("unsupported WVP1 version {version}");
    }
    let flags = bytes[5];
    if flags & !PACKAGE_KNOWN_FLAGS != 0 {
        bail!("WVP1 package contains unknown flags");
    }

    let section_count = read_u16be(bytes, 6, "WVP1 section count")? as usize;
    let has_wvs1 = flags & PACKAGE_FLAG_HAS_WVS1 != 0;
    let has_artwork = flags & PACKAGE_FLAG_HAS_ARTWORK_BASE != 0;

    let mut expected_kinds = vec![PackageSectionKind::Wvr1, PackageSectionKind::Wva1];
    if has_wvs1 {
        expected_kinds.push(PackageSectionKind::Wvs1);
    }
    if has_artwork {
        expected_kinds.push(PackageSectionKind::ArtworkBase);
    }
    if section_count != expected_kinds.len() {
        bail!(
            "WVP1 section count {section_count} does not match flags; expected {}",
            expected_kinds.len()
        );
    }

    let header_byte_length = usize::try_from(read_u32be(bytes, 8, "WVP1 header length")?)
        .context("WVP1 header length exceeds usize")?;
    let expected_header_byte_length = PACKAGE_PREFIX_LENGTH
        .checked_add(
            section_count
                .checked_mul(PACKAGE_DIRECTORY_ENTRY_LENGTH)
                .context("WVP1 directory length overflow")?,
        )
        .context("WVP1 header length overflow")?;
    if header_byte_length != expected_header_byte_length {
        bail!(
            "WVP1 header length {header_byte_length} is not canonical; expected {expected_header_byte_length}"
        );
    }
    if header_byte_length > bytes.len() {
        bail!("WVP1 header is truncated");
    }

    let total_byte_length = usize::try_from(read_u64be(bytes, 12, "WVP1 total length")?)
        .context("WVP1 total length exceeds usize")?;
    if total_byte_length != bytes.len() {
        bail!("WVP1 total length does not match byte stream length");
    }

    let stored_header_crc32 =
        read_u32be(bytes, PACKAGE_HEADER_CRC32_OFFSET, "WVP1 header CRC-32")?;
    let actual_header_crc32 = package_header_crc32(&bytes[..header_byte_length])?;
    if stored_header_crc32 != actual_header_crc32 {
        bail!("WVP1 header CRC-32 mismatch");
    }

    let mut sections = Vec::with_capacity(section_count);
    let mut expected_byte_offset = header_byte_length;

    for (index, expected_kind) in expected_kinds.iter().enumerate() {
        let directory_offset = PACKAGE_PREFIX_LENGTH + index * PACKAGE_DIRECTORY_ENTRY_LENGTH;
        let kind = PackageSectionKind::from_wire_code(bytes[directory_offset])?;
        if kind != *expected_kind {
            bail!(
                "WVP1 section {index} is {}; expected {}",
                kind.name(),
                expected_kind.name()
            );
        }
        if bytes[directory_offset + 1] != 0 {
            bail!("WVP1 section {index} flags must be 0");
        }
        if bytes[directory_offset + 2..directory_offset + 4] != [0, 0] {
            bail!("WVP1 section {index} reserved bytes must be 0");
        }

        let byte_offset = usize::try_from(read_u64be(
            bytes,
            directory_offset + 4,
            "WVP1 section offset",
        )?)
        .context("WVP1 section offset exceeds usize")?;
        let byte_length = usize::try_from(read_u64be(
            bytes,
            directory_offset + 12,
            "WVP1 section length",
        )?)
        .context("WVP1 section length exceeds usize")?;
        if byte_length == 0 {
            bail!("WVP1 section {index} must not be empty");
        }
        if byte_offset != expected_byte_offset {
            bail!(
                "WVP1 section {index} offset {byte_offset} is not canonical; expected {expected_byte_offset}"
            );
        }
        let section_end = byte_offset
            .checked_add(byte_length)
            .context("WVP1 section end overflow")?;
        if section_end > bytes.len() {
            bail!("WVP1 section {index} is truncated");
        }

        let stored_sha256: [u8; 32] = bytes
            [directory_offset + 20..directory_offset + PACKAGE_DIRECTORY_ENTRY_LENGTH]
            .try_into()
            .expect("WVP1 SHA-256 field length");
        let actual_sha256: [u8; 32] = Sha256::digest(&bytes[byte_offset..section_end]).into();
        if stored_sha256 != actual_sha256 {
            bail!("WVP1 {} section SHA-256 mismatch", kind.name());
        }

        sections.push(PackageSectionDescriptor {
            kind,
            byte_offset,
            byte_length,
            sha256: stored_sha256,
        });
        expected_byte_offset = section_end;
    }
    if expected_byte_offset != bytes.len() {
        bail!("WVP1 package contains trailing bytes");
    }

    let wvr1 = section_bytes(bytes, &sections, PackageSectionKind::Wvr1)
        .context("WVP1 package has no WVR1 section")?;
    let wva1 = section_bytes(bytes, &sections, PackageSectionKind::Wva1)
        .context("WVP1 package has no WVA1 section")?;
    let wvs1 = section_bytes(bytes, &sections, PackageSectionKind::Wvs1);
    let artwork_base = section_bytes(bytes, &sections, PackageSectionKind::ArtworkBase);
    let (record_descriptor, sidecar_validation) =
        validate_components(wvr1, wva1, wvs1, artwork_base)?;

    Ok(ParsedPackage {
        version,
        flags,
        header_byte_length,
        sections,
        record_descriptor,
        sidecar_validation,
        wvr1,
        wva1,
        wvs1,
        artwork_base,
    })
}

/// Validate `WVP1` and return a compact inspection model.
pub fn inspect_package(bytes: &[u8]) -> Result<PackageInspection> {
    let package = parse_package(bytes)?;
    let component_bytes: usize = package
        .sections
        .iter()
        .map(|section| section.byte_length)
        .sum();
    let descriptor = &package.record_descriptor;
    Ok(PackageInspection {
        format: "WVP1",
        version: package.version,
        flags: package.flags,
        header_byte_length: package.header_byte_length,
        total_byte_length: bytes.len(),
        container_overhead_bytes: bytes.len() - component_bytes,
        section_count: package.sections.len(),
        has_artwork_base: package.artwork_base().is_some(),
        sections: package
            .sections
            .iter()
            .map(|section| PackageSectionInspection {
                section_type: section.kind.wire_code(),
                name: section.kind.name(),
                byte_offset: section.byte_offset,
                byte_length: section.byte_length,
                sha256: hex(&section.sha256),
            })
            .collect(),
        descriptor: PackageDescriptorInspection {
            record_profile: descriptor.record_profile.clone(),
            stream_byte_length: descriptor.stream_byte_length,
            payload_encoding: descriptor.payload_encoding.clone(),
            title: descriptor.title.clone(),
            artist: descriptor.artist.clone(),
            catalog_number: descriptor.catalog_number.clone(),
            label: descriptor.label.clone(),
            artwork_credit: descriptor.artwork_credit.clone(),
            canonical_url: descriptor.canonical_url.clone(),
            copyright_year: descriptor.copyright_year,
            copyright_holder: descriptor.copyright_holder.clone(),
            has_sidecar_pointer: descriptor.bsc_pointer.is_some(),
        },
        sidecar_item_count: package
            .sidecar_validation
            .as_ref()
            .map(|validation| validation.item_count),
    })
}

fn validate_components(
    wvr1: &[u8],
    wva1: &[u8],
    wvs1: Option<&[u8]>,
    artwork_base: Option<&[u8]>,
) -> Result<(RecordDescriptor, Option<SidecarContainerValidation>)> {
    let descriptor = decode_record_descriptor_bytes(wvr1).context("invalid WVP1 WVR1 section")?;
    record_core::parse_record_stream(wva1).context("invalid WVP1 WVA1 section")?;
    if descriptor.stream_byte_length != wva1.len() {
        bail!(
            "WVR1 stream length {} does not match WVA1 byte length {}",
            descriptor.stream_byte_length,
            wva1.len()
        );
    }

    let sidecar_validation = match wvs1 {
        Some(sidecar_bytes) => {
            let validation =
                validate_sidecar_container(sidecar_bytes).context("invalid WVP1 WVS1 section")?;
            let pointer_bytes = descriptor
                .bsc_pointer
                .as_deref()
                .context("WVP1 contains WVS1 but WVR1 has no sidecar pointer")?;
            let pointer = decode_sidecar_header_pointer(pointer_bytes)
                .context("invalid WVR1 WVS1 pointer")?;
            if pointer.length != sidecar_bytes.len() {
                bail!(
                    "WVR1 sidecar length {} does not match WVS1 byte length {}",
                    pointer.length,
                    sidecar_bytes.len()
                );
            }
            let sidecar_sha256: [u8; 32] = Sha256::digest(sidecar_bytes).into();
            if pointer.sha256_bytes != sidecar_sha256 {
                bail!("WVR1 sidecar SHA-256 does not match WVS1 bytes");
            }
            Some(validation)
        }
        None => {
            if descriptor.bsc_pointer.is_some() {
                bail!("WVR1 has a sidecar pointer but WVP1 has no WVS1 section");
            }
            None
        }
    };

    if let Some(artwork) = artwork_base {
        if artwork.len() < 8 || &artwork[..8] != b"\x89PNG\r\n\x1a\n" {
            bail!("WVP1 ARTWORK section is not a PNG image");
        }
    }

    Ok((descriptor, sidecar_validation))
}

fn encode_rgba_png(
    width: usize,
    height: usize,
    rgba: &[u8],
    compression: CompressionType,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut out, compression, FilterType::Adaptive);
    encoder
        .write_image(rgba, width as u32, height as u32, ExtendedColorType::Rgba8)
        .context("failed to encode RGBA PNG")?;
    Ok(out)
}

fn section_bytes<'a>(
    package: &'a [u8],
    sections: &[PackageSectionDescriptor],
    kind: PackageSectionKind,
) -> Option<&'a [u8]> {
    let section = sections.iter().find(|section| section.kind == kind)?;
    Some(&package[section.byte_offset..section.byte_offset + section.byte_length])
}

fn package_header_crc32(header: &[u8]) -> Result<u32> {
    if header.len() < PACKAGE_PREFIX_LENGTH {
        bail!("WVP1 header is too short for CRC-32");
    }
    let mut checksum_bytes = header.to_vec();
    checksum_bytes[PACKAGE_HEADER_CRC32_OFFSET..PACKAGE_HEADER_CRC32_END].fill(0);
    Ok(record_core::crc32_ieee(&checksum_bytes))
}

fn read_u16be(bytes: &[u8], offset: usize, label: &str) -> Result<u16> {
    let end = offset.checked_add(2).context("u16 offset overflow")?;
    let value = bytes
        .get(offset..end)
        .with_context(|| format!("{label} is truncated"))?;
    Ok(u16::from_be_bytes(value.try_into().expect("u16 length")))
}

fn read_u32be(bytes: &[u8], offset: usize, label: &str) -> Result<u32> {
    let end = offset.checked_add(4).context("u32 offset overflow")?;
    let value = bytes
        .get(offset..end)
        .with_context(|| format!("{label} is truncated"))?;
    Ok(u32::from_be_bytes(value.try_into().expect("u32 length")))
}

fn read_u64be(bytes: &[u8], offset: usize, label: &str) -> Result<u64> {
    let end = offset.checked_add(8).context("u64 offset overflow")?;
    let value = bytes
        .get(offset..end)
        .with_context(|| format!("{label} is truncated"))?;
    Ok(u64::from_be_bytes(value.try_into().expect("u64 length")))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use record_cut::descriptor::{
        encode_record_descriptor_stream, paint_metadata_bytes_in_place, RecordDescriptorInput,
    };
    use record_cut::{
        encode_record_stream, PayloadDescriptorInput, PayloadEntryInput, RecordStreamInput,
        TrackInput,
    };
    use record_sidecar::{
        encode_sidecar_header_pointer, rewrite_record_png, SidecarCarrier, SidecarHeaderPointer,
        SIDECAR_DEFAULT_SEED, SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2,
    };

    fn wva1() -> Vec<u8> {
        let mut desc = PayloadDescriptorInput::from_container("OPUS");
        desc.sample_rate = Some(48_000);
        desc.channels = Some(2);
        desc.block_samples = Some(960);
        desc.output_samples = Some(960);
        desc.output_offset_samples = Some(0);
        encode_record_stream(
            &RecordStreamInput {
                payload_descriptors: vec![desc],
                tracks: vec![TrackInput {
                    title: "One".to_owned(),
                    first_revolution_index: None,
                    revolution_count: None,
                }],
                track_gaps: Vec::new(),
                nte1: None,
            },
            &[PayloadEntryInput::new(0, vec![1, 2, 3, 4, 5, 6, 7, 8])],
        )
        .unwrap()
    }

    fn wvs1() -> Vec<u8> {
        record_sidecar::build_sidecar_container_from_items_json(
            r#"[{"type":"json","codec":"deflate-raw","name":"credits.json","mime":"application/json","json":{"artist":"Test Artist"}}]"#,
        )
        .unwrap()
    }

    fn wvr1(wva1: &[u8], wvs1: Option<&[u8]>) -> Vec<u8> {
        let bsc_pointer = wvs1.map(|bytes| {
            let sha256_bytes: [u8; 32] = Sha256::digest(bytes).into();
            encode_sidecar_header_pointer(&SidecarHeaderPointer {
                scheme: SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2.to_owned(),
                carriers: vec![SidecarCarrier::Label],
                seed: SIDECAR_DEFAULT_SEED,
                length: bytes.len(),
                fec_parity_len: 0,
                sha256: String::new(),
                sha256_bytes,
            })
            .unwrap()
        });
        encode_record_descriptor_stream(
            0.5,
            &RecordDescriptorInput {
                record_profile: "single45".to_owned(),
                stream_byte_length: wva1.len(),
                payload_encoding: Some("rgb".to_owned()),
                title: Some("One".to_owned()),
                artist: Some("Artist".to_owned()),
                bsc_pointer,
                ..RecordDescriptorInput::default()
            },
            usize::MAX,
        )
        .unwrap()
    }

    #[test]
    fn package_with_sidecar_round_trips_exact_sections() {
        let stream = wva1();
        let sidecar = wvs1();
        let descriptor = wvr1(&stream, Some(&sidecar));
        let encoded = encode_package(&descriptor, &stream, Some(&sidecar)).unwrap();
        assert_eq!(&encoded[..4], b"WVP1");
        let parsed = parse_package(&encoded).unwrap();

        assert_eq!(parsed.wvr1(), descriptor);
        assert_eq!(parsed.wva1(), stream);
        assert_eq!(parsed.wvs1(), Some(sidecar.as_slice()));
        assert_eq!(parsed.header_byte_length, PACKAGE_OVERHEAD_WITH_WVS1);
        assert_eq!(
            encoded.len(),
            descriptor.len() + stream.len() + sidecar.len() + PACKAGE_OVERHEAD_WITH_WVS1
        );
        assert_eq!(
            inspect_package(&encoded).unwrap().container_overhead_bytes,
            PACKAGE_OVERHEAD_WITH_WVS1
        );
    }

    #[test]
    fn package_without_sidecar_round_trips_exact_sections() {
        let stream = wva1();
        let descriptor = wvr1(&stream, None);
        let encoded = encode_package(&descriptor, &stream, None).unwrap();
        let parsed = parse_package(&encoded).unwrap();

        assert_eq!(parsed.wvr1(), descriptor);
        assert_eq!(parsed.wva1(), stream);
        assert_eq!(parsed.wvs1(), None);
        assert_eq!(parsed.header_byte_length, PACKAGE_OVERHEAD_WITHOUT_WVS1);
    }

    #[test]
    fn package_with_artwork_base_reconstructs_exact_576x576_rgba_pixels() {
        let width = 576usize;
        let height = 576usize;
        let stream = wva1();
        let descriptor = wvr1(&stream, None);

        // Build a synthetic 576x576 pressed record PNG with distinctive background
        // and label artwork, painted WVA1 groove, painted WVR1 rim, and embedded WVS1.
        let mut rgba = vec![0u8; width * height * 4];
        for y in 0..height {
            for x in 0..width {
                let idx = (y * width + x) * 4;
                rgba[idx] = ((x * 7 + y * 3) & 0xFF) as u8;
                rgba[idx + 1] = ((x * 5 + y * 11) & 0xFF) as u8;
                rgba[idx + 2] = ((x * 13 + y * 2) & 0xFF) as u8;
                rgba[idx + 3] = 255;
            }
        }
        let mask = record_core::build_spiral_mask_at(
            width,
            height,
            0.5,
            &record_core::SpiralFamily::Archimedean,
            "single45",
            None,
            None,
            None,
            false,
            record_descriptor::LEAD_OUT_GEOMETRY_REVISION,
        )
        .unwrap();
        let audio_rgba = bytes2rgb::bytes_to_rgba(&stream);
        let count = bytes2rgb::pixel_count_for_byte_length(stream.len());
        for (i, &px) in mask.ordered_pixel_indices.iter().take(count).enumerate() {
            rgba[px * 4..px * 4 + 4].copy_from_slice(&audio_rgba[i * 4..i * 4 + 4]);
        }
        let lead_in =
            record_core::build_lead_in_spiral_indices(width, height, "single45", None, None, None)
                .unwrap();
        paint_metadata_bytes_in_place(&mut rgba, &lead_in, &descriptor);
        let base_png = encode_rgba_png(width, height, &rgba, CompressionType::Fast).unwrap();

        let (pressed_png, summary) = rewrite_record_png(
            &base_png,
            r#"{"sidecar":{"carriers":["leadIn","label"],"items":[{"type":"text","codec":"deflate-raw","name":"liner.txt","text":"Exact 576x576 WVP1 ArtworkBase round-trip test"}]}}"#,
            Some("single45"),
        )
        .unwrap();
        assert!(summary.fec_parity_bytes > 0);

        let wvp = encode_package_from_png_with_artwork(&pressed_png).unwrap();
        let inspection = inspect_package(&wvp).unwrap();
        assert!(inspection.has_artwork_base);
        assert_eq!(inspection.section_count, 4);

        let reconstructed_png = reconstruct_png_from_package(&wvp).unwrap();
        let orig_rgba = load_from_memory(&pressed_png).unwrap().to_rgba8().into_raw();
        let recon_rgba = load_from_memory(&reconstructed_png)
            .unwrap()
            .to_rgba8()
            .into_raw();
        assert_eq!(
            orig_rgba, recon_rgba,
            "reconstructed 576x576 RGBA buffer must match original pressed PNG pixel-for-pixel"
        );
    }

    #[test]
    fn package_rejects_changed_section_bytes() {
        let stream = wva1();
        let descriptor = wvr1(&stream, None);
        let mut encoded = encode_package(&descriptor, &stream, None).unwrap();
        let last = encoded.len() - 1;
        encoded[last] ^= 1;
        let error = parse_package(&encoded).unwrap_err();
        assert!(error.to_string().contains("SHA-256 mismatch"));
    }

    #[test]
    fn package_rejects_changed_header_bytes() {
        let stream = wva1();
        let descriptor = wvr1(&stream, None);
        let mut encoded = encode_package(&descriptor, &stream, None).unwrap();
        encoded[8] ^= 1;
        let error = parse_package(&encoded).unwrap_err();
        assert!(error.to_string().contains("header length"));
    }

    #[test]
    fn package_rejects_wrong_header_crc32() {
        let stream = wva1();
        let descriptor = wvr1(&stream, None);
        let mut encoded = encode_package(&descriptor, &stream, None).unwrap();
        encoded[PACKAGE_HEADER_CRC32_OFFSET] ^= 1;
        let error = parse_package(&encoded).unwrap_err();
        assert!(error.to_string().contains("header CRC-32 mismatch"));
    }

    #[test]
    fn package_rejects_sidecar_without_wvr1_pointer() {
        let stream = wva1();
        let descriptor = wvr1(&stream, None);
        let sidecar = wvs1();
        let error = encode_package(&descriptor, &stream, Some(&sidecar)).unwrap_err();
        assert!(error.to_string().contains("WVR1 has no sidecar pointer"));
    }

    #[test]
    fn package_rejects_wrong_wvr1_stream_length() {
        let stream = wva1();
        let other_stream = wva1();
        let descriptor = wvr1(&stream[..stream.len() - 1], None);
        let error = encode_package(&descriptor, &other_stream, None).unwrap_err();
        assert!(error
            .to_string()
            .contains("does not match WVA1 byte length"));
    }
}
