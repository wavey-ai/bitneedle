// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Canonical `WVR1` descriptor construction and 6-bpp metadata raster authoring.

pub mod encode;
pub mod raster;

pub use raster::{
    metadata_rgb_for_level, paint_metadata_bytes_in_place, paint_metadata_bytes_with,
    snap_channel_2bit, DEFAULT_METADATA_BASE_RGB,
};
pub use record_descriptor::{
    encode_signed_release_reference, metadata_level_from_rgb, METADATA_BITS_PER_PIXEL,
    METADATA_LEVELS,
};

pub use encode::{
    encode_additional_signatures, encode_record_descriptor_stream, optional_text,
    RecordDescriptorInput, RECORD_DESCRIPTOR_CREATOR_TEXT_LIMIT, RECORD_DESCRIPTOR_TEXT_LIMIT,
};
