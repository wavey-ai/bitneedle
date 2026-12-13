// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Public Wavey 1.0 `WVR1` rim descriptor wire-format, encoding, decoding,
//! self-healing Reed-Solomon FEC, and cryptographic commitment primitives.
//!
//! `WVR1` splits the rim descriptor into three regions:
//! 1. **32-byte Fixed Rim Prefix** (`b"WVR1"`, version `1`, flags, profile,
//!    groove mode, `core_len`, `trailer_len`, `audio_byte_len`, `base_pitch_q16`,
//!    `cut_inner_radius`, `fec_parity_len`, `silent_pitch_q16`, `prefix_crc32`).
//! 2. **Immutable Press Core** (`core_len` bytes, ascending tags `0x01..=0x07`
//!    with minimal LEB128 lengths + trailing `core_crc32`). Tags `0x01..=0x06`
//!    form the exact signed identity preimage (`descriptor_commitment`).
//! 3. **Post-Press Mutable Trailer** (`trailer_len` bytes, ascending tags
//!    `0x10..=0x12` + trailing `trailer_crc32`), carrying `WVS1` sidecar
//!    pointers, deferred ISRC/GTIN/chain-anchor registrations, and local cache
//!    bindings *outside* `descriptor_commitment` so post-press additions never
//!    create circular hash dependencies, followed by an optional interleaved
//!    systematic `GF(256)` Reed-Solomon parity tail (`fec_parity_len` bytes).

use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chacha20poly1305::aead::{Aead, KeyInit, Payload as AeadPayload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use record_core::fec::{encode_interleaved_rs_parity, repair_interleaved_rs_in_place};
use record_core::q16_spiral::{
    b_value_to_pitch_per_turn_q16, pitch_per_turn_q16_to_b_value, Q16_ONE,
};
use record_core::varuint::{decode_varuint, encode_varuint};
use record_core::{
    Nte1StreamHeader, PlaybackSpeed, SpiralFamily, VariPitchPlacement, VariPitchTuning,
    SPIRAL_FAMILY_LOUDNESS_VARI_PITCH_CODE, SPIRAL_FAMILY_VARI_PITCH_CODE,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::convert::TryInto;

pub const RECORD_DESCRIPTOR_MAGIC: &[u8; 4] = b"WVR1";
pub const RECORD_DESCRIPTOR_VERSION: u8 = 1;
pub const RECORD_DESCRIPTOR_PREFIX_LENGTH: usize = 32;

/// Default systematic interleaved `GF(256)` Reed-Solomon parity tail appended to
/// `WVR1` descriptors (`64 B` heals up to `32` unknown corrupted bytes = `42`
/// scratched 6-bpp rim pixels automatically).
pub const DEFAULT_WVR1_FEC_PARITY_BYTES: u16 = 64;

// WVR1 prefix flags (byte 5)
pub const WVR1_FLAG_CLOCKWISE: u8 = 0x01;
pub const WVR1_FLAG_ENCRYPTED: u8 = 0x02;
pub const WVR1_FLAG_HAS_SIDECAR: u8 = 0x04;
pub const WVR1_FLAG_HAS_DEFERRED: u8 = 0x08;
pub const WVR1_FLAG_HAS_FEC: u8 = 0x10;
pub const WVR1_KNOWN_FLAGS: u8 = WVR1_FLAG_CLOCKWISE
    | WVR1_FLAG_ENCRYPTED
    | WVR1_FLAG_HAS_SIDECAR
    | WVR1_FLAG_HAS_DEFERRED
    | WVR1_FLAG_HAS_FEC;

// WVR1 immutable core tags (0x01..=0x0F, strictly ascending)
pub const TAG_RELEASE_IDENTITY: u8 = 0x01;
pub const TAG_CREDITS: u8 = 0x02;
pub const TAG_SPIRAL_MODULATION: u8 = 0x03;
pub const TAG_TONE_FIELD: u8 = 0x04;
pub const TAG_SEEK_AND_WAVEFORM: u8 = 0x05;
pub const TAG_ENCRYPTION_PARAMS: u8 = 0x06;
pub const TAG_PRESS_ATTESTATION: u8 = 0x07;

// WVR1 post-press mutable trailer tags (0x10..=0x1F, strictly ascending)
pub const TAG_SIDECAR_POINTER: u8 = 0x10;
pub const TAG_REGISTRAR_DEFERRED: u8 = 0x11;
pub const TAG_LOCAL_CACHE_BINDING: u8 = 0x12;

/// Self-bootstrapping 2-2-2 RGB-LSB coding (6 bits per pixel) used on lead-in,
/// silent-groove, and run-out trailer bands.
pub const METADATA_BITS_PER_PIXEL: u32 = 6;
pub const METADATA_LEVELS: u32 = 1 << METADATA_BITS_PER_PIXEL;

#[inline]
pub fn metadata_level_from_rgb(r: u8, g: u8, b: u8) -> u32 {
    (u32::from(r & 3) << 4) | (u32::from(g & 3) << 2) | u32::from(b & 3)
}

/// Cryptographic signature algorithm agility codes in `WVR1` attestations.
pub const SIG_ALG_ED25519: u8 = 1;
pub const SIG_ALG_ED25519_ML_DSA_65: u8 = 2;

pub const SIGNED_RELEASE_REFERENCE_VERSION: u8 = 1;
pub const SIGNED_RELEASE_REFERENCE_HASH_LENGTH: usize = 32;
pub const SIGNED_RELEASE_REFERENCE_SIGNATURE_LENGTH: usize = 64;
pub const SIGNED_RELEASE_REFERENCE_MAX_KEY_ID_LENGTH: usize = u16::MAX as usize;

pub const CACHE_ENCRYPTION_DESCRIPTOR_VERSION: u8 = 1;
pub const CACHE_ENCRYPTION_ALGORITHM_XCHACHA20POLY1305: &str = "xchacha20-poly1305";
pub const CACHE_KEY_DERIVATION_HKDF_SHA256: &str = "hkdf-sha256";
pub const CACHE_ENCRYPTION_SECRET_LENGTH: usize = 32;
pub const CACHE_ENCRYPTION_RECORD_BINDING_HASH_LENGTH: usize = 32;
pub const CACHE_ENCRYPTION_NONCE_LENGTH: usize = 24;
pub const CACHE_ENCRYPTION_TAG_LENGTH: usize = 16;
pub const CACHE_ENCRYPTION_ENVELOPE_MAGIC: &[u8; 4] = b"WVC1";
pub const CACHE_ENCRYPTION_ENVELOPE_VERSION: u8 = 1;
pub const CACHE_ENCRYPTION_ENVELOPE_ALGORITHM_XCHACHA20POLY1305: u8 = 1;
pub const CACHE_ENCRYPTION_INFO: &[u8] = b"wavey-cache-encryption-v1";
pub const CACHE_ENCRYPTION_NONCE_INFO: &[u8] = b"wavey-cache-encryption-nonce-v1";
pub const CACHE_ENCRYPTION_AAD_DOMAIN: &[u8] = b"wavey-cache-encryption-aad-v1";
pub const CACHE_ENCRYPTION_NONCE_DOMAIN: &[u8] = b"wavey-cache-nonce-v1";

pub const RECORD_PROFILE_SINGLE45_CODE: u8 = 0;
pub const RECORD_PROFILE_LP_CODE: u8 = 1;
pub const RECORD_PROFILE_TEN_CODE: u8 = 2;
pub const RECORD_PROFILE_SINGLE45: &str = "single45";
pub const RECORD_PROFILE_LP: &str = "lp";
pub const RECORD_PROFILE_TEN: &str = "ten";

pub const RELEASE_ID_LENGTH: usize = 16;
pub const ISRC_LENGTH: usize = 12;
pub const ISWC_LENGTH: usize = 11;

/// Frozen IEC 60098 pressed dead-wax lead-out geometry revision (`4`).
pub const LEAD_OUT_GEOMETRY_REVISION_PRESSED: u8 = record_core::LEAD_OUT_REVISION_PRESSED;
pub const LEAD_OUT_GEOMETRY_REVISION: u8 = record_core::LEAD_OUT_REVISION;

pub const SILENT_GROOVE_ENCODING_UNPAINTED: u8 = 0;
pub const SILENT_GROOVE_ENCODING_GRAYSCALE_NIBBLE: u8 = 1;
pub const SILENT_GROOVE_ENCODING_TONED: u8 = 2;
pub const SILENT_GROOVE_CLAIM_FREE: Option<[u8; 4]> = None;

pub const PAYLOAD_ENCODING_RGB: &str = "rgb";
pub const PAYLOAD_ENCODING_TONED_V3: &str = "toned-v3";
pub const PAYLOAD_ENCODING_RGB_CODE: u8 = 0;
pub const PAYLOAD_ENCODING_TONED_V3_CODE: u8 = 1;

pub const TONE_FIELD_MAP_VERSION: u8 = 1;
const TONE_FIELD_FLAG_RAW_8BIT: u8 = 0x01;
pub const TONED_MIN_BITS_PER_PIXEL: u8 = 1;
pub const TONED_MAX_BITS_PER_PIXEL: u8 = 24;

// ---------------------------------------------------------------------------
// Local Cache Binding (`WVC1`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheEncryptionAlgorithm {
    #[serde(rename = "xchacha20-poly1305")]
    XChaCha20Poly1305,
}

impl CacheEncryptionAlgorithm {
    pub fn wire_code(self) -> u8 {
        match self {
            Self::XChaCha20Poly1305 => CACHE_ENCRYPTION_ENVELOPE_ALGORITHM_XCHACHA20POLY1305,
        }
    }

    pub fn from_wire_code(code: u8) -> Result<Self> {
        match code {
            CACHE_ENCRYPTION_ENVELOPE_ALGORITHM_XCHACHA20POLY1305 => Ok(Self::XChaCha20Poly1305),
            _ => bail!("unsupported cache encryption algorithm code {code}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheKeyDerivation {
    #[serde(rename = "hkdf-sha256")]
    HkdfSha256,
}

impl CacheKeyDerivation {
    pub fn wire_code(self) -> u8 {
        match self {
            Self::HkdfSha256 => 1,
        }
    }

    pub fn from_wire_code(code: u8) -> Result<Self> {
        match code {
            1 => Ok(Self::HkdfSha256),
            _ => bail!("unsupported cache key derivation code {code}"),
        }
    }
}

fn serialize_secret_base64url<S>(secret: &Vec<u8>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(&URL_SAFE_NO_PAD.encode(secret))
}

fn deserialize_secret_base64url<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let text = String::deserialize(deserializer)?;
    URL_SAFE_NO_PAD
        .decode(text.as_bytes())
        .map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheEncryptionDescriptor {
    pub version: u8,
    pub algorithm: CacheEncryptionAlgorithm,
    pub key_derivation: CacheKeyDerivation,
    #[serde(
        serialize_with = "serialize_secret_base64url",
        deserialize_with = "deserialize_secret_base64url"
    )]
    pub secret: Vec<u8>,
}

impl CacheEncryptionDescriptor {
    pub fn validate(&self) -> Result<()> {
        if self.version != CACHE_ENCRYPTION_DESCRIPTOR_VERSION {
            bail!(
                "unsupported cache encryption descriptor version: {}",
                self.version
            );
        }
        if self.secret.len() != CACHE_ENCRYPTION_SECRET_LENGTH {
            bail!(
                "cache encryption secret must be exactly {} bytes",
                CACHE_ENCRYPTION_SECRET_LENGTH
            );
        }
        Ok(())
    }

    pub fn secret(&self) -> &[u8] {
        self.secret.as_slice()
    }

    pub fn from_secret_base64url(secret: &str) -> Result<Self> {
        let secret = URL_SAFE_NO_PAD
            .decode(secret.as_bytes())
            .context("cache encryption secret is not valid base64url")?;
        let descriptor = Self {
            version: CACHE_ENCRYPTION_DESCRIPTOR_VERSION,
            algorithm: CacheEncryptionAlgorithm::XChaCha20Poly1305,
            key_derivation: CacheKeyDerivation::HkdfSha256,
            secret,
        };
        descriptor.validate()?;
        Ok(descriptor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheEncryptionContext {
    pub protocol_version: u8,
    pub cache_format_version: u8,
    pub cache_store_name: String,
    pub cache_key: String,
    pub chunk_index: u64,
    pub packet_offset: u64,
    pub plaintext_length: usize,
    pub codec_identifier: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEncryptionEnvelope {
    pub version: u8,
    pub algorithm: u8,
    pub flags: u16,
    pub record_binding_hash: [u8; CACHE_ENCRYPTION_RECORD_BINDING_HASH_LENGTH],
    pub chunk_index: u64,
    pub packet_offset: u64,
    pub plaintext_length: u32,
    pub nonce: [u8; CACHE_ENCRYPTION_NONCE_LENGTH],
    pub ciphertext: Vec<u8>,
}

impl CacheEncryptionEnvelope {
    pub const HEADER_LENGTH: usize = 4
        + 1
        + 1
        + 2
        + CACHE_ENCRYPTION_RECORD_BINDING_HASH_LENGTH
        + 8
        + 8
        + 4
        + CACHE_ENCRYPTION_NONCE_LENGTH;

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < Self::HEADER_LENGTH + CACHE_ENCRYPTION_TAG_LENGTH {
            bail!("invalid WVC1 envelope: truncated header or ciphertext");
        }
        if bytes.get(0..4) != Some(CACHE_ENCRYPTION_ENVELOPE_MAGIC.as_slice()) {
            bail!("invalid WVC1 envelope: magic mismatch");
        }
        let version = bytes[4];
        if version != CACHE_ENCRYPTION_ENVELOPE_VERSION {
            bail!("unsupported WVC1 envelope version {version}");
        }
        let algorithm = bytes[5];
        if algorithm != CACHE_ENCRYPTION_ENVELOPE_ALGORITHM_XCHACHA20POLY1305 {
            bail!("unsupported WVC1 envelope algorithm {algorithm}");
        }

        let flags = u16::from_be_bytes(bytes[6..8].try_into().expect("slice length"));
        let record_binding_hash = bytes[8..40].try_into().expect("slice length");
        let chunk_index = u64::from_be_bytes(bytes[40..48].try_into().expect("slice length"));
        let packet_offset = u64::from_be_bytes(bytes[48..56].try_into().expect("slice length"));
        let plaintext_length = u32::from_be_bytes(bytes[56..60].try_into().expect("slice length"));
        let nonce = bytes[60..84].try_into().expect("slice length");
        let ciphertext = bytes[84..].to_vec();

        if plaintext_length == 0 {
            bail!("invalid WVC1 envelope: empty plaintext length");
        }
        let expected_ciphertext_len = usize::try_from(plaintext_length)
            .ok()
            .and_then(|len| len.checked_add(CACHE_ENCRYPTION_TAG_LENGTH))
            .context("invalid WVC1 envelope: plaintext length overflows usize")?;
        if ciphertext.len() != expected_ciphertext_len {
            bail!("invalid WVC1 envelope: ciphertext length mismatch");
        }

        Ok(Self {
            version,
            algorithm,
            flags,
            record_binding_hash,
            chunk_index,
            packet_offset,
            plaintext_length,
            nonce,
            ciphertext,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.version != CACHE_ENCRYPTION_ENVELOPE_VERSION {
            bail!("unsupported WVC1 envelope version {}", self.version);
        }
        if self.algorithm != CACHE_ENCRYPTION_ENVELOPE_ALGORITHM_XCHACHA20POLY1305 {
            bail!("unsupported WVC1 envelope algorithm {}", self.algorithm);
        }
        if self.plaintext_length == 0 {
            bail!("invalid WVC1 envelope: empty plaintext length");
        }
        let expected_ciphertext_len = usize::try_from(self.plaintext_length)
            .ok()
            .and_then(|len| len.checked_add(CACHE_ENCRYPTION_TAG_LENGTH))
            .context("invalid WVC1 envelope: plaintext length overflows usize")?;
        if self.ciphertext.len() != expected_ciphertext_len {
            bail!("invalid WVC1 envelope: ciphertext length mismatch");
        }

        let mut out = Vec::with_capacity(Self::HEADER_LENGTH + self.ciphertext.len());
        out.extend_from_slice(CACHE_ENCRYPTION_ENVELOPE_MAGIC);
        out.push(self.version);
        out.push(self.algorithm);
        out.extend_from_slice(&self.flags.to_be_bytes());
        out.extend_from_slice(&self.record_binding_hash);
        out.extend_from_slice(&self.chunk_index.to_be_bytes());
        out.extend_from_slice(&self.packet_offset.to_be_bytes());
        out.extend_from_slice(&self.plaintext_length.to_be_bytes());
        out.extend_from_slice(&self.nonce);
        out.extend_from_slice(&self.ciphertext);
        Ok(out)
    }
}

pub fn encode_cache_encryption_descriptor(
    cache_encryption: &CacheEncryptionDescriptor,
) -> Result<Vec<u8>> {
    cache_encryption.validate()?;
    let mut out = Vec::with_capacity(4 + CACHE_ENCRYPTION_SECRET_LENGTH);
    out.push(cache_encryption.version);
    out.push(cache_encryption.algorithm.wire_code());
    out.push(cache_encryption.key_derivation.wire_code());
    out.push(
        u8::try_from(cache_encryption.secret.len())
            .context("cache encryption secret exceeds u8")?,
    );
    out.extend_from_slice(cache_encryption.secret());
    Ok(out)
}

pub fn decode_cache_encryption_descriptor(bytes: &[u8]) -> Result<CacheEncryptionDescriptor> {
    if bytes.len() < 4 {
        bail!("cache encryption descriptor is truncated");
    }
    let version = bytes[0];
    let algorithm = CacheEncryptionAlgorithm::from_wire_code(bytes[1])?;
    let key_derivation = CacheKeyDerivation::from_wire_code(bytes[2])?;
    let secret_len = usize::from(bytes[3]);
    let secret = bytes[4..].to_vec();
    if secret_len != secret.len() {
        bail!("cache encryption secret length mismatch");
    }
    let descriptor = CacheEncryptionDescriptor {
        version,
        algorithm,
        key_derivation,
        secret,
    };
    descriptor.validate()?;
    Ok(descriptor)
}

/// Cache binding hash equals the immutable `WVR1` `descriptor_commitment`,
/// bound with domain tag `"wavey.record.cache-binding.v1\0"`.
pub fn cache_encryption_record_binding_hash(
    descriptor: &RecordDescriptor,
) -> Result<[u8; CACHE_ENCRYPTION_RECORD_BINDING_HASH_LENGTH]> {
    let mut hasher = Sha256::new();
    hasher.update(b"wavey.record.cache-binding.v1\0");
    hasher.update(descriptor_commitment(descriptor)?);
    Ok(hasher.finalize().into())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        out.push(HEX_DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn cache_encryption_record_binding_hash_hex(descriptor: &RecordDescriptor) -> Result<String> {
    Ok(hex_encode(&cache_encryption_record_binding_hash(descriptor)?))
}

pub fn derive_cache_encryption_key(descriptor: &RecordDescriptor) -> Result<[u8; 32]> {
    let cache_encryption = descriptor
        .cache_encryption
        .as_ref()
        .context("record descriptor is missing cache encryption descriptor")?;
    cache_encryption.validate()?;
    let salt = cache_encryption_record_binding_hash(descriptor)?;
    Ok(hkdf_sha256_32(
        &salt,
        cache_encryption.secret(),
        CACHE_ENCRYPTION_INFO,
    ))
}

pub fn derive_cache_nonce_key(descriptor: &RecordDescriptor) -> Result<[u8; 32]> {
    let cache_encryption = descriptor
        .cache_encryption
        .as_ref()
        .context("record descriptor is missing cache encryption descriptor")?;
    cache_encryption.validate()?;
    let salt = cache_encryption_record_binding_hash(descriptor)?;
    Ok(hkdf_sha256_32(
        &salt,
        cache_encryption.secret(),
        CACHE_ENCRYPTION_NONCE_INFO,
    ))
}

pub fn derive_cache_encryption_key_hex(descriptor: &RecordDescriptor) -> Result<String> {
    Ok(hex_encode(&derive_cache_encryption_key(descriptor)?))
}

pub fn derive_cache_nonce_key_hex(descriptor: &RecordDescriptor) -> Result<String> {
    Ok(hex_encode(&derive_cache_nonce_key(descriptor)?))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed: [u8; 32] = Sha256::digest(key).into();
        key_block[..hashed.len()].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner_pad = [0u8; BLOCK_SIZE];
    let mut outer_pad = [0u8; BLOCK_SIZE];
    for index in 0..BLOCK_SIZE {
        inner_pad[index] = key_block[index] ^ 0x36;
        outer_pad[index] = key_block[index] ^ 0x5c;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_digest);
    outer.finalize().into()
}

fn hkdf_sha256_32(salt: &[u8], ikm: &[u8], info: &[u8]) -> [u8; 32] {
    let prk = hmac_sha256(salt, ikm);
    let mut okm_input = Vec::with_capacity(info.len() + 1);
    okm_input.extend_from_slice(info);
    okm_input.push(1);
    hmac_sha256(&prk, &okm_input)
}

fn push_len_prefixed_str_u32(out: &mut Vec<u8>, tag: u8, s: &str) {
    out.push(tag);
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn derive_cache_nonce(
    nonce_key: &[u8; 32],
    context: &CacheEncryptionContext,
    plaintext: &[u8],
) -> [u8; CACHE_ENCRYPTION_NONCE_LENGTH] {
    let plaintext_hash: [u8; 32] = Sha256::digest(plaintext).into();
    let mut input =
        Vec::with_capacity(CACHE_ENCRYPTION_NONCE_DOMAIN.len() + 32 + context.cache_key.len() + 24);
    input.extend_from_slice(CACHE_ENCRYPTION_NONCE_DOMAIN);
    input.extend_from_slice(&plaintext_hash);
    push_len_prefixed_str_u32(&mut input, 1, &context.cache_key);
    input.extend_from_slice(&context.chunk_index.to_be_bytes());
    input.extend_from_slice(&context.packet_offset.to_be_bytes());
    let mac = hmac_sha256(nonce_key, &input);
    let mut nonce = [0u8; CACHE_ENCRYPTION_NONCE_LENGTH];
    nonce.copy_from_slice(&mac[..CACHE_ENCRYPTION_NONCE_LENGTH]);
    nonce
}

pub fn cache_encryption_aad(
    descriptor: &RecordDescriptor,
    context: &CacheEncryptionContext,
) -> Result<Vec<u8>> {
    let binding_hash = cache_encryption_record_binding_hash(descriptor)?;
    let mut out = Vec::new();
    out.extend_from_slice(CACHE_ENCRYPTION_AAD_DOMAIN);
    out.push(context.protocol_version);
    out.push(context.cache_format_version);
    out.extend_from_slice(&binding_hash);
    push_len_prefixed_str_u32(&mut out, 1, &context.cache_store_name);
    push_len_prefixed_str_u32(&mut out, 2, &context.cache_key);
    out.extend_from_slice(&context.chunk_index.to_be_bytes());
    out.extend_from_slice(&context.packet_offset.to_be_bytes());
    out.extend_from_slice(
        &u64::try_from(context.plaintext_length)
            .context("plaintext length exceeds u64")?
            .to_be_bytes(),
    );
    push_len_prefixed_str_u32(&mut out, 3, &context.codec_identifier);
    Ok(out)
}

pub fn encrypt_cache_envelope(
    descriptor: &RecordDescriptor,
    context: &CacheEncryptionContext,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    if plaintext.is_empty() {
        bail!("cache plaintext must not be empty");
    }
    if plaintext.len() != context.plaintext_length {
        bail!("cache plaintext length mismatch");
    }
    if !descriptor
        .cache_encryption
        .as_ref()
        .is_some_and(|value| value.validate().is_ok())
    {
        return Err(anyhow::anyhow!(
            "record descriptor is missing a valid cache encryption descriptor"
        ));
    }

    let key = derive_cache_encryption_key(descriptor)?;
    let nonce_key = derive_cache_nonce_key(descriptor)?;
    let nonce = derive_cache_nonce(&nonce_key, context, plaintext);
    let aad = cache_encryption_aad(descriptor, context)?;
    let ciphertext = XChaCha20Poly1305::new(Key::from_slice(&key))
        .encrypt(
            XNonce::from_slice(&nonce),
            AeadPayload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("failed to encrypt cache payload"))?;

    let envelope = CacheEncryptionEnvelope {
        version: CACHE_ENCRYPTION_ENVELOPE_VERSION,
        algorithm: CACHE_ENCRYPTION_ENVELOPE_ALGORITHM_XCHACHA20POLY1305,
        flags: 0,
        record_binding_hash: cache_encryption_record_binding_hash(descriptor)?,
        chunk_index: context.chunk_index,
        packet_offset: context.packet_offset,
        plaintext_length: u32::try_from(plaintext.len()).context("plaintext length exceeds u32")?,
        nonce,
        ciphertext,
    };
    envelope.encode()
}

pub fn decrypt_cache_envelope(
    descriptor: &RecordDescriptor,
    context: &CacheEncryptionContext,
    envelope_bytes: &[u8],
) -> Result<Vec<u8>> {
    let envelope = CacheEncryptionEnvelope::parse(envelope_bytes)?;
    let expected_binding_hash = cache_encryption_record_binding_hash(descriptor)?;
    if envelope.record_binding_hash != expected_binding_hash {
        bail!("record binding hash mismatch");
    }
    let mut resolved_context = context.clone();
    resolved_context.chunk_index = envelope.chunk_index;
    resolved_context.packet_offset = envelope.packet_offset;
    resolved_context.plaintext_length = envelope.plaintext_length as usize;
    let key = derive_cache_encryption_key(descriptor)?;
    let aad = cache_encryption_aad(descriptor, &resolved_context)?;
    XChaCha20Poly1305::new(Key::from_slice(&key))
        .decrypt(
            XNonce::from_slice(&envelope.nonce),
            AeadPayload {
                msg: &envelope.ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("cache authentication failed"))
}

// ---------------------------------------------------------------------------
// Agile Cryptographic Attestations & Seek / Encryption Descriptors
// ---------------------------------------------------------------------------

/// Cryptographic attestation over a Wavey 1.0 press or deferred commitment.
///
/// Supports algorithm agility:
/// - `sig_alg == 1` (`SIG_ALG_ED25519`): 64-byte inline Ed25519 signature.
/// - `sig_alg == 2` (`SIG_ALG_ED25519_ML_DSA_65`): 64-byte inline Ed25519
///   signature + 32-byte `pq_signature_sha256` binding the `3,309`-byte
///   `ML-DSA-65` post-quantum signature tail stored in `WVS1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedReleaseReference {
    pub version: u8,
    #[serde(default = "default_sig_alg")]
    pub sig_alg: u8,
    pub release_commitment_sha256: [u8; SIGNED_RELEASE_REFERENCE_HASH_LENGTH],
    pub key_id: Vec<u8>,
    pub signature: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pq_signature_sha256: Option<[u8; 32]>,
}

const fn default_sig_alg() -> u8 {
    SIG_ALG_ED25519
}

impl SignedReleaseReference {
    pub fn ed25519(
        release_commitment_sha256: [u8; 32],
        key_id: Vec<u8>,
        signature: Vec<u8>,
    ) -> Self {
        Self {
            version: SIGNED_RELEASE_REFERENCE_VERSION,
            sig_alg: SIG_ALG_ED25519,
            release_commitment_sha256,
            key_id,
            signature,
            pq_signature_sha256: None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != SIGNED_RELEASE_REFERENCE_VERSION && self.version != 2 {
            bail!(
                "unsupported signed release reference version: {}",
                self.version
            );
        }
        if !matches!(self.sig_alg, SIG_ALG_ED25519 | SIG_ALG_ED25519_ML_DSA_65) {
            bail!("unsupported signature algorithm code {}", self.sig_alg);
        }
        if self.key_id.is_empty() {
            bail!("signature key ID must not be empty");
        }
        if self.key_id.len() > SIGNED_RELEASE_REFERENCE_MAX_KEY_ID_LENGTH {
            bail!("signature key ID exceeds u16 length limit");
        }
        if self.signature.len() != SIGNED_RELEASE_REFERENCE_SIGNATURE_LENGTH {
            bail!(
                "inline Ed25519 signature must be exactly {SIGNED_RELEASE_REFERENCE_SIGNATURE_LENGTH} bytes"
            );
        }
        match (self.sig_alg, self.pq_signature_sha256.is_some()) {
            (SIG_ALG_ED25519, true) => {
                bail!("Ed25519-only attestation must not carry pq_signature_sha256")
            }
            (SIG_ALG_ED25519_ML_DSA_65, false) => {
                bail!("hybrid Ed25519 + ML-DSA-65 attestation requires pq_signature_sha256")
            }
            _ => {}
        }
        Ok(())
    }
}

pub fn encode_signed_release_reference(reference: &SignedReleaseReference) -> Result<Vec<u8>> {
    reference.validate()?;
    let mut out = Vec::with_capacity(110);
    out.push(SIGNED_RELEASE_REFERENCE_VERSION);
    out.push(reference.sig_alg);
    out.extend_from_slice(&reference.release_commitment_sha256);
    encode_varuint(&mut out, reference.key_id.len() as u64);
    out.extend_from_slice(&reference.key_id);
    out.extend_from_slice(&reference.signature);
    if let Some(pq_hash) = &reference.pq_signature_sha256 {
        out.extend_from_slice(pq_hash);
    }
    Ok(out)
}

pub fn decode_signed_release_reference(bytes: &[u8]) -> Result<SignedReleaseReference> {
    let mut cursor = ByteCursor::new(bytes);
    let version = cursor.read_u8("signed release reference version")?;
    let sig_alg = cursor.read_u8("signature algorithm")?;
    let release_commitment_sha256 = cursor
        .read_bytes(
            SIGNED_RELEASE_REFERENCE_HASH_LENGTH,
            "release commitment SHA-256",
        )?
        .try_into()
        .expect("length checked");
    let key_id_len = usize::try_from(cursor.read_varuint("signature key ID length")?)
        .context("key ID length overflow")?;
    let key_id = cursor.read_bytes(key_id_len, "signature key ID")?.to_vec();
    let signature = cursor
        .read_bytes(SIGNED_RELEASE_REFERENCE_SIGNATURE_LENGTH, "signature")?
        .to_vec();
    let pq_signature_sha256 = if sig_alg == SIG_ALG_ED25519_ML_DSA_65 {
        Some(
            cursor
                .read_bytes(32, "ML-DSA-65 signature SHA-256")?
                .try_into()
                .expect("length checked"),
        )
    } else {
        None
    };

    if cursor.remaining() != 0 {
        bail!(
            "signed release reference contains {} trailing bytes",
            cursor.remaining()
        );
    }
    let reference = SignedReleaseReference {
        version,
        sig_alg,
        release_commitment_sha256,
        key_id,
        signature,
        pq_signature_sha256,
    };
    reference.validate()?;
    Ok(reference)
}

/// Compact needle-drop seek checkpoint carried in `WVR1` tag `0x05`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeekCheckpoint {
    pub sample_pts: u64,
    pub byte_offset: u32,
    /// Groove radius in `Q9.7` pixels (`radius_px * 128`, `0..=511.99 px`).
    pub radius_q7: u16,
}

/// Stream-level `NTE1` encryption metadata carried in `WVR1` tag `0x06`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wvr1EncryptionParams {
    pub nte1: Nte1StreamHeader,
    pub key_id: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SilentGrooveExtent {
    pub outer_radius: u16,
    pub inner_radius: u16,
    pub pixel_capacity: u32,
    pub encoding: u8,
    pub byte_capacity: u32,
    #[serde(default)]
    pub claim: Option<[u8; 4]>,
    #[serde(default)]
    pub claimed_byte_length: u32,
}

impl SilentGrooveExtent {
    pub fn is_free(&self) -> bool {
        self.claim.is_none()
    }

    pub fn free_byte_capacity(&self) -> u32 {
        self.byte_capacity.saturating_sub(self.claimed_byte_length)
    }
}

pub fn decode_silent_groove_extent(payload: &[u8]) -> Result<SilentGrooveExtent> {
    const FREE_LENGTH: usize = 13;
    const CLAIMED_LENGTH: usize = 21;

    if payload.len() < FREE_LENGTH {
        bail!("silent_groove extent segment is too short");
    }
    let outer_radius = u16::from_be_bytes(payload[0..2].try_into().expect("slice length"));
    let inner_radius = u16::from_be_bytes(payload[2..4].try_into().expect("slice length"));
    if inner_radius >= outer_radius {
        bail!("silent_groove extent inner radius is not inside its outer radius");
    }
    let pixel_capacity = u32::from_be_bytes(payload[4..8].try_into().expect("slice length"));
    let encoding = payload[8];
    let byte_capacity = u32::from_be_bytes(payload[9..13].try_into().expect("slice length"));

    let (claim, claimed_byte_length) = if payload.len() >= CLAIMED_LENGTH {
        let tag: [u8; 4] = payload[13..17].try_into().expect("slice length");
        let used = u32::from_be_bytes(payload[17..21].try_into().expect("slice length"));
        if used > byte_capacity {
            bail!("silent_groove claim is longer than the band it claims");
        }
        if tag == [0, 0, 0, 0] {
            bail!("silent_groove claim tag is empty");
        }
        (Some(tag), used)
    } else {
        (None, 0)
    };

    Ok(SilentGrooveExtent {
        outer_radius,
        inner_radius,
        pixel_capacity,
        encoding,
        byte_capacity,
        claim,
        claimed_byte_length,
    })
}

pub fn encode_silent_groove_extent(extent: &SilentGrooveExtent) -> Result<Vec<u8>> {
    if extent.inner_radius >= extent.outer_radius {
        bail!("silent_groove extent inner radius is not inside its outer radius");
    }
    if extent.claimed_byte_length > extent.byte_capacity {
        bail!("silent_groove claim is longer than the band it claims");
    }
    let mut bytes = Vec::with_capacity(21);
    bytes.extend_from_slice(&extent.outer_radius.to_be_bytes());
    bytes.extend_from_slice(&extent.inner_radius.to_be_bytes());
    bytes.extend_from_slice(&extent.pixel_capacity.to_be_bytes());
    bytes.push(extent.encoding);
    bytes.extend_from_slice(&extent.byte_capacity.to_be_bytes());

    if let Some(tag) = extent.claim {
        if tag == [0, 0, 0, 0] {
            bail!("silent_groove claim tag is empty");
        }
        bytes.extend_from_slice(&tag);
        bytes.extend_from_slice(&extent.claimed_byte_length.to_be_bytes());
    } else if extent.claimed_byte_length != 0 {
        bail!("silent_groove extent has claimed bytes but no claim");
    }
    Ok(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideTopology {
    pub side: String,
    pub disc_number: u8,
    pub disc_count: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_id: Option<[u8; RELEASE_ID_LENGTH]>,
}

/// Physical centre-hole mode. `SmallSpindle` (UK `7.24 mm` solid centre) is the
/// default across all three profiles; `LargeDink` (`38.1 mm` US 45 dink) and
/// `PushOutKnockout` are explicit options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CentreHoleKind {
    #[default]
    SmallSpindle = 0,
    LargeDink = 1,
    PushOutKnockout = 2,
    Solid = 3,
}

impl CentreHoleKind {
    pub fn wire_code(self) -> u8 {
        self as u8
    }

    pub fn from_wire_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(Self::SmallSpindle),
            1 => Ok(Self::LargeDink),
            2 => Ok(Self::PushOutKnockout),
            3 => Ok(Self::Solid),
            other => bail!("unsupported centre hole code {other}"),
        }
    }

    pub fn has_dink_cutout(self) -> bool {
        matches!(self, Self::LargeDink | Self::PushOutKnockout)
    }

    pub fn parse_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "small" | "smallspindle" | "small_spindle" | "small-spindle" | "spindle" | "uk" => {
                Ok(Self::SmallSpindle)
            }
            "dink" | "largedink" | "large_dink" | "large-dink" | "jukebox" => Ok(Self::LargeDink),
            "knockout" | "pushout" | "pushoutknockout" | "push_out_knockout"
            | "push-out-knockout" => Ok(Self::PushOutKnockout),
            "solid" | "unpunched" | "none" => Ok(Self::Solid),
            other => bail!("unsupported centre hole kind {other:?}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompositionCopyright {
    pub year: u16,
    pub holder: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackCredit {
    pub track_index: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackIsrc {
    #[serde(alias = "track_index")]
    pub track_index: u16,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackIswc {
    #[serde(alias = "track_index")]
    pub track_index: u16,
    pub code: String,
}

/// Standard DDEX / DSP parental and audio content advisory classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContentAdvisory {
    Clean = 1,
    Explicit = 2,
    Instrumental = 3,
}

impl ContentAdvisory {
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    pub fn from_wire_code(code: u8) -> Result<Option<Self>> {
        match code {
            0 => Ok(None),
            1 => Ok(Some(Self::Clean)),
            2 => Ok(Some(Self::Explicit)),
            3 => Ok(Some(Self::Instrumental)),
            other => bail!("unsupported content advisory code {other}"),
        }
    }

    pub fn parse_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "clean" | "non-explicit" | "nonexplicit" | "not-explicit" => Ok(Self::Clean),
            "explicit" => Ok(Self::Explicit),
            "instrumental" => Ok(Self::Instrumental),
            other => bail!("unsupported content advisory {other:?}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToneFieldDescriptor {
    pub grid_size: u8,
    pub bits_per_pixel: u8,
    pub feedback_q8: u8,
    pub gap_lightness_q8: u8,
    #[serde(default)]
    pub raw_8bit_cells: bool,
    pub cells: Vec<[u8; 3]>,
    #[serde(default)]
    pub gap_switch_offsets: Vec<usize>,
}

fn clockwise_by_default() -> bool {
    false
}

fn default_lead_out_revision() -> u8 {
    LEAD_OUT_GEOMETRY_REVISION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordDescriptor {
    pub version: u8,
    pub checksum_protected: bool,
    pub b_value_bits: u64,
    #[serde(default)]
    pub base_pitch_q16: u32,
    #[serde(default)]
    pub cut_inner_radius: u16,
    #[serde(default, alias = "leadOutBValueBits")]
    pub silent_groove_b_value_bits: u64,
    #[serde(default)]
    pub silent_pitch_q16: u32,
    #[serde(default)]
    pub fec_parity_len: u16,
    #[serde(default)]
    pub spiral_family: SpiralFamily,
    #[serde(default = "clockwise_by_default")]
    pub spiral_clockwise: bool,
    pub record_profile: String,
    pub stream_byte_length: usize,
    pub payload_encoding: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub release_id: Option<[u8; RELEASE_ID_LENGTH]>,
    pub catalog_number: Option<String>,
    pub label: Option<String>,
    pub artwork_credit: Option<String>,
    pub canonical_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    pub created_at: Option<u64>,
    pub copyright_year: Option<u16>,
    pub copyright_holder: Option<String>,
    pub signed_release_reference: Option<SignedReleaseReference>,
    /// Encoded `WVS1` sidecar pointer stored in post-press trailer tag `0x10`.
    #[serde(default, alias = "wvsPointer")]
    pub bsc_pointer: Option<Vec<u8>>,
    #[serde(default)]
    pub tone_field: Option<ToneFieldDescriptor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seek_points: Vec<SeekCheckpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform_overview: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption_params: Option<Wvr1EncryptionParams>,
    pub cache_encryption: Option<CacheEncryptionDescriptor>,
    pub chain_anchor: Option<Vec<u8>>,
    pub additional_signatures: Vec<SignedReleaseReference>,
    pub isrcs: Vec<TrackIsrc>,
    pub upc: Option<String>,
    pub deferred_attestation: Option<SignedReleaseReference>,
    #[serde(default = "default_lead_out_revision")]
    pub lead_out_geometry_revision: u8,
    #[serde(default)]
    pub run_out_tone: Option<[u8; 3]>,
    #[serde(default)]
    pub silent_groove: Option<SilentGrooveExtent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_speed: Option<PlaybackSpeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_rpm_centi: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_topology: Option<SideTopology>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub centre_hole: Option<CentreHoleKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition_copyright: Option<CompositionCopyright>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub track_credits: Vec<TrackCredit>,
    /// Press-time per-track ISO 3901 ISRCs carried in immutable core tag `0x02`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub press_isrcs: Vec<TrackIsrc>,
    /// Press-time GS1 GTIN / UPC-A / EAN-13 barcode carried in immutable core tag `0x02`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press_upc: Option<String>,
    /// Official street release date (`YYYY-MM-DD`, `YYYY-MM`, or `YYYY`) in tag `0x02`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    /// Per-track ISO 15707 composition ISWCs (`TNNNNNNNNNC`) in tag `0x02`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub iswcs: Vec<TrackIswc>,
    /// DSP content advisory (`Clean`, `Explicit`, `Instrumental`) in tag `0x02`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_advisory: Option<ContentAdvisory>,
    /// Primary editorial genre in tag `0x02`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    /// Primary audio/lyrics BCP-47 language tag (e.g. `"en"`, `"zxx"`) in tag `0x02`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

impl RecordDescriptor {
    pub fn resolved_base_pitch_q16(&self) -> u32 {
        if self.base_pitch_q16 > 0 {
            self.base_pitch_q16
        } else {
            b_value_to_pitch_per_turn_q16(f64::from_bits(self.b_value_bits))
        }
    }

    pub fn resolved_silent_pitch_q16(&self) -> u32 {
        if self.silent_pitch_q16 > 0 {
            self.silent_pitch_q16
        } else {
            let b = f64::from_bits(self.silent_groove_b_value_bits);
            if b.is_finite() && b > 0.0 {
                b_value_to_pitch_per_turn_q16(b)
            } else {
                0
            }
        }
    }

    pub fn b_value(&self) -> f64 {
        pitch_per_turn_q16_to_b_value(self.resolved_base_pitch_q16())
    }

    pub fn resolved_playback_speed(&self) -> Result<PlaybackSpeed> {
        if let Some(speed) = self.playback_speed {
            return Ok(speed);
        }
        if let Some(centi) = self.playback_rpm_centi {
            return Ok(match centi {
                4500 => PlaybackSpeed::Rpm45,
                3333 => PlaybackSpeed::Rpm33Third,
                7826 | 7800 => PlaybackSpeed::Rpm78,
                other => PlaybackSpeed::CustomMilliRpm(u32::from(other) * 10),
            });
        }
        PlaybackSpeed::default_for_profile(&self.record_profile)
    }

    pub fn playback_rpm(&self) -> Option<f64> {
        if let Some(speed) = self.playback_speed {
            return Some(speed.as_f64_rpm());
        }
        self.playback_rpm_centi.map(|centi| f64::from(centi) / 100.0)
    }

    pub fn resolved_centre_hole(&self) -> CentreHoleKind {
        self.centre_hole.unwrap_or(CentreHoleKind::SmallSpindle)
    }

    /// Returns press-time ISRCs when present, otherwise post-press deferred ISRCs.
    pub fn effective_isrcs(&self) -> &[TrackIsrc] {
        if !self.press_isrcs.is_empty() {
            &self.press_isrcs
        } else {
            &self.isrcs
        }
    }

    /// Returns the press-time GTIN/UPC/EAN barcode when present, otherwise any deferred barcode.
    pub fn effective_upc(&self) -> Option<&str> {
        self.press_upc.as_deref().or(self.upc.as_deref())
    }

    pub fn wvs_pointer(&self) -> Option<&[u8]> {
        self.bsc_pointer.as_deref()
    }

    pub fn cache_encryption(&self) -> Option<&CacheEncryptionDescriptor> {
        self.cache_encryption.as_ref()
    }

    pub fn validate_cache_encryption(&self) -> Result<()> {
        if let Some(cache_encryption) = self.cache_encryption.as_ref() {
            cache_encryption.validate()?;
        }
        Ok(())
    }
}

/// Decoded 32-byte `WVR1` rim prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescriptorPrefix {
    pub version: u8,
    pub flags: u8,
    pub profile_code: u8,
    pub groove_mode: u8,
    pub core_len: usize,
    pub trailer_len: usize,
    pub audio_byte_len: usize,
    pub base_pitch_q16: u32,
    pub cut_inner_radius: u16,
    pub fec_parity_len: usize,
    pub silent_pitch_q16: u32,
    pub prefix_crc32: u32,
}

impl DescriptorPrefix {
    pub fn payload_len(&self) -> usize {
        RECORD_DESCRIPTOR_PREFIX_LENGTH + self.core_len + self.trailer_len
    }

    pub fn total_wire_len(&self) -> usize {
        self.payload_len() + self.fec_parity_len
    }

    pub fn b_value(&self) -> f64 {
        pitch_per_turn_q16_to_b_value(self.base_pitch_q16)
    }

    pub fn spiral_clockwise(&self) -> bool {
        (self.flags & WVR1_FLAG_CLOCKWISE) != 0
    }
}

pub fn rpm_to_centi(rpm: f64) -> Result<u16> {
    if !(rpm.is_finite() && rpm > 0.0) {
        bail!("playback RPM must be finite and positive, got {rpm}");
    }
    let scaled = (rpm * 100.0).round();
    if !(1.0..=f64::from(u16::MAX)).contains(&scaled) {
        bail!("playback RPM {rpm} is out of representable centi-RPM range");
    }
    Ok(scaled as u16)
}

pub fn normalize_isrc(value: &str) -> Result<String> {
    let trimmed = value.trim();
    let stripped = if trimmed.len() >= 4 && trimmed[..4].eq_ignore_ascii_case("isrc") {
        trimmed[4..].trim_start_matches(':').trim()
    } else {
        trimmed
    };
    let code: String = stripped
        .chars()
        .filter(|character| !matches!(character, '-' | ' '))
        .collect::<String>()
        .to_ascii_uppercase();
    if code.len() != ISRC_LENGTH {
        bail!("ISRC must be {ISRC_LENGTH} characters, got {}", code.len());
    }
    let bytes = code.as_bytes();
    if !bytes[..2].iter().all(u8::is_ascii_alphabetic) {
        bail!("ISRC country code must be two letters");
    }
    if !bytes[2..5].iter().all(u8::is_ascii_alphanumeric) {
        bail!("ISRC registrant code must be three letters or digits");
    }
    if !bytes[5..].iter().all(u8::is_ascii_digit) {
        bail!("ISRC year and designation must be seven digits");
    }
    Ok(code)
}

pub fn format_isrc(value: &str) -> Result<String> {
    let code = normalize_isrc(value)?;
    Ok(format!(
        "{}-{}-{}-{}",
        &code[0..2],
        &code[2..5],
        &code[5..7],
        &code[7..12]
    ))
}

/// Validates and normalizes an ISO 15707 ISWC (`T-NNN.NNN.NNN-C` -> `TNNNNNNNNNC`),
/// verifying the weighted modulo-10 check digit `(1 + sum_{i=1..=9} i * d_i + C) % 10 == 0`.
pub fn normalize_iswc(value: &str) -> Result<String> {
    let trimmed = value.trim();
    let stripped = if trimmed.len() >= 4 && trimmed[..4].eq_ignore_ascii_case("iswc") {
        trimmed[4..].trim_start_matches(':').trim()
    } else {
        trimmed
    };
    let code: String = stripped
        .chars()
        .filter(|c| !matches!(c, '-' | '.' | ' '))
        .collect::<String>()
        .to_ascii_uppercase();
    if code.len() != ISWC_LENGTH {
        bail!("ISWC must be {ISWC_LENGTH} characters (T + 9 digits + check digit), got {}", code.len());
    }
    let bytes = code.as_bytes();
    if bytes[0] != b'T' {
        bail!("ISWC must begin with prefix 'T'");
    }
    if !bytes[1..].iter().all(u8::is_ascii_digit) {
        bail!("ISWC work number and check digit must be ten ASCII digits");
    }
    let mut sum: u32 = 1;
    for (i, &b) in bytes[1..10].iter().enumerate() {
        sum += ((i as u32) + 1) * u32::from(b - b'0');
    }
    let expected_check = (10 - (sum % 10)) % 10;
    let actual_check = u32::from(bytes[10] - b'0');
    if actual_check != expected_check {
        bail!("ISWC check digit mismatch (expected {expected_check}, got {actual_check})");
    }
    Ok(code)
}

pub fn format_iswc(value: &str) -> Result<String> {
    let code = normalize_iswc(value)?;
    Ok(format!(
        "T-{}.{}.{}-{}",
        &code[1..4],
        &code[4..7],
        &code[7..10],
        &code[10..11]
    ))
}

pub fn normalize_release_date(value: &str) -> Result<String> {
    let s = value.trim();
    let bytes = s.as_bytes();
    let parse_u16 = |slice: &[u8], label: &str| -> Result<u16> {
        if !slice.iter().all(u8::is_ascii_digit) {
            bail!("release date {label} must contain ASCII digits only");
        }
        std::str::from_utf8(slice)?
            .parse::<u16>()
            .context("invalid release date number")
    };
    match bytes.len() {
        4 => {
            let year = parse_u16(bytes, "year")?;
            ensure!((1000..=9999).contains(&year), "release date year out of range");
            Ok(s.to_owned())
        }
        7 => {
            ensure!(bytes[4] == b'-', "release date must use YYYY-MM format");
            let year = parse_u16(&bytes[0..4], "year")?;
            let month = parse_u16(&bytes[5..7], "month")?;
            ensure!((1000..=9999).contains(&year), "release date year out of range");
            ensure!((1..=12).contains(&month), "release date month must be 01..=12");
            Ok(s.to_owned())
        }
        10 => {
            ensure!(
                bytes[4] == b'-' && bytes[7] == b'-',
                "release date must use YYYY-MM-DD format"
            );
            let year = parse_u16(&bytes[0..4], "year")?;
            let month = parse_u16(&bytes[5..7], "month")?;
            let day = parse_u16(&bytes[8..10], "day")?;
            ensure!((1000..=9999).contains(&year), "release date year out of range");
            ensure!((1..=12).contains(&month), "release date month must be 01..=12");
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            let max_day = match month {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 if leap => 29,
                2 => 28,
                _ => unreachable!(),
            };
            ensure!(
                (1..=max_day).contains(&day),
                "release date day {day:02} is out of range for {year:04}-{month:02}"
            );
            Ok(s.to_owned())
        }
        _ => bail!("release date must be ISO 8601 YYYY, YYYY-MM, or YYYY-MM-DD"),
    }
}

pub fn normalize_language_tag(value: &str) -> Result<String> {
    let s = value.trim();
    ensure!(
        (2..=35).contains(&s.len()),
        "BCP-47 language tag must be 2..=35 characters"
    );
    ensure!(
        s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "BCP-47 language tag must contain ASCII letters, digits, or hyphens"
    );
    let parts: Vec<&str> = s.split('-').collect();
    ensure!(
        parts.iter().all(|part| !part.is_empty()),
        "BCP-47 language tag must not start, end, or repeat hyphens"
    );
    let primary = parts[0];
    ensure!(
        (2..=3).contains(&primary.len()) && primary.bytes().all(|b| b.is_ascii_alphabetic()),
        "BCP-47 primary language subtag must be 2 or 3 ASCII letters"
    );
    Ok(s.to_owned())
}

pub fn normalize_upc(value: &str) -> Result<String> {
    let digits: String = value.chars().filter(|c| !matches!(c, '-' | ' ')).collect();
    if !matches!(digits.len(), 12 | 13 | 14) {
        bail!(
            "barcode must be 12, 13 or 14 digits (UPC-A, EAN-13, GTIN-14), got {}",
            digits.len()
        );
    }
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!("barcode must be digits only");
    }
    let bytes = digits.as_bytes();
    let check = (bytes[bytes.len() - 1] - b'0') as u32;
    let sum: u32 = bytes[..bytes.len() - 1]
        .iter()
        .rev()
        .enumerate()
        .map(|(index, byte)| {
            let digit = (byte - b'0') as u32;
            if index % 2 == 0 {
                digit * 3
            } else {
                digit
            }
        })
        .sum();
    if (10 - (sum % 10)) % 10 != check {
        bail!("barcode check digit is wrong");
    }
    Ok(digits)
}

pub fn encode_isrc_segment(isrcs: &[TrackIsrc]) -> Result<Vec<u8>> {
    let mut sorted = isrcs.to_vec();
    sorted.sort_by_key(|entry| entry.track_index);
    if sorted
        .windows(2)
        .any(|pair| pair[0].track_index == pair[1].track_index)
    {
        bail!("two ISRCs claim the same track");
    }
    let mut out = Vec::with_capacity(2 + sorted.len() * (2 + ISRC_LENGTH));
    out.extend_from_slice(
        &u16::try_from(sorted.len())
            .context("ISRC count exceeds u16")?
            .to_be_bytes(),
    );
    for entry in &sorted {
        out.extend_from_slice(&entry.track_index.to_be_bytes());
        out.extend_from_slice(normalize_isrc(&entry.code)?.as_bytes());
    }
    Ok(out)
}

pub fn decode_isrc_segment(payload: &[u8]) -> Result<Vec<TrackIsrc>> {
    if payload.len() < 2 {
        bail!("ISRC segment is truncated");
    }
    let count = u16::from_be_bytes(payload[..2].try_into().expect("slice length")) as usize;
    let expected = 2 + count * (2 + ISRC_LENGTH);
    if payload.len() != expected {
        bail!(
            "ISRC segment declares {count} codes but is {} bytes",
            payload.len()
        );
    }
    let mut entries = Vec::with_capacity(count);
    let mut previous: Option<u16> = None;
    for index in 0..count {
        let at = 2 + index * (2 + ISRC_LENGTH);
        let track_index = u16::from_be_bytes(payload[at..at + 2].try_into().expect("slice length"));
        if let Some(prev) = previous {
            if track_index <= prev {
                bail!("ISRCs must be in ascending track order without repeats");
            }
        }
        previous = Some(track_index);
        let code = std::str::from_utf8(&payload[at + 2..at + 2 + ISRC_LENGTH])
            .context("ISRC is not valid UTF-8")?;
        entries.push(TrackIsrc {
            track_index,
            code: normalize_isrc(code)?,
        });
    }
    Ok(entries)
}

pub fn encode_iswc_segment(iswcs: &[TrackIswc]) -> Result<Vec<u8>> {
    let mut sorted = iswcs.to_vec();
    sorted.sort_by_key(|entry| entry.track_index);
    if sorted
        .windows(2)
        .any(|pair| pair[0].track_index == pair[1].track_index)
    {
        bail!("two ISWCs claim the same track");
    }
    let mut out = Vec::with_capacity(2 + sorted.len() * (2 + ISWC_LENGTH));
    out.extend_from_slice(
        &u16::try_from(sorted.len())
            .context("ISWC count exceeds u16")?
            .to_be_bytes(),
    );
    for entry in &sorted {
        out.extend_from_slice(&entry.track_index.to_be_bytes());
        out.extend_from_slice(normalize_iswc(&entry.code)?.as_bytes());
    }
    Ok(out)
}

pub fn decode_iswc_segment(payload: &[u8]) -> Result<Vec<TrackIswc>> {
    if payload.len() < 2 {
        bail!("ISWC segment is truncated");
    }
    let count = u16::from_be_bytes(payload[..2].try_into().expect("slice length")) as usize;
    let expected = 2 + count * (2 + ISWC_LENGTH);
    if payload.len() != expected {
        bail!(
            "ISWC segment declares {count} codes but is {} bytes",
            payload.len()
        );
    }
    let mut entries = Vec::with_capacity(count);
    let mut previous: Option<u16> = None;
    for index in 0..count {
        let at = 2 + index * (2 + ISWC_LENGTH);
        let track_index = u16::from_be_bytes(payload[at..at + 2].try_into().expect("slice length"));
        if let Some(prev) = previous {
            if track_index <= prev {
                bail!("ISWCs must be in ascending track order without repeats");
            }
        }
        previous = Some(track_index);
        let code = std::str::from_utf8(&payload[at + 2..at + 2 + ISWC_LENGTH])
            .context("ISWC is not valid UTF-8")?;
        entries.push(TrackIswc {
            track_index,
            code: normalize_iswc(code)?,
        });
    }
    Ok(entries)
}

pub fn encode_side_topology(topology: &SideTopology) -> Result<Vec<u8>> {
    let side = topology.side.trim();
    if side.is_empty() || side.len() > 16 {
        bail!("side topology side label must be 1..=16 UTF-8 bytes");
    }
    if topology.disc_number == 0 {
        bail!("side topology disc_number must be at least 1");
    }
    if topology.disc_count != 0 && topology.disc_count < topology.disc_number {
        bail!("side topology disc_count must be 0 or at least disc_number");
    }
    let mut out = Vec::with_capacity(
        3 + side.len() + if topology.set_id.is_some() { RELEASE_ID_LENGTH } else { 0 },
    );
    out.push(topology.disc_number);
    out.push(topology.disc_count);
    out.push(side.len() as u8);
    out.extend_from_slice(side.as_bytes());
    if let Some(set_id) = topology.set_id {
        out.extend_from_slice(&set_id);
    }
    Ok(out)
}

pub fn decode_side_topology(payload: &[u8]) -> Result<SideTopology> {
    if payload.len() < 4 {
        bail!("side topology segment is too short");
    }
    let disc_number = payload[0];
    let disc_count = payload[1];
    let side_len = usize::from(payload[2]);
    if disc_number == 0 {
        bail!("side topology disc_number must be at least 1");
    }
    if disc_count != 0 && disc_count < disc_number {
        bail!("side topology disc_count is smaller than disc_number");
    }
    if side_len == 0 || side_len > 16 {
        bail!("side topology side length {side_len} is out of range");
    }
    let side_end = 3 + side_len;
    if payload.len() != side_end && payload.len() != side_end + RELEASE_ID_LENGTH {
        bail!("side topology segment length mismatch");
    }
    let side = std::str::from_utf8(&payload[3..side_end])
        .context("side topology label is not valid UTF-8")?
        .to_string();
    let set_id = if payload.len() == side_end + RELEASE_ID_LENGTH {
        let mut bytes = [0u8; RELEASE_ID_LENGTH];
        bytes.copy_from_slice(&payload[side_end..]);
        Some(bytes)
    } else {
        None
    };
    Ok(SideTopology {
        side,
        disc_number,
        disc_count,
        set_id,
    })
}

pub fn encode_composition_copyright(copyright: &CompositionCopyright) -> Result<Vec<u8>> {
    let holder = copyright.holder.trim();
    if holder.is_empty() || holder.len() > 1024 {
        bail!("composition copyright holder must be 1..=1024 UTF-8 bytes");
    }
    let mut out = Vec::with_capacity(2 + holder.len());
    out.extend_from_slice(&copyright.year.to_be_bytes());
    out.extend_from_slice(holder.as_bytes());
    Ok(out)
}

pub fn decode_composition_copyright(payload: &[u8]) -> Result<CompositionCopyright> {
    if payload.len() < 3 || payload.len() > 2 + 1024 {
        bail!("composition copyright segment has invalid length");
    }
    let year = u16::from_be_bytes([payload[0], payload[1]]);
    let holder = std::str::from_utf8(&payload[2..])
        .context("composition copyright holder is not valid UTF-8")?
        .to_string();
    Ok(CompositionCopyright { year, holder })
}

pub fn encode_track_credits(entries: &[TrackCredit]) -> Result<Vec<u8>> {
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let count = u16::try_from(entries.len()).context("track credit count exceeds u16")?;
    let mut out = Vec::new();
    out.extend_from_slice(&count.to_be_bytes());
    let mut previous_index: Option<u16> = None;
    for entry in entries {
        if let Some(prev) = previous_index {
            if entry.track_index <= prev {
                bail!("track credits must be in strictly ascending track_index order");
            }
        }
        previous_index = Some(entry.track_index);
        let artist = entry.artist.as_deref().map(str::trim).unwrap_or("");
        let credits = entry.credits.as_deref().map(str::trim).unwrap_or("");
        if artist.is_empty() && credits.is_empty() {
            bail!(
                "track credit entry for track {} must set artist or credits",
                entry.track_index
            );
        }
        let artist_len = u16::try_from(artist.len()).context("track artist exceeds u16")?;
        let credits_len = u16::try_from(credits.len()).context("track credits exceed u16")?;
        out.extend_from_slice(&entry.track_index.to_be_bytes());
        out.extend_from_slice(&artist_len.to_be_bytes());
        out.extend_from_slice(artist.as_bytes());
        out.extend_from_slice(&credits_len.to_be_bytes());
        out.extend_from_slice(credits.as_bytes());
    }
    Ok(out)
}

pub fn decode_track_credits(payload: &[u8]) -> Result<Vec<TrackCredit>> {
    if payload.len() < 2 {
        bail!("track credits segment is too short");
    }
    let count = usize::from(u16::from_be_bytes([payload[0], payload[1]]));
    if count == 0 {
        bail!("track credits segment must not be empty");
    }
    let mut offset = 2usize;
    let mut entries = Vec::with_capacity(count);
    let mut previous_index: Option<u16> = None;
    for _ in 0..count {
        if offset + 4 > payload.len() {
            bail!("track credits segment truncated");
        }
        let track_index = u16::from_be_bytes([payload[offset], payload[offset + 1]]);
        if let Some(prev) = previous_index {
            if track_index <= prev {
                bail!("track credits segment indices are not strictly ascending");
            }
        }
        previous_index = Some(track_index);
        let artist_len =
            usize::from(u16::from_be_bytes([payload[offset + 2], payload[offset + 3]]));
        offset += 4;
        if offset + artist_len + 2 > payload.len() {
            bail!("track credits artist truncated");
        }
        let artist_str = std::str::from_utf8(&payload[offset..offset + artist_len])
            .context("track credit artist is not valid UTF-8")?;
        offset += artist_len;
        let credits_len = usize::from(u16::from_be_bytes([payload[offset], payload[offset + 1]]));
        offset += 2;
        if offset + credits_len > payload.len() {
            bail!("track credits text truncated");
        }
        let credits_str = std::str::from_utf8(&payload[offset..offset + credits_len])
            .context("track credit text is not valid UTF-8")?;
        offset += credits_len;
        if artist_str.is_empty() && credits_str.is_empty() {
            bail!("track credit entry must set artist or credits");
        }
        entries.push(TrackCredit {
            track_index,
            artist: (!artist_str.is_empty()).then(|| artist_str.to_string()),
            credits: (!credits_str.is_empty()).then(|| credits_str.to_string()),
        });
    }
    if offset != payload.len() {
        bail!("track credits segment has trailing bytes");
    }
    Ok(entries)
}

pub fn validate_signature_set(descriptor: &RecordDescriptor) -> Result<()> {
    if descriptor.additional_signatures.is_empty() {
        return Ok(());
    }
    let Some(primary) = descriptor.signed_release_reference.as_ref() else {
        bail!("additional signatures without a signed release reference to join");
    };
    let mut seen = vec![primary.key_id.as_slice()];
    for reference in &descriptor.additional_signatures {
        reference.validate()?;
        if reference.release_commitment_sha256 != primary.release_commitment_sha256 {
            bail!("every signature on a release must be over the same commitment");
        }
        if seen.contains(&reference.key_id.as_slice()) {
            bail!("the same key has signed this release twice");
        }
        seen.push(reference.key_id.as_slice());
    }
    Ok(())
}

pub fn validate_deferred_group(descriptor: &RecordDescriptor) -> Result<()> {
    if !descriptor.press_isrcs.is_empty() && !descriptor.isrcs.is_empty() {
        bail!("record cannot carry both press-time ISRCs in tag 0x02 and deferred ISRCs in tag 0x11");
    }
    if descriptor.press_upc.is_some() && descriptor.upc.is_some() {
        bail!("record cannot carry both a press-time barcode in tag 0x02 and a deferred barcode in tag 0x11");
    }
    let present = descriptor.chain_anchor.is_some()
        || !descriptor.isrcs.is_empty()
        || descriptor.upc.is_some();
    match (present, descriptor.deferred_attestation.as_ref()) {
        (true, None) => bail!(
            "a record carrying a chain anchor, a deferred ISRC, or a deferred barcode must carry \
             the deferred attestation that signs them"
        ),
        (false, Some(_)) => bail!("deferred attestation with nothing deferred to sign"),
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// ToneField Wire Coding (Planar Clamped-Gradient Prefix Coder — Zero Brotli!)
// ---------------------------------------------------------------------------

pub fn tone_field_from_map(map: &ToneFieldDescriptor) -> bytes2rgb::ToneField {
    bytes2rgb::ToneField {
        grid_size: map.grid_size,
        bits_per_pixel: u32::from(map.bits_per_pixel),
        feedback_q8: map.feedback_q8,
        gap_lightness_q8: map.gap_lightness_q8,
        raw_8bit_cells: map.raw_8bit_cells,
        cells: map.cells.clone(),
        gap_switch_offsets: map.gap_switch_offsets.clone(),
    }
}

pub fn validate_tone_field(
    field: &ToneFieldDescriptor,
    expected_byte_length: Option<usize>,
) -> Result<()> {
    if !(bytes2rgb::TONE_FIELD_MIN_GRID..=bytes2rgb::TONE_FIELD_MAX_GRID)
        .contains(&field.grid_size)
    {
        bail!(
            "tone field grid_size must be between {} and {}, got {}",
            bytes2rgb::TONE_FIELD_MIN_GRID,
            bytes2rgb::TONE_FIELD_MAX_GRID,
            field.grid_size
        );
    }
    let expected_cells = usize::from(field.grid_size) * usize::from(field.grid_size);
    if field.cells.len() != expected_cells {
        bail!(
            "tone field has {} cells for {}x{} grid (expected {expected_cells})",
            field.cells.len(),
            field.grid_size,
            field.grid_size
        );
    }
    if !(TONED_MIN_BITS_PER_PIXEL..=TONED_MAX_BITS_PER_PIXEL).contains(&field.bits_per_pixel) {
        bail!(
            "tone field bits_per_pixel must be between {TONED_MIN_BITS_PER_PIXEL} and {TONED_MAX_BITS_PER_PIXEL}"
        );
    }
    if field.feedback_q8 > bytes2rgb::TONE_FIELD_MAX_FEEDBACK_Q8 {
        bail!(
            "tone field feedback_q8 {} exceeds maximum {}",
            field.feedback_q8,
            bytes2rgb::TONE_FIELD_MAX_FEEDBACK_Q8
        );
    }
    if field.gap_switch_offsets.first() == Some(&0) {
        bail!("tone field cannot switch to gap tone at byte offset zero");
    }
    for pair in field.gap_switch_offsets.windows(2) {
        if pair[1] <= pair[0] {
            bail!("tone field gap switch offsets must be strictly increasing");
        }
    }
    if let (Some(total), Some(&last)) = (expected_byte_length, field.gap_switch_offsets.last()) {
        if last >= total {
            bail!("tone field gap switch offset {last} reaches or passes stream length {total}");
        }
    }
    Ok(())
}

pub fn tone_field_pixel_count(field: &ToneFieldDescriptor, byte_length: usize) -> Result<usize> {
    if !(TONED_MIN_BITS_PER_PIXEL..=TONED_MAX_BITS_PER_PIXEL).contains(&field.bits_per_pixel) {
        bail!(
            "tone field bits_per_pixel must be between {TONED_MIN_BITS_PER_PIXEL} and {TONED_MAX_BITS_PER_PIXEL}"
        );
    }
    let bits = usize::from(field.bits_per_pixel);
    Ok(byte_length.saturating_mul(8).div_ceil(bits))
}

pub fn encode_tone_field_map(
    field: &ToneFieldDescriptor,
    expected_byte_length: Option<usize>,
) -> Result<Vec<u8>> {
    validate_tone_field(field, expected_byte_length)?;
    let mut out = Vec::with_capacity(16 + field.cells.len());
    out.push(TONE_FIELD_MAP_VERSION);
    out.push(field.bits_per_pixel);
    out.push(field.feedback_q8);
    out.push(field.gap_lightness_q8);
    out.push(field.grid_size);
    let flags = if field.raw_8bit_cells {
        TONE_FIELD_FLAG_RAW_8BIT
    } else {
        0
    };
    out.push(flags);

    let cell_bytes: Vec<u8> = if field.raw_8bit_cells {
        let mut raw = Vec::with_capacity(field.cells.len() * 3);
        for &c in &field.cells {
            raw.extend_from_slice(&c);
        }
        raw
    } else {
        bytes2rgb::pack_q5_cells_delta(field.grid_size, &field.cells)?
    };
    encode_varuint(&mut out, cell_bytes.len() as u64);
    out.extend_from_slice(&cell_bytes);

    // Delta-coded strictly ascending gap switch offsets!
    encode_varuint(&mut out, field.gap_switch_offsets.len() as u64);
    let mut prev = 0usize;
    for &offset in &field.gap_switch_offsets {
        let delta = offset
            .checked_sub(prev)
            .filter(|&d| d > 0)
            .context("tone field gap switch offsets must be strictly increasing")?;
        encode_varuint(&mut out, delta as u64);
        prev = offset;
    }
    Ok(out)
}

pub fn decode_tone_field_map(
    bytes: &[u8],
    expected_byte_length: Option<usize>,
) -> Result<ToneFieldDescriptor> {
    let mut cursor = ByteCursor::new(bytes);
    let version = cursor.read_u8("tone field map version")?;
    if version != TONE_FIELD_MAP_VERSION {
        bail!("unsupported tone field map version {version}");
    }
    let bits_per_pixel = cursor.read_u8("tone field bits per pixel")?;
    let feedback_q8 = cursor.read_u8("tone field feedback")?;
    let gap_lightness_q8 = cursor.read_u8("tone field gap lightness")?;
    let grid_size = cursor.read_u8("tone field grid size")?;
    let flags = cursor.read_u8("tone field flags")?;
    if flags & !TONE_FIELD_FLAG_RAW_8BIT != 0 {
        bail!("tone field map carries unknown flags 0x{flags:02x}");
    }
    let raw_8bit_cells = (flags & TONE_FIELD_FLAG_RAW_8BIT) != 0;
    if !(bytes2rgb::TONE_FIELD_MIN_GRID..=bytes2rgb::TONE_FIELD_MAX_GRID).contains(&grid_size) {
        bail!("tone field grid_size {grid_size} is out of range");
    }
    let cell_count = usize::from(grid_size) * usize::from(grid_size);
    let expected_raw_len = cell_count * 3;
    let payload_len = usize::try_from(cursor.read_varuint("tone field cell byte length")?)
        .context("tone field cell length exceeds usize")?;
    let cell_payload = cursor.read_bytes(payload_len, "tone field cells")?;

    let cells = if raw_8bit_cells {
        if cell_payload.len() != expected_raw_len {
            bail!(
                "raw tone field has {} bytes, expected {expected_raw_len}",
                cell_payload.len()
            );
        }
        cell_payload
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect()
    } else {
        bytes2rgb::unpack_q5_cells_delta(grid_size, cell_payload)?
    };

    let switch_count = usize::try_from(cursor.read_varuint("tone field gap switch count")?)
        .context("tone field gap switch count exceeds usize")?;
    if switch_count > 65_536 {
        bail!("tone field gap switch count {switch_count} exceeds limit");
    }
    let mut gap_switch_offsets = Vec::with_capacity(switch_count);
    let mut acc = 0usize;
    for _ in 0..switch_count {
        let delta = usize::try_from(cursor.read_varuint("tone field gap switch delta")?)
            .context("tone field gap switch delta exceeds usize")?;
        if delta == 0 {
            bail!("tone field gap switch delta must be non-zero");
        }
        acc = acc
            .checked_add(delta)
            .context("tone field gap switch offset overflow")?;
        gap_switch_offsets.push(acc);
    }
    if cursor.remaining() != 0 {
        bail!(
            "tone field map contains {} trailing bytes",
            cursor.remaining()
        );
    }

    let field = ToneFieldDescriptor {
        grid_size,
        bits_per_pixel,
        feedback_q8,
        gap_lightness_q8,
        raw_8bit_cells,
        cells,
        gap_switch_offsets,
    };
    validate_tone_field(&field, expected_byte_length)?;
    Ok(field)
}

// ---------------------------------------------------------------------------
// Fixed-Point Spiral Modulation Wire Coding (Tag 0x03 — Zero Wire Floats!)
// ---------------------------------------------------------------------------

pub fn canonicalize_spiral_family(family: &SpiralFamily) -> Result<SpiralFamily> {
    match encode_spiral_modulation(family)? {
        None => Ok(SpiralFamily::Archimedean),
        Some(bytes) => decode_spiral_modulation(&bytes),
    }
}

pub fn encode_spiral_modulation(family: &SpiralFamily) -> Result<Option<Vec<u8>>> {
    family.validate()?;
    match family {
        SpiralFamily::Archimedean => Ok(None),
        SpiralFamily::VariPitch {
            depth,
            seed,
            definition,
            sheen,
            placement,
            fire,
            tuning,
        } => {
            let to_u16_q16 = |v: f64| -> u16 {
                (v * (Q16_ONE as f64)).round().clamp(0.0, u16::MAX as f64) as u16
            };
            let to_u16_q8 =
                |v: f64| -> u16 { (v * 256.0).round().clamp(1.0, u16::MAX as f64) as u16 };
            let mut out = Vec::with_capacity(30);
            out.push(SPIRAL_FAMILY_VARI_PITCH_CODE);
            out.extend_from_slice(&to_u16_q16(*depth).to_be_bytes());
            out.extend_from_slice(&seed.to_be_bytes());
            out.extend_from_slice(&to_u16_q16(*definition).to_be_bytes());
            out.extend_from_slice(&to_u16_q16(*sheen).to_be_bytes());
            out.push(placement.wire_code());
            out.extend_from_slice(&to_u16_q16(*fire).to_be_bytes());
            out.extend_from_slice(&to_u16_q8(tuning.wave_one_cycles).to_be_bytes());
            out.extend_from_slice(&to_u16_q8(tuning.wave_two_cycles).to_be_bytes());
            out.extend_from_slice(&to_u16_q16(tuning.wave_balance).to_be_bytes());
            out.extend_from_slice(
                &(tuning.dither_frequency.round().clamp(1.0, 10_000.0) as u16).to_be_bytes(),
            );
            out.extend_from_slice(&to_u16_q16(tuning.aura_width).to_be_bytes());
            out.extend_from_slice(&to_u16_q8(tuning.fire_cycles).to_be_bytes());
            Ok(Some(out))
        }
        SpiralFamily::LoudnessVariPitch { depth, contour } => {
            let depth_q16 = (*depth * (Q16_ONE as f64)).round().clamp(1.0, 29_491.0) as u16;
            let turn_count =
                u16::try_from(contour.len()).context("loudness contour exceeds u16")?;
            let mut out = Vec::with_capacity(5 + contour.len().div_ceil(2));
            out.push(SPIRAL_FAMILY_LOUDNESS_VARI_PITCH_CODE);
            out.extend_from_slice(&depth_q16.to_be_bytes());
            out.extend_from_slice(&turn_count.to_be_bytes());
            for pair in contour.chunks(2) {
                let hi = pair[0] & 0x0F;
                let lo = if pair.len() == 2 { pair[1] & 0x0F } else { 0 };
                out.push((hi << 4) | lo);
            }
            Ok(Some(out))
        }
    }
}

pub fn decode_spiral_modulation(payload: &[u8]) -> Result<SpiralFamily> {
    ensure!(!payload.is_empty(), "empty spiral modulation tag");
    match payload[0] {
        SPIRAL_FAMILY_VARI_PITCH_CODE => {
            ensure!(
                payload.len() == 30,
                "VariPitch tag payload must be 30 bytes, got {}",
                payload.len()
            );
            let u16_at = |at: usize| u16::from_be_bytes([payload[at], payload[at + 1]]);
            let from_q16 = |at: usize| f64::from(u16_at(at)) / (Q16_ONE as f64);
            let from_q8 = |at: usize| f64::from(u16_at(at)) / 256.0;
            let depth = from_q16(1);
            let seed = u64::from_be_bytes(payload[3..11].try_into().unwrap());
            let definition = from_q16(11);
            let sheen = from_q16(13);
            let placement = VariPitchPlacement::from_wire_code(payload[15])?;
            let fire = from_q16(16);
            let tuning = VariPitchTuning {
                wave_one_cycles: from_q8(18),
                wave_two_cycles: from_q8(20),
                wave_balance: from_q16(22),
                dither_frequency: f64::from(u16_at(24)),
                aura_width: from_q16(26),
                fire_cycles: from_q8(28),
            };
            let family = SpiralFamily::VariPitch {
                depth,
                seed,
                definition,
                sheen,
                placement,
                fire,
                tuning,
            };
            family.validate()?;
            Ok(family)
        }
        SPIRAL_FAMILY_LOUDNESS_VARI_PITCH_CODE => {
            ensure!(payload.len() >= 5, "LoudnessVariPitch tag is truncated");
            let depth = f64::from(u16::from_be_bytes([payload[1], payload[2]])) / (Q16_ONE as f64);
            let turn_count = usize::from(u16::from_be_bytes([payload[3], payload[4]]));
            ensure!(
                turn_count > 0 && turn_count <= 2_048,
                "LoudnessVariPitch turn_count {turn_count} out of bounds"
            );
            let expected_packed = turn_count.div_ceil(2);
            ensure!(
                payload.len() == 5 + expected_packed,
                "LoudnessVariPitch nibble length mismatch"
            );
            let mut contour = Vec::with_capacity(turn_count);
            for i in 0..turn_count {
                let b = payload[5 + (i >> 1)];
                let nib = if (i & 1) == 0 { b >> 4 } else { b & 0x0F };
                contour.push(nib);
            }
            if (turn_count & 1) == 1 && (payload[5 + expected_packed - 1] & 0x0F) != 0 {
                bail!("non-zero trailing nibble in LoudnessVariPitch contour");
            }
            let family = SpiralFamily::LoudnessVariPitch { depth, contour };
            family.validate()?;
            Ok(family)
        }
        other => bail!("unsupported spiral modulation code {other}"),
    }
}

// ---------------------------------------------------------------------------
// Canonical WVR1 Core & Trailer Tag Builders + Commitments
// ---------------------------------------------------------------------------

fn push_tlv(out: &mut Vec<u8>, tag: u8, payload: &[u8]) {
    out.push(tag);
    encode_varuint(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

fn push_var_str(out: &mut Vec<u8>, s: &str, label: &str) -> Result<()> {
    if s.is_empty() {
        bail!("record descriptor {label} must not be empty");
    }
    if s.chars().any(char::is_control) {
        bail!("record descriptor {label} contains control characters");
    }
    encode_varuint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

/// Encodes immutable `WVR1` core tags `0x01..=0x06` (excluding `0x07`
/// `PressAttestation` and `core_crc32`). Used directly for both wire encoding
/// and [`signed_descriptor_identity_bytes`].
fn encode_immutable_core_tags_01_to_06(descriptor: &RecordDescriptor) -> Result<Vec<u8>> {
    let mut core = Vec::with_capacity(256);

    // 0x01 ReleaseIdentity
    {
        let mut flags = 0u8;
        if descriptor.release_id.is_some() {
            flags |= 1 << 0;
        }
        if descriptor.created_at.is_some() {
            flags |= 1 << 1;
        }
        let explicit_speed = descriptor.playback_speed.or_else(|| {
            descriptor.playback_rpm_centi.map(|c| match c {
                4500 => PlaybackSpeed::Rpm45,
                3333 => PlaybackSpeed::Rpm33Third,
                7826 | 7800 => PlaybackSpeed::Rpm78,
                other => PlaybackSpeed::CustomMilliRpm(u32::from(other) * 10),
            })
        });
        if explicit_speed.is_some() {
            flags |= 1 << 2;
        }
        if let Some(ch) = descriptor.centre_hole {
            if ch != CentreHoleKind::SmallSpindle {
                flags |= 1 << 3;
            }
        }
        if descriptor.side_topology.is_some() {
            flags |= 1 << 4;
        }
        if descriptor
            .matrix_number
            .as_deref()
            .is_some_and(|s| !s.is_empty())
        {
            flags |= 1 << 5;
        }
        if descriptor.run_out_tone.is_some() {
            flags |= 1 << 6;
        }
        if descriptor.silent_groove.is_some() {
            flags |= 1 << 7;
        }

        if flags != 0 {
            let mut p = Vec::with_capacity(48);
            p.push(flags);
            if let Some(rid) = descriptor.release_id {
                p.extend_from_slice(&rid);
            }
            if let Some(ts) = descriptor.created_at {
                encode_varuint(&mut p, ts);
            }
            if let Some(speed) = explicit_speed {
                p.push(speed.wire_code());
                if let PlaybackSpeed::CustomMilliRpm(m) = speed {
                    ensure!(m > 0, "custom milli-RPM must be positive");
                    p.extend_from_slice(&m.to_be_bytes());
                }
            }
            if let Some(ch) = descriptor.centre_hole {
                if ch != CentreHoleKind::SmallSpindle {
                    p.push(ch.wire_code());
                }
            }
            if let Some(topo) = &descriptor.side_topology {
                let tb = encode_side_topology(topo)?;
                encode_varuint(&mut p, tb.len() as u64);
                p.extend_from_slice(&tb);
            }
            if let Some(matrix) = descriptor.matrix_number.as_deref().filter(|s| !s.is_empty()) {
                ensure!(matrix.len() <= 256, "matrix number exceeds 256 bytes");
                push_var_str(&mut p, matrix, "matrix number")?;
            }
            if let Some(rgb) = descriptor.run_out_tone {
                p.extend_from_slice(&rgb);
            }
            if let Some(sg) = &descriptor.silent_groove {
                let sgb = encode_silent_groove_extent(sg)?;
                encode_varuint(&mut p, sgb.len() as u64);
                p.extend_from_slice(&sgb);
            }
            push_tlv(&mut core, TAG_RELEASE_IDENTITY, &p);
        }
    }

    // 0x02 Credits
    {
        fn opt_str(o: &Option<String>) -> Option<&str> {
            o.as_deref().filter(|s| !s.is_empty())
        }
        let title = opt_str(&descriptor.title);
        let artist = opt_str(&descriptor.artist);
        let label = opt_str(&descriptor.label);
        let catalog = opt_str(&descriptor.catalog_number);
        let c_year = descriptor.copyright_year;
        let c_holder = opt_str(&descriptor.copyright_holder);
        let comp = descriptor.composition_copyright.as_ref();
        let art_credit = opt_str(&descriptor.artwork_credit);
        let url = opt_str(&descriptor.canonical_url);
        let lic = opt_str(&descriptor.license);
        let has_tc = !descriptor.track_credits.is_empty();
        let has_press_isrcs = !descriptor.press_isrcs.is_empty();
        let press_upc = opt_str(&descriptor.press_upc);
        let rel_date = opt_str(&descriptor.release_date);
        let has_iswcs = !descriptor.iswcs.is_empty();
        let genre = opt_str(&descriptor.genre);
        let language = opt_str(&descriptor.language);
        let has_editorial =
            descriptor.content_advisory.is_some() || genre.is_some() || language.is_some();

        let mut mask = 0u16;
        if title.is_some() {
            mask |= 1 << 0;
        }
        if artist.is_some() {
            mask |= 1 << 1;
        }
        if label.is_some() {
            mask |= 1 << 2;
        }
        if catalog.is_some() {
            mask |= 1 << 3;
        }
        if c_year.is_some() {
            mask |= 1 << 4;
        }
        if c_holder.is_some() {
            mask |= 1 << 5;
        }
        if comp.is_some() {
            mask |= 1 << 6;
        }
        if art_credit.is_some() {
            mask |= 1 << 7;
        }
        if url.is_some() {
            mask |= 1 << 8;
        }
        if lic.is_some() {
            mask |= 1 << 9;
        }
        if has_tc {
            mask |= 1 << 10;
        }
        if has_press_isrcs {
            mask |= 1 << 11;
        }
        if press_upc.is_some() {
            mask |= 1 << 12;
        }
        if rel_date.is_some() {
            mask |= 1 << 13;
        }
        if has_iswcs {
            mask |= 1 << 14;
        }
        if has_editorial {
            mask |= 1 << 15;
        }

        if mask != 0 {
            let mut p = Vec::with_capacity(96);
            p.extend_from_slice(&mask.to_be_bytes());
            if let Some(s) = title {
                push_var_str(&mut p, s, "title")?;
            }
            if let Some(s) = artist {
                push_var_str(&mut p, s, "artist")?;
            }
            if let Some(s) = label {
                push_var_str(&mut p, s, "label")?;
            }
            if let Some(s) = catalog {
                push_var_str(&mut p, s, "catalog number")?;
            }
            if let Some(y) = c_year {
                p.extend_from_slice(&y.to_be_bytes());
            }
            if let Some(s) = c_holder {
                push_var_str(&mut p, s, "copyright holder")?;
            }
            if let Some(cc) = comp {
                let ccb = encode_composition_copyright(cc)?;
                encode_varuint(&mut p, ccb.len() as u64);
                p.extend_from_slice(&ccb);
            }
            if let Some(s) = art_credit {
                push_var_str(&mut p, s, "artwork credit")?;
            }
            if let Some(s) = url {
                push_var_str(&mut p, s, "canonical URL")?;
            }
            if let Some(s) = lic {
                push_var_str(&mut p, s, "license")?;
            }
            if has_tc {
                let tcb = encode_track_credits(&descriptor.track_credits)?;
                encode_varuint(&mut p, tcb.len() as u64);
                p.extend_from_slice(&tcb);
            }
            if has_press_isrcs {
                let ib = encode_isrc_segment(&descriptor.press_isrcs)?;
                encode_varuint(&mut p, ib.len() as u64);
                p.extend_from_slice(&ib);
            }
            if let Some(u) = press_upc {
                let norm = normalize_upc(u)?;
                push_var_str(&mut p, &norm, "press barcode")?;
            }
            if let Some(rd) = rel_date {
                let norm = normalize_release_date(rd)?;
                push_var_str(&mut p, &norm, "release date")?;
            }
            if has_iswcs {
                let wb = encode_iswc_segment(&descriptor.iswcs)?;
                encode_varuint(&mut p, wb.len() as u64);
                p.extend_from_slice(&wb);
            }
            if has_editorial {
                p.push(descriptor.content_advisory.map_or(0, ContentAdvisory::wire_code));
                if let Some(g) = genre {
                    ensure!(g.len() <= 128, "genre exceeds 128 UTF-8 bytes");
                    push_var_str(&mut p, g, "genre")?;
                } else {
                    p.push(0);
                }
                if let Some(lang) = language {
                    let norm_lang = normalize_language_tag(lang)?;
                    push_var_str(&mut p, &norm_lang, "language")?;
                } else {
                    p.push(0);
                }
            }
            push_tlv(&mut core, TAG_CREDITS, &p);
        }
    }

    // 0x03 SpiralModulation
    if let Some(mod_bytes) = encode_spiral_modulation(&descriptor.spiral_family)? {
        push_tlv(&mut core, TAG_SPIRAL_MODULATION, &mod_bytes);
    }

    // 0x04 ToneField
    match descriptor.payload_encoding.as_str() {
        PAYLOAD_ENCODING_RGB => {
            ensure!(
                descriptor.tone_field.is_none(),
                "rgb payload encoding must not include a tone field map"
            );
        }
        PAYLOAD_ENCODING_TONED_V3 => {
            let tf = descriptor
                .tone_field
                .as_ref()
                .context("toned-v3 payload encoding requires a tone field map")?;
            let tf_bytes = encode_tone_field_map(tf, Some(descriptor.stream_byte_length))?;
            push_tlv(&mut core, TAG_TONE_FIELD, &tf_bytes);
        }
        other => bail!("unsupported canonical payload encoding {other}"),
    }

    // 0x05 SeekAndWaveform
    if !descriptor.seek_points.is_empty() || descriptor.waveform_overview.is_some() {
        let mut p = Vec::new();
        encode_varuint(&mut p, descriptor.seek_points.len() as u64);
        let mut prev_pts = 0u64;
        let mut prev_byte = 0u32;
        for sp in &descriptor.seek_points {
            ensure!(
                sp.sample_pts >= prev_pts && sp.byte_offset >= prev_byte,
                "seek checkpoints must be monotonically non-decreasing"
            );
            encode_varuint(&mut p, sp.sample_pts - prev_pts);
            encode_varuint(&mut p, u64::from(sp.byte_offset - prev_byte));
            p.extend_from_slice(&sp.radius_q7.to_be_bytes());
            prev_pts = sp.sample_pts;
            prev_byte = sp.byte_offset;
        }
        if let Some(wf) = &descriptor.waveform_overview {
            p.push(1);
            encode_varuint(&mut p, wf.len() as u64);
            p.extend_from_slice(wf);
        } else {
            p.push(0);
        }
        push_tlv(&mut core, TAG_SEEK_AND_WAVEFORM, &p);
    }

    // 0x06 EncryptionParams
    if let Some(enc) = &descriptor.encryption_params {
        ensure!(!enc.key_id.is_empty(), "encryption key_id must not be empty");
        let mut p = Vec::with_capacity(24 + enc.key_id.len());
        p.push(enc.nte1.suite);
        p.extend_from_slice(&enc.nte1.key_epoch.to_be_bytes());
        p.extend_from_slice(&enc.nte1.stream_id);
        encode_varuint(&mut p, enc.key_id.len() as u64);
        p.extend_from_slice(&enc.key_id);
        push_tlv(&mut core, TAG_ENCRYPTION_PARAMS, &p);
    }

    Ok(core)
}

/// Canonical immutable identity preimage of a `WVR1` descriptor:
/// `"wavey.record.wvr1-core.v1\0"` + canonical immutable header scalars +
/// raw canonical wire bytes of core tags `0x01..=0x06`.
///
/// Post-press trailer tags (`0x10` `SidecarPointer`, `0x11` `RegistrarDeferred`,
/// `0x12` `LocalCacheBinding`), `PressAttestation` (`0x07`), and `fec_parity_len`
/// are excluded, breaking all post-press hash cycles.
pub fn signed_descriptor_identity_bytes(descriptor: &RecordDescriptor) -> Result<Vec<u8>> {
    ensure!(
        descriptor.stream_byte_length > 0,
        "stream_byte_length must be positive"
    );
    let profile_code = record_profile_code(&descriptor.record_profile)?;
    let groove_mode = payload_encoding_code(&descriptor.payload_encoding)?;
    let base_pitch_q16 = descriptor.resolved_base_pitch_q16();
    ensure!(base_pitch_q16 > 0, "base_pitch_q16 must be positive");
    let silent_pitch_q16 = descriptor.resolved_silent_pitch_q16();
    let core_01_06 = encode_immutable_core_tags_01_to_06(descriptor)?;

    let mut immutable_flags = 0u8;
    if descriptor.spiral_clockwise {
        immutable_flags |= WVR1_FLAG_CLOCKWISE;
    }
    if descriptor.encryption_params.is_some() {
        immutable_flags |= WVR1_FLAG_ENCRYPTED;
    }

    let mut out = Vec::with_capacity(64 + core_01_06.len());
    out.extend_from_slice(b"wavey.record.wvr1-core.v1\0");
    out.push(RECORD_DESCRIPTOR_VERSION);
    out.push(immutable_flags);
    out.push(profile_code);
    out.push(groove_mode);
    out.extend_from_slice(
        &u32::try_from(descriptor.stream_byte_length)
            .context("stream_byte_length exceeds u32")?
            .to_be_bytes(),
    );
    out.extend_from_slice(&base_pitch_q16.to_be_bytes());
    out.extend_from_slice(&descriptor.cut_inner_radius.to_be_bytes());
    out.extend_from_slice(&silent_pitch_q16.to_be_bytes());
    out.extend_from_slice(&(core_01_06.len() as u32).to_be_bytes());
    out.extend_from_slice(&core_01_06);
    Ok(out)
}

/// SHA-256 of [`signed_descriptor_identity_bytes`].
pub fn descriptor_commitment(descriptor: &RecordDescriptor) -> Result<[u8; 32]> {
    Ok(Sha256::digest(signed_descriptor_identity_bytes(descriptor)?).into())
}

fn encode_deferred_fields_payload(descriptor: &RecordDescriptor) -> Result<Vec<u8>> {
    let mut flags = 0u8;
    if descriptor.chain_anchor.is_some() {
        flags |= 1 << 0;
    }
    if !descriptor.isrcs.is_empty() {
        flags |= 1 << 1;
    }
    if descriptor.upc.is_some() {
        flags |= 1 << 2;
    }
    let mut out = Vec::new();
    out.push(flags);
    if let Some(anchor) = &descriptor.chain_anchor {
        ensure!(!anchor.is_empty(), "chain anchor must not be empty");
        encode_varuint(&mut out, anchor.len() as u64);
        out.extend_from_slice(anchor);
    }
    if !descriptor.isrcs.is_empty() {
        let ib = encode_isrc_segment(&descriptor.isrcs)?;
        encode_varuint(&mut out, ib.len() as u64);
        out.extend_from_slice(&ib);
    }
    if let Some(upc) = &descriptor.upc {
        let norm = normalize_upc(upc)?;
        push_var_str(&mut out, &norm, "barcode")?;
    }
    Ok(out)
}

pub fn deferred_identity_bytes(descriptor: &RecordDescriptor) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(b"wavey.record.deferred.v1\0");
    out.extend_from_slice(&descriptor_commitment(descriptor)?);
    let payload = encode_deferred_fields_payload(descriptor)?;
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn deferred_commitment(descriptor: &RecordDescriptor) -> Result<[u8; 32]> {
    Ok(Sha256::digest(deferred_identity_bytes(descriptor)?).into())
}

pub fn verify_deferred_attestation_commitment(descriptor: &RecordDescriptor) -> Result<()> {
    validate_deferred_group(descriptor)?;
    if let Some(attestation) = descriptor.deferred_attestation.as_ref() {
        let expected = deferred_commitment(descriptor)?;
        if attestation.release_commitment_sha256 != expected {
            bail!("deferred attestation commitment does not match descriptor's deferred fields");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Canonical WVR1 Encoder & Self-Healing Decoder
// ---------------------------------------------------------------------------

/// Encodes a [`RecordDescriptor`] into canonical `WVR1` wire bytes with an
/// explicit interleaved `GF(256)` Reed-Solomon `fec_parity_bytes` tail (`0`
/// disables FEC; [`DEFAULT_WVR1_FEC_PARITY_BYTES`] = `64` is recommended).
pub fn encode_record_descriptor_with_fec(
    descriptor: &RecordDescriptor,
    fec_parity_bytes: u16,
) -> Result<Vec<u8>> {
    ensure!(
        descriptor.stream_byte_length > 0,
        "stream byte length must be greater than zero"
    );
    validate_deferred_group(descriptor)?;
    validate_signature_set(descriptor)?;
    descriptor.validate_cache_encryption()?;

    let profile_code = record_profile_code(&descriptor.record_profile)?;
    let groove_mode = payload_encoding_code(&descriptor.payload_encoding)?;
    let base_pitch_q16 = descriptor.resolved_base_pitch_q16();
    ensure!(base_pitch_q16 > 0, "base_pitch_q16 must be positive");
    let silent_pitch_q16 = descriptor.resolved_silent_pitch_q16();

    let mut core = encode_immutable_core_tags_01_to_06(descriptor)?;

    // 0x07 PressAttestation
    if let Some(primary) = &descriptor.signed_release_reference {
        let mut p = Vec::new();
        let count = 1usize + descriptor.additional_signatures.len();
        encode_varuint(&mut p, count as u64);
        let b0 = encode_signed_release_reference(primary)?;
        encode_varuint(&mut p, b0.len() as u64);
        p.extend_from_slice(&b0);
        for extra in &descriptor.additional_signatures {
            let be = encode_signed_release_reference(extra)?;
            encode_varuint(&mut p, be.len() as u64);
            p.extend_from_slice(&be);
        }
        push_tlv(&mut core, TAG_PRESS_ATTESTATION, &p);
    }

    let core_crc = compute_descriptor_crc32(&core);
    core.extend_from_slice(&core_crc.to_be_bytes());
    let core_len = u16::try_from(core.len()).context("WVR1 core exceeds u16")?;

    // Post-Press Mutable Trailer (tags 0x10..=0x12)
    let mut trailer = Vec::new();
    let has_sidecar = if let Some(ptr) = &descriptor.bsc_pointer {
        ensure!(!ptr.is_empty(), "WVS1 sidecar pointer must not be empty");
        push_tlv(&mut trailer, TAG_SIDECAR_POINTER, ptr);
        true
    } else {
        false
    };

    let has_deferred = if let Some(att) = &descriptor.deferred_attestation {
        let mut p = encode_deferred_fields_payload(descriptor)?;
        let att_bytes = encode_signed_release_reference(att)?;
        encode_varuint(&mut p, att_bytes.len() as u64);
        p.extend_from_slice(&att_bytes);
        push_tlv(&mut trailer, TAG_REGISTRAR_DEFERRED, &p);
        true
    } else {
        false
    };

    if let Some(cache) = &descriptor.cache_encryption {
        let cb = encode_cache_encryption_descriptor(cache)?;
        push_tlv(&mut trailer, TAG_LOCAL_CACHE_BINDING, &cb);
    }

    if !trailer.is_empty() {
        let trailer_crc = compute_descriptor_crc32(&trailer);
        trailer.extend_from_slice(&trailer_crc.to_be_bytes());
    }
    let trailer_len = u16::try_from(trailer.len()).context("WVR1 trailer exceeds u16")?;

    let payload_no_fec_len = RECORD_DESCRIPTOR_PREFIX_LENGTH + core.len() + trailer.len();
    let actual_fec_len = if fec_parity_bytes > 0 {
        let stripes = (payload_no_fec_len + usize::from(fec_parity_bytes)).div_ceil(255).max(1);
        fec_parity_bytes.max((stripes * 2) as u16)
    } else {
        0
    };

    let mut flags = 0u8;
    if descriptor.spiral_clockwise {
        flags |= WVR1_FLAG_CLOCKWISE;
    }
    if descriptor.encryption_params.is_some() {
        flags |= WVR1_FLAG_ENCRYPTED;
    }
    if has_sidecar {
        flags |= WVR1_FLAG_HAS_SIDECAR;
    }
    if has_deferred {
        flags |= WVR1_FLAG_HAS_DEFERRED;
    }
    if actual_fec_len > 0 {
        flags |= WVR1_FLAG_HAS_FEC;
    }

    let mut out = Vec::with_capacity(payload_no_fec_len + usize::from(actual_fec_len));
    out.extend_from_slice(RECORD_DESCRIPTOR_MAGIC);
    out.push(RECORD_DESCRIPTOR_VERSION);
    out.push(flags);
    out.push(profile_code);
    out.push(groove_mode);
    out.extend_from_slice(&core_len.to_be_bytes());
    out.extend_from_slice(&trailer_len.to_be_bytes());
    out.extend_from_slice(
        &u32::try_from(descriptor.stream_byte_length)
            .context("stream_byte_length exceeds u32")?
            .to_be_bytes(),
    );
    out.extend_from_slice(&base_pitch_q16.to_be_bytes());
    out.extend_from_slice(&descriptor.cut_inner_radius.to_be_bytes());
    out.extend_from_slice(&actual_fec_len.to_be_bytes());
    out.extend_from_slice(&silent_pitch_q16.to_be_bytes());
    let prefix_crc = compute_descriptor_crc32(&out[..28]);
    out.extend_from_slice(&prefix_crc.to_be_bytes());
    debug_assert_eq!(out.len(), RECORD_DESCRIPTOR_PREFIX_LENGTH);

    out.extend_from_slice(&core);
    out.extend_from_slice(&trailer);

    if actual_fec_len > 0 {
        let parity = encode_interleaved_rs_parity(&out, usize::from(actual_fec_len))?;
        out.extend_from_slice(&parity);
    }

    Ok(out)
}

/// Encodes a [`RecordDescriptor`] into canonical `WVR1` wire bytes using
/// `descriptor.fec_parity_len` if non-zero, or [`DEFAULT_WVR1_FEC_PARITY_BYTES`]
/// (`64 B`) by default.
pub fn encode_record_descriptor_bytes(descriptor: &RecordDescriptor) -> Result<Vec<u8>> {
    let fec = if descriptor.fec_parity_len > 0 {
        descriptor.fec_parity_len
    } else {
        DEFAULT_WVR1_FEC_PARITY_BYTES
    };
    encode_record_descriptor_with_fec(descriptor, fec)
}

pub fn decode_descriptor_prefix(bytes: &[u8]) -> Result<DescriptorPrefix> {
    if bytes.len() < RECORD_DESCRIPTOR_PREFIX_LENGTH {
        bail!("WVR1 descriptor prefix is too short");
    }
    if &bytes[..4] != RECORD_DESCRIPTOR_MAGIC {
        bail!("record descriptor magic mismatch (expected WVR1)");
    }
    let version = bytes[4];
    if version != RECORD_DESCRIPTOR_VERSION {
        bail!(
            "WVR1 descriptor version mismatch: expected {}, got {}",
            RECORD_DESCRIPTOR_VERSION,
            version
        );
    }
    let flags = bytes[5];
    if flags & !WVR1_KNOWN_FLAGS != 0 {
        bail!("WVR1 descriptor prefix carries unknown flags 0x{flags:02x}");
    }
    let profile_code = bytes[6];
    let _ = record_profile_from_code(profile_code)?;
    let groove_mode = bytes[7];
    let _ = payload_encoding_from_code(groove_mode)?;

    let core_len = usize::from(u16::from_be_bytes([bytes[8], bytes[9]]));
    let trailer_len = usize::from(u16::from_be_bytes([bytes[10], bytes[11]]));
    let audio_byte_len = u32::from_be_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let base_pitch_q16 = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let cut_inner_radius = u16::from_be_bytes([bytes[20], bytes[21]]);
    let fec_parity_len = usize::from(u16::from_be_bytes([bytes[22], bytes[23]]));
    let silent_pitch_q16 = u32::from_be_bytes(bytes[24..28].try_into().unwrap());
    let prefix_crc32 = u32::from_be_bytes(bytes[28..32].try_into().unwrap());

    let expected_crc = compute_descriptor_crc32(&bytes[..28]);
    if prefix_crc32 != expected_crc {
        bail!("WVR1 prefix CRC32 mismatch");
    }
    if core_len < 4 {
        bail!("WVR1 core_len ({core_len}) is smaller than 4-byte CRC32");
    }
    if trailer_len != 0 && trailer_len < 4 {
        bail!("WVR1 non-empty trailer_len ({trailer_len}) is smaller than 4-byte CRC32");
    }
    if audio_byte_len == 0 {
        bail!("WVR1 audio_byte_len must be non-zero");
    }
    if base_pitch_q16 == 0 {
        bail!("WVR1 base_pitch_q16 must be non-zero");
    }
    if ((flags & WVR1_FLAG_HAS_FEC) != 0) != (fec_parity_len > 0) {
        bail!("WVR1 FLAG_HAS_FEC disagrees with fec_parity_len");
    }

    Ok(DescriptorPrefix {
        version,
        flags,
        profile_code,
        groove_mode,
        core_len,
        trailer_len,
        audio_byte_len,
        base_pitch_q16,
        cut_inner_radius,
        fec_parity_len,
        silent_pitch_q16,
        prefix_crc32,
    })
}

/// Decodes a `WVR1` descriptor buffer, automatically healing unknown byte/pixel
/// corruptions using the trailing interleaved `GF(256)` Reed-Solomon parity
/// block when present. Returns `(descriptor, repaired_symbol_count)`.
pub fn decode_and_repair_record_descriptor_bytes(
    raw_bytes: &[u8],
) -> Result<(RecordDescriptor, usize)> {
    ensure!(
        raw_bytes.len() >= RECORD_DESCRIPTOR_PREFIX_LENGTH,
        "WVR1 descriptor buffer is shorter than 32-byte prefix"
    );

    let mut working = raw_bytes.to_vec();
    let mut repaired_symbols = 0usize;

    // Attempt prefix parse; if prefix_crc32 failed, peek lengths at 8..12 & 22..24
    // and attempt RS self-healing across the entire envelope before giving up!
    if decode_descriptor_prefix(&working).is_err() {
        let core_guess = usize::from(u16::from_be_bytes([working[8], working[9]]));
        let trailer_guess = usize::from(u16::from_be_bytes([working[10], working[11]]));
        let fec_guess = usize::from(u16::from_be_bytes([working[22], working[23]]));
        let data_end = RECORD_DESCRIPTOR_PREFIX_LENGTH
            .saturating_add(core_guess)
            .saturating_add(trailer_guess);
        let total_guess = data_end.saturating_add(fec_guess);
        if fec_guess >= 2 && total_guess <= working.len() {
            let (data_slice, rest) = working[..total_guess].split_at_mut(data_end);
            if let Ok(fixed) = repair_interleaved_rs_in_place(data_slice, rest) {
                repaired_symbols += fixed;
            }
        }
    }

    let prefix = decode_descriptor_prefix(&working)?;
    let payload_end = prefix.payload_len();
    let total_end = prefix.total_wire_len();
    ensure!(
        working.len() >= payload_end,
        "WVR1 descriptor payload is truncated ({} < {})",
        working.len(),
        payload_end
    );

    // Check core & trailer CRCs; if either fails and FEC parity bytes are available, heal!
    let core_crc_ok = |buf: &[u8]| -> bool {
        let core_slice = &buf[RECORD_DESCRIPTOR_PREFIX_LENGTH..RECORD_DESCRIPTOR_PREFIX_LENGTH + prefix.core_len];
        let (body, crc_b) = core_slice.split_at(core_slice.len() - 4);
        compute_descriptor_crc32(body) == u32::from_be_bytes(crc_b.try_into().unwrap())
    };
    let trailer_crc_ok = |buf: &[u8]| -> bool {
        if prefix.trailer_len == 0 {
            return true;
        }
        let start = RECORD_DESCRIPTOR_PREFIX_LENGTH + prefix.core_len;
        let tr_slice = &buf[start..start + prefix.trailer_len];
        let (body, crc_b) = tr_slice.split_at(tr_slice.len() - 4);
        compute_descriptor_crc32(body) == u32::from_be_bytes(crc_b.try_into().unwrap())
    };

    if (!core_crc_ok(&working) || !trailer_crc_ok(&working))
        && prefix.fec_parity_len >= 2
        && working.len() >= total_end
    {
        let (data_slice, parity_slice) = working[..total_end].split_at_mut(payload_end);
        let fixed = repair_interleaved_rs_in_place(data_slice, parity_slice)
            .context("WVR1 Reed-Solomon FEC repair failed")?;
        repaired_symbols += fixed;
    }

    // Re-validate prefix, core CRC, and trailer CRC after any FEC repair!
    let prefix = decode_descriptor_prefix(&working)?;
    ensure!(core_crc_ok(&working), "WVR1 immutable core CRC32 mismatch");
    ensure!(
        trailer_crc_ok(&working),
        "WVR1 post-press trailer CRC32 mismatch"
    );

    let record_profile = record_profile_from_code(prefix.profile_code)?;
    let payload_encoding = payload_encoding_from_code(prefix.groove_mode)?;
    let spiral_clockwise = prefix.spiral_clockwise();
    let b_value = prefix.b_value();
    let silent_b_value = if prefix.silent_pitch_q16 > 0 {
        pitch_per_turn_q16_to_b_value(prefix.silent_pitch_q16)
    } else {
        0.0
    };

    // Parse Core Tags (strictly ascending 0x01..=0x0F)
    let core_body = &working
        [RECORD_DESCRIPTOR_PREFIX_LENGTH..RECORD_DESCRIPTOR_PREFIX_LENGTH + prefix.core_len - 4];
    let mut core_cursor = ByteCursor::new(core_body);
    let mut prev_tag: Option<u8> = None;

    let mut release_id = None;
    let mut created_at = None;
    let mut playback_speed = None;
    let mut playback_rpm_centi = None;
    let mut centre_hole = None;
    let mut side_topology = None;
    let mut matrix_number = None;
    let mut run_out_tone = None;
    let mut silent_groove = None;

    let mut title = None;
    let mut artist = None;
    let mut label = None;
    let mut catalog_number = None;
    let mut copyright_year = None;
    let mut copyright_holder = None;
    let mut composition_copyright = None;
    let mut artwork_credit = None;
    let mut canonical_url = None;
    let mut license = None;
    let mut track_credits = Vec::new();
    let mut press_isrcs = Vec::new();
    let mut press_upc = None;
    let mut release_date = None;
    let mut iswcs = Vec::new();
    let mut content_advisory = None;
    let mut genre = None;
    let mut language = None;

    let mut spiral_family = SpiralFamily::Archimedean;
    let mut tone_field = None;
    let mut seek_points = Vec::new();
    let mut waveform_overview = None;
    let mut encryption_params = None;
    let mut signed_release_reference = None;
    let mut additional_signatures = Vec::new();

    while core_cursor.remaining() > 0 {
        let tag = core_cursor.read_u8("WVR1 core tag")?;
        ensure!(
            (0x01..=0x0F).contains(&tag),
            "WVR1 core tag 0x{tag:02x} outside 0x01..=0x0F"
        );
        if let Some(prev) = prev_tag {
            ensure!(
                tag > prev,
                "WVR1 core tags must be strictly ascending (0x{tag:02x} after 0x{prev:02x})"
            );
        }
        prev_tag = Some(tag);
        let len = usize::try_from(core_cursor.read_varuint("WVR1 core tag length")?)
            .context("WVR1 core tag length overflow")?;
        let payload = core_cursor.read_bytes(len, "WVR1 core tag payload")?;

        match tag {
            TAG_RELEASE_IDENTITY => {
                let mut pc = ByteCursor::new(payload);
                let flags = pc.read_u8("ReleaseIdentity flags")?;
                if flags & (1 << 0) != 0 {
                    let mut rid = [0u8; 16];
                    rid.copy_from_slice(pc.read_bytes(16, "release_id")?);
                    release_id = Some(rid);
                }
                if flags & (1 << 1) != 0 {
                    created_at = Some(pc.read_varuint("created_at")?);
                }
                if flags & (1 << 2) != 0 {
                    let code = pc.read_u8("playback_speed code")?;
                    let custom = if code == 3 {
                        Some(pc.read_u32be("custom milli-RPM")?)
                    } else {
                        None
                    };
                    let sp = PlaybackSpeed::from_wire(code, custom)?;
                    playback_rpm_centi = rpm_to_centi(sp.as_f64_rpm()).ok();
                    playback_speed = Some(sp);
                }
                if flags & (1 << 3) != 0 {
                    centre_hole = Some(CentreHoleKind::from_wire_code(pc.read_u8("centre_hole")?)?);
                }
                if flags & (1 << 4) != 0 {
                    let tl = usize::try_from(pc.read_varuint("side_topology len")?)?;
                    side_topology = Some(decode_side_topology(pc.read_bytes(tl, "side_topology")?)?);
                }
                if flags & (1 << 5) != 0 {
                    let s = pc.read_var_str("matrix_number")?;
                    ensure!(s.len() <= 256, "matrix_number exceeds 256 bytes");
                    matrix_number = Some(s);
                }
                if flags & (1 << 6) != 0 {
                    let b = pc.read_bytes(3, "run_out_tone")?;
                    run_out_tone = Some([b[0], b[1], b[2]]);
                }
                if flags & (1 << 7) != 0 {
                    let sl = usize::try_from(pc.read_varuint("silent_groove len")?)?;
                    silent_groove = Some(decode_silent_groove_extent(
                        pc.read_bytes(sl, "silent_groove")?,
                    )?);
                }
                ensure!(pc.remaining() == 0, "trailing bytes in TAG_RELEASE_IDENTITY");
            }
            TAG_CREDITS => {
                let mut pc = ByteCursor::new(payload);
                let mask = pc.read_u16be("Credits presence mask")?;
                if mask & (1 << 0) != 0 {
                    title = Some(pc.read_var_str("title")?);
                }
                if mask & (1 << 1) != 0 {
                    artist = Some(pc.read_var_str("artist")?);
                }
                if mask & (1 << 2) != 0 {
                    label = Some(pc.read_var_str("label")?);
                }
                if mask & (1 << 3) != 0 {
                    catalog_number = Some(pc.read_var_str("catalog_number")?);
                }
                if mask & (1 << 4) != 0 {
                    copyright_year = Some(pc.read_u16be("copyright_year")?);
                }
                if mask & (1 << 5) != 0 {
                    copyright_holder = Some(pc.read_var_str("copyright_holder")?);
                }
                if mask & (1 << 6) != 0 {
                    let cl = usize::try_from(pc.read_varuint("composition_copyright len")?)?;
                    composition_copyright = Some(decode_composition_copyright(
                        pc.read_bytes(cl, "composition_copyright")?,
                    )?);
                }
                if mask & (1 << 7) != 0 {
                    artwork_credit = Some(pc.read_var_str("artwork_credit")?);
                }
                if mask & (1 << 8) != 0 {
                    canonical_url = Some(pc.read_var_str("canonical_url")?);
                }
                if mask & (1 << 9) != 0 {
                    license = Some(pc.read_var_str("license")?);
                }
                if mask & (1 << 10) != 0 {
                    let tcl = usize::try_from(pc.read_varuint("track_credits len")?)?;
                    track_credits = decode_track_credits(pc.read_bytes(tcl, "track_credits")?)?;
                }
                if mask & (1 << 11) != 0 {
                    let il = usize::try_from(pc.read_varuint("press_isrcs len")?)?;
                    press_isrcs = decode_isrc_segment(pc.read_bytes(il, "press_isrcs")?)?;
                }
                if mask & (1 << 12) != 0 {
                    let raw_upc = pc.read_var_str("press_upc")?;
                    press_upc = Some(normalize_upc(&raw_upc)?);
                }
                if mask & (1 << 13) != 0 {
                    let raw_rd = pc.read_var_str("release_date")?;
                    release_date = Some(normalize_release_date(&raw_rd)?);
                }
                if mask & (1 << 14) != 0 {
                    let wl = usize::try_from(pc.read_varuint("iswcs len")?)?;
                    iswcs = decode_iswc_segment(pc.read_bytes(wl, "iswcs")?)?;
                }
                if mask & (1 << 15) != 0 {
                    let adv = ContentAdvisory::from_wire_code(pc.read_u8("content_advisory")?)?;
                    let gl = usize::try_from(pc.read_varuint("genre len")?)?;
                    let g = if gl > 0 {
                        ensure!(gl <= 128, "genre exceeds 128 UTF-8 bytes");
                        let s = std::str::from_utf8(pc.read_bytes(gl, "genre")?)
                            .context("genre is not valid UTF-8")?;
                        ensure!(!s.chars().any(char::is_control), "genre contains control characters");
                        Some(s.to_owned())
                    } else {
                        None
                    };
                    let ll = usize::try_from(pc.read_varuint("language len")?)?;
                    let lang = if ll > 0 {
                        let s = std::str::from_utf8(pc.read_bytes(ll, "language")?)
                            .context("language is not valid UTF-8")?;
                        Some(normalize_language_tag(s)?)
                    } else {
                        None
                    };
                    ensure!(
                        adv.is_some() || g.is_some() || lang.is_some(),
                        "editorial block in TAG_CREDITS must not be empty"
                    );
                    content_advisory = adv;
                    genre = g;
                    language = lang;
                }
                ensure!(pc.remaining() == 0, "trailing bytes in TAG_CREDITS");
            }
            TAG_SPIRAL_MODULATION => {
                spiral_family = decode_spiral_modulation(payload)?;
            }
            TAG_TONE_FIELD => {
                tone_field = Some(decode_tone_field_map(
                    payload,
                    Some(prefix.audio_byte_len),
                )?);
            }
            TAG_SEEK_AND_WAVEFORM => {
                let mut pc = ByteCursor::new(payload);
                let count = usize::try_from(pc.read_varuint("seek checkpoint count")?)?;
                ensure!(count <= 16_384, "seek checkpoint count exceeds limit");
                let mut pts = 0u64;
                let mut boff = 0u32;
                for _ in 0..count {
                    pts = pts
                        .checked_add(pc.read_varuint("seek pts delta")?)
                        .context("seek pts overflow")?;
                    let bdelta = u32::try_from(pc.read_varuint("seek byte delta")?)?;
                    boff = boff.checked_add(bdelta).context("seek byte overflow")?;
                    let radius_q7 = pc.read_u16be("seek radius_q7")?;
                    seek_points.push(SeekCheckpoint {
                        sample_pts: pts,
                        byte_offset: boff,
                        radius_q7,
                    });
                }
                let has_wf = pc.read_u8("waveform presence")?;
                if has_wf == 1 {
                    let wfl = usize::try_from(pc.read_varuint("waveform overview len")?)?;
                    waveform_overview = Some(pc.read_bytes(wfl, "waveform overview")?.to_vec());
                } else {
                    ensure!(has_wf == 0, "invalid waveform presence byte {has_wf}");
                }
                ensure!(pc.remaining() == 0, "trailing bytes in TAG_SEEK_AND_WAVEFORM");
            }
            TAG_ENCRYPTION_PARAMS => {
                let mut pc = ByteCursor::new(payload);
                let suite = pc.read_u8("NTE1 suite")?;
                let key_epoch = pc.read_u16be("NTE1 key_epoch")?;
                let mut stream_id = [0u8; 16];
                stream_id.copy_from_slice(pc.read_bytes(16, "NTE1 stream_id")?);
                let kl = usize::try_from(pc.read_varuint("NTE1 key_id len")?)?;
                ensure!(kl > 0, "NTE1 key_id must not be empty");
                let key_id = pc.read_bytes(kl, "NTE1 key_id")?.to_vec();
                ensure!(pc.remaining() == 0, "trailing bytes in TAG_ENCRYPTION_PARAMS");
                encryption_params = Some(Wvr1EncryptionParams {
                    nte1: Nte1StreamHeader {
                        suite,
                        key_epoch,
                        stream_id,
                    },
                    key_id,
                });
            }
            TAG_PRESS_ATTESTATION => {
                let mut pc = ByteCursor::new(payload);
                let count = usize::try_from(pc.read_varuint("attestation signature count")?)?;
                ensure!(count >= 1 && count <= 64, "invalid attestation count {count}");
                let l0 = usize::try_from(pc.read_varuint("primary signature len")?)?;
                signed_release_reference = Some(decode_signed_release_reference(
                    pc.read_bytes(l0, "primary signature")?,
                )?);
                for _ in 1..count {
                    let le = usize::try_from(pc.read_varuint("extra signature len")?)?;
                    additional_signatures.push(decode_signed_release_reference(
                        pc.read_bytes(le, "extra signature")?,
                    )?);
                }
                ensure!(pc.remaining() == 0, "trailing bytes in TAG_PRESS_ATTESTATION");
            }
            _ => {}
        }
    }

    // Parse Post-Press Mutable Trailer (tags 0x10..=0x1F)
    let mut bsc_pointer = None;
    let mut chain_anchor = None;
    let mut isrcs = Vec::new();
    let mut upc = None;
    let mut deferred_attestation = None;
    let mut cache_encryption = None;

    if prefix.trailer_len > 0 {
        let tr_start = RECORD_DESCRIPTOR_PREFIX_LENGTH + prefix.core_len;
        let tr_body = &working[tr_start..tr_start + prefix.trailer_len - 4];
        let mut tr_cursor = ByteCursor::new(tr_body);
        let mut prev_tr_tag: Option<u8> = None;

        while tr_cursor.remaining() > 0 {
            let tag = tr_cursor.read_u8("WVR1 trailer tag")?;
            ensure!(
                (0x10..=0x1F).contains(&tag),
                "WVR1 trailer tag 0x{tag:02x} outside 0x10..=0x1F"
            );
            if let Some(prev) = prev_tr_tag {
                ensure!(
                    tag > prev,
                    "WVR1 trailer tags must be strictly ascending (0x{tag:02x} after 0x{prev:02x})"
                );
            }
            prev_tr_tag = Some(tag);
            let len = usize::try_from(tr_cursor.read_varuint("WVR1 trailer tag length")?)
                .context("WVR1 trailer tag length overflow")?;
            let payload = tr_cursor.read_bytes(len, "WVR1 trailer tag payload")?;

            match tag {
                TAG_SIDECAR_POINTER => {
                    ensure!(!payload.is_empty(), "empty TAG_SIDECAR_POINTER");
                    bsc_pointer = Some(payload.to_vec());
                }
                TAG_REGISTRAR_DEFERRED => {
                    let mut pc = ByteCursor::new(payload);
                    let dflags = pc.read_u8("RegistrarDeferred flags")?;
                    ensure!(dflags & 0xF8 == 0, "unknown RegistrarDeferred flags");
                    if dflags & (1 << 0) != 0 {
                        let al = usize::try_from(pc.read_varuint("chain_anchor len")?)?;
                        ensure!(al > 0, "chain_anchor must not be empty");
                        chain_anchor = Some(pc.read_bytes(al, "chain_anchor")?.to_vec());
                    }
                    if dflags & (1 << 1) != 0 {
                        let il = usize::try_from(pc.read_varuint("isrcs len")?)?;
                        isrcs = decode_isrc_segment(pc.read_bytes(il, "isrcs")?)?;
                    }
                    if dflags & (1 << 2) != 0 {
                        let raw_upc = pc.read_var_str("barcode")?;
                        upc = Some(normalize_upc(&raw_upc)?);
                    }
                    let att_len = usize::try_from(pc.read_varuint("deferred_attestation len")?)?;
                    deferred_attestation = Some(decode_signed_release_reference(
                        pc.read_bytes(att_len, "deferred_attestation")?,
                    )?);
                    ensure!(pc.remaining() == 0, "trailing bytes in TAG_REGISTRAR_DEFERRED");
                }
                TAG_LOCAL_CACHE_BINDING => {
                    cache_encryption = Some(decode_cache_encryption_descriptor(payload)?);
                }
                _ => {}
            }
        }
    }

    match payload_encoding.as_str() {
        PAYLOAD_ENCODING_RGB => {
            ensure!(
                tone_field.is_none(),
                "rgb payload encoding must not include a tone field map"
            );
        }
        PAYLOAD_ENCODING_TONED_V3 => {
            let tf = tone_field
                .as_ref()
                .context("toned-v3 payload encoding requires a tone field map")?;
            validate_tone_field(tf, Some(prefix.audio_byte_len))?;
        }
        other => bail!("unsupported canonical payload encoding {other}"),
    }

    let descriptor = RecordDescriptor {
        version: prefix.version,
        checksum_protected: true,
        b_value_bits: b_value.to_bits(),
        base_pitch_q16: prefix.base_pitch_q16,
        cut_inner_radius: prefix.cut_inner_radius,
        silent_groove_b_value_bits: silent_b_value.to_bits(),
        silent_pitch_q16: prefix.silent_pitch_q16,
        fec_parity_len: prefix.fec_parity_len as u16,
        spiral_family,
        spiral_clockwise,
        record_profile,
        stream_byte_length: prefix.audio_byte_len,
        payload_encoding,
        title,
        artist,
        release_id,
        catalog_number,
        label,
        artwork_credit,
        canonical_url,
        license,
        created_at,
        copyright_year,
        copyright_holder,
        signed_release_reference,
        bsc_pointer,
        tone_field,
        seek_points,
        waveform_overview,
        encryption_params,
        cache_encryption,
        chain_anchor,
        additional_signatures,
        isrcs,
        upc,
        deferred_attestation,
        lead_out_geometry_revision: LEAD_OUT_GEOMETRY_REVISION,
        run_out_tone,
        silent_groove,
        playback_speed,
        playback_rpm_centi,
        side_topology,
        centre_hole,
        matrix_number,
        composition_copyright,
        track_credits,
        press_isrcs,
        press_upc,
        release_date,
        iswcs,
        content_advisory,
        genre,
        language,
    };

    validate_deferred_group(&descriptor)?;
    validate_signature_set(&descriptor)?;
    Ok((descriptor, repaired_symbols))
}

pub fn decode_record_descriptor_bytes(bytes: &[u8]) -> Result<RecordDescriptor> {
    decode_and_repair_record_descriptor_bytes(bytes).map(|(desc, _)| desc)
}

// ---------------------------------------------------------------------------
// Partial-Stream & Raster Helpers
// ---------------------------------------------------------------------------

pub fn metadata_pixel_count_for_byte_length(byte_length: usize) -> usize {
    byte_length
        .saturating_mul(8)
        .div_ceil(METADATA_BITS_PER_PIXEL as usize)
}

pub fn metadata_byte_capacity_for_pixel_count(pixel_count: usize) -> usize {
    pixel_count.saturating_mul(METADATA_BITS_PER_PIXEL as usize) / 8
}

/// Returns the frozen IEC 60098 lead-out geometry revision (`4`).
pub fn lead_out_geometry_revision_from_partial_stream(_bytes: &[u8]) -> u8 {
    LEAD_OUT_GEOMETRY_REVISION
}

/// Reads `spiral_clockwise` directly from byte `5` of a partial `WVR1` stream.
pub fn spiral_clockwise_from_partial_stream(bytes: &[u8]) -> Option<bool> {
    if bytes.len() < 6 || bytes.get(0..4) != Some(RECORD_DESCRIPTOR_MAGIC.as_slice()) {
        return None;
    }
    Some((bytes[5] & WVR1_FLAG_CLOCKWISE) != 0)
}

/// Scans `TAG_SPIRAL_MODULATION` (`0x03`) from a partial `WVR1` lead-in stream
/// when a huge descriptor spills into the run-out trailer.
pub fn spiral_family_from_partial_stream(bytes: &[u8]) -> Option<SpiralFamily> {
    if bytes.len() <= RECORD_DESCRIPTOR_PREFIX_LENGTH
        || bytes.get(0..4) != Some(RECORD_DESCRIPTOR_MAGIC.as_slice())
    {
        return None;
    }
    let core_len = usize::from(u16::from_be_bytes([bytes[8], bytes[9]]));
    if core_len < 4 {
        return None;
    }
    let core_end = (RECORD_DESCRIPTOR_PREFIX_LENGTH + core_len - 4).min(bytes.len());
    let body = bytes.get(RECORD_DESCRIPTOR_PREFIX_LENGTH..core_end)?;
    let mut offset = 0usize;
    while offset < body.len() {
        let tag = body[offset];
        offset += 1;
        let (len, vlen) = decode_varuint(body, offset, "partial tag len").ok()?;
        offset += vlen;
        let len = usize::try_from(len).ok()?;
        let end = offset.checked_add(len)?;
        if end > body.len() {
            return None;
        }
        if tag == TAG_SPIRAL_MODULATION {
            return decode_spiral_modulation(&body[offset..end]).ok();
        }
        if tag > TAG_SPIRAL_MODULATION {
            return Some(SpiralFamily::Archimedean);
        }
        offset = end;
    }
    None
}

pub fn metadata_bytes_from_rgba(
    rgba: &[u8],
    indices: &[usize],
    byte_length: usize,
    label: &str,
) -> Result<Vec<u8>> {
    let pixel_count = metadata_pixel_count_for_byte_length(byte_length);
    if indices.len() < pixel_count {
        bail!("{label} spiral capacity is too small");
    }

    let bits = METADATA_BITS_PER_PIXEL;
    let mut bytes = Vec::with_capacity(byte_length);
    let mut acc = 0u32;
    let mut acc_bits = 0u32;

    for &pixel_index in indices.iter().take(pixel_count) {
        let rgba_index = pixel_index
            .checked_mul(4)
            .context("metadata RGBA index overflow")?;
        if rgba_index + 3 >= rgba.len() {
            bail!("{label} spiral pixel index is outside RGBA buffer");
        }
        if rgba[rgba_index + 3] == 0 {
            bail!("{label} spiral pixel is empty");
        }
        let level = metadata_level_from_rgb(
            rgba[rgba_index],
            rgba[rgba_index + 1],
            rgba[rgba_index + 2],
        );
        acc = (acc << bits) | level;
        acc_bits += bits;
        while acc_bits >= 8 && bytes.len() < byte_length {
            bytes.push((acc >> (acc_bits - 8)) as u8);
            acc_bits -= 8;
            acc &= (1 << acc_bits) - 1;
        }
    }

    if bytes.len() < byte_length {
        bail!("{label} spiral did not yield {byte_length} bytes");
    }
    Ok(bytes)
}

pub fn record_profile_code(record_profile: &str) -> Result<u8> {
    match record_profile {
        RECORD_PROFILE_SINGLE45 => Ok(RECORD_PROFILE_SINGLE45_CODE),
        RECORD_PROFILE_LP => Ok(RECORD_PROFILE_LP_CODE),
        RECORD_PROFILE_TEN => Ok(RECORD_PROFILE_TEN_CODE),
        other => bail!("unsupported canonical record profile {other}"),
    }
}

pub fn record_profile_from_code(code: u8) -> Result<String> {
    match code {
        RECORD_PROFILE_SINGLE45_CODE => Ok(RECORD_PROFILE_SINGLE45.to_string()),
        RECORD_PROFILE_LP_CODE => Ok(RECORD_PROFILE_LP.to_string()),
        RECORD_PROFILE_TEN_CODE => Ok(RECORD_PROFILE_TEN.to_string()),
        other => bail!("unknown record profile code {other}"),
    }
}

pub fn payload_encoding_code(payload_encoding: &str) -> Result<u8> {
    match payload_encoding {
        PAYLOAD_ENCODING_RGB => Ok(PAYLOAD_ENCODING_RGB_CODE),
        PAYLOAD_ENCODING_TONED_V3 => Ok(PAYLOAD_ENCODING_TONED_V3_CODE),
        other => bail!("unsupported canonical payload encoding {other}"),
    }
}

pub fn payload_encoding_from_code(code: u8) -> Result<String> {
    match code {
        PAYLOAD_ENCODING_RGB_CODE => Ok(PAYLOAD_ENCODING_RGB.to_string()),
        PAYLOAD_ENCODING_TONED_V3_CODE => Ok(PAYLOAD_ENCODING_TONED_V3.to_string()),
        other => bail!("unknown payload encoding code {other}"),
    }
}

const RELEASE_ID_TAGGED_PREFIX: &str = "rel_";
const RELEASE_ID_ULID_TEXT_LENGTH: usize = 26;
const CROCKFORD_BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

pub fn release_id_to_bytes(text: &str) -> Result<[u8; RELEASE_ID_LENGTH]> {
    let ulid_text = text
        .strip_prefix(RELEASE_ID_TAGGED_PREFIX)
        .context("release ID is missing the rel_ prefix")?;
    if ulid_text.len() != RELEASE_ID_ULID_TEXT_LENGTH {
        bail!("release ID must be 26 Crockford Base32 characters");
    }
    let mut bits: u128 = 0;
    for (index, byte) in ulid_text.bytes().enumerate() {
        let upper = byte.to_ascii_uppercase();
        let digit = CROCKFORD_BASE32
            .iter()
            .position(|&candidate| candidate == upper)
            .context("release ID contains a non-canonical Crockford Base32 character")?;
        if index == 0 && digit > 7 {
            bail!("release ID exceeds the 128-bit ULID range");
        }
        bits = (bits << 5) | digit as u128;
    }
    Ok(bits.to_be_bytes())
}

pub fn release_id_to_text(bytes: [u8; RELEASE_ID_LENGTH]) -> String {
    let mut value = u128::from_be_bytes(bytes);
    let mut chars = [b'0'; RELEASE_ID_ULID_TEXT_LENGTH];
    for index in (0..RELEASE_ID_ULID_TEXT_LENGTH).rev() {
        chars[index] = CROCKFORD_BASE32[(value & 0x1f) as usize];
        value >>= 5;
    }
    let mut text =
        String::with_capacity(RELEASE_ID_TAGGED_PREFIX.len() + RELEASE_ID_ULID_TEXT_LENGTH);
    text.push_str(RELEASE_ID_TAGGED_PREFIX);
    text.push_str(std::str::from_utf8(&chars).expect("Crockford Base32 alphabet is ASCII"));
    text
}

pub fn compute_descriptor_crc32(bytes: &[u8]) -> u32 {
    record_core::crc32_ieee(bytes)
}

#[derive(Clone, Copy)]
struct ByteCursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> ByteCursor<'a> {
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
        let bytes = self.read_bytes(2, label)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_u32be(&mut self, label: &str) -> Result<u32> {
        let bytes = self.read_bytes(4, label)?;
        Ok(u32::from_be_bytes(bytes.try_into().unwrap()))
    }

    fn read_varuint(&mut self, label: &str) -> Result<u64> {
        let (val, consumed) = decode_varuint(self.bytes, self.offset, label)?;
        self.offset += consumed;
        Ok(val)
    }

    fn read_bytes(&mut self, length: usize, label: &str) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(length)
            .with_context(|| format!("{label} length overflow"))?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .with_context(|| format!("{label} is truncated"))?;
        self.offset = end;
        Ok(bytes)
    }

    fn read_var_str(&mut self, label: &str) -> Result<String> {
        let len = usize::try_from(self.read_varuint(&format!("{label} len"))?)?;
        ensure!(len > 0, "{label} must not be empty");
        let slice = self.read_bytes(len, label)?;
        let s = std::str::from_utf8(slice).with_context(|| format!("{label} is not UTF-8"))?;
        ensure!(
            !s.chars().any(char::is_control),
            "{label} contains control characters"
        );
        Ok(s.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_descriptor() -> RecordDescriptor {
        let b = pitch_per_turn_q16_to_b_value(131_072);
        let cells: Vec<[u8; 3]> = (0..16 * 16)
            .map(|i| {
                let gx = (i % 16) as u8;
                let gy = (i / 16) as u8;
                [
                    bytes2rgb::dequantize_5bit(bytes2rgb::quantize_5bit(gx * 16)),
                    bytes2rgb::dequantize_5bit(bytes2rgb::quantize_5bit(gy * 16)),
                    bytes2rgb::dequantize_5bit(bytes2rgb::quantize_5bit(140)),
                ]
            })
            .collect();
        RecordDescriptor {
            version: RECORD_DESCRIPTOR_VERSION,
            checksum_protected: true,
            b_value_bits: b.to_bits(),
            base_pitch_q16: 131_072,
            cut_inner_radius: 175,
            silent_groove_b_value_bits: b.to_bits(),
            silent_pitch_q16: 131_072,
            fec_parity_len: 64,
            spiral_family: SpiralFamily::LoudnessVariPitch {
                depth: 0.25,
                contour: vec![1, 3, 12, 15, 4, 9, 14],
            },
            spiral_clockwise: false,
            record_profile: RECORD_PROFILE_SINGLE45.to_owned(),
            stream_byte_length: 48_000,
            payload_encoding: PAYLOAD_ENCODING_TONED_V3.to_owned(),
            title: Some("Midnight Dubplate".to_owned()),
            artist: Some("Wavey Sound System".to_owned()),
            release_id: Some(release_id_to_bytes("rel_01JXWQ7H6K8V4Z2T9M3N5C1BPA").unwrap()),
            catalog_number: Some("WV-001".to_owned()),
            label: Some("Wavey Records".to_owned()),
            artwork_credit: Some("Studio 576".to_owned()),
            canonical_url: Some("https://yl.vin/k7m3p-9tx4q-1".to_owned()),
            license: Some("CC-BY-NC-4.0".to_owned()),
            created_at: Some(1_765_000_000),
            copyright_year: Some(2026),
            copyright_holder: Some("Wavey Inc".to_owned()),
            signed_release_reference: None,
            bsc_pointer: None,
            tone_field: Some(ToneFieldDescriptor {
                grid_size: 16,
                bits_per_pixel: 18,
                feedback_q8: 168,
                gap_lightness_q8: 24,
                raw_8bit_cells: false,
                cells,
                gap_switch_offsets: vec![12_000, 15_000],
            }),
            seek_points: vec![
                SeekCheckpoint {
                    sample_pts: 0,
                    byte_offset: 0,
                    radius_q7: 277 * 128,
                },
                SeekCheckpoint {
                    sample_pts: 64_000 * 10,
                    byte_offset: 15_000,
                    radius_q7: 220 * 128,
                },
            ],
            waveform_overview: Some(vec![10, 40, 120, 240, 180, 90]),
            encryption_params: None,
            cache_encryption: None,
            chain_anchor: None,
            additional_signatures: vec![],
            isrcs: vec![],
            upc: None,
            deferred_attestation: None,
            lead_out_geometry_revision: LEAD_OUT_GEOMETRY_REVISION,
            run_out_tone: Some([24, 24, 28]),
            silent_groove: None,
            playback_speed: Some(PlaybackSpeed::Rpm45),
            playback_rpm_centi: Some(4500),
            side_topology: Some(SideTopology {
                side: "A".to_owned(),
                disc_number: 1,
                disc_count: 1,
                set_id: None,
            }),
            centre_hole: Some(CentreHoleKind::SmallSpindle),
            matrix_number: Some("WV-001-A1".to_owned()),
            composition_copyright: Some(CompositionCopyright {
                year: 2026,
                holder: "Wavey Publishing".to_owned(),
            }),
            track_credits: vec![TrackCredit {
                track_index: 0,
                artist: Some("Wavey Sound System".to_owned()),
                credits: Some("Cut at 45 RPM".to_owned()),
            }],
            press_isrcs: vec![],
            press_upc: None,
            release_date: Some("2026-12-13".to_owned()),
            iswcs: vec![TrackIswc {
                track_index: 0,
                code: "T0345246801".to_owned(),
            }],
            content_advisory: Some(ContentAdvisory::Clean),
            genre: Some("UK Garage".to_owned()),
            language: Some("en-GB".to_owned()),
        }
    }

    #[test]
    fn wvr1_round_trips_without_brotli_and_stays_compact() {
        let mut desc = sample_descriptor();
        let press_hash = descriptor_commitment(&desc).unwrap();
        desc.signed_release_reference = Some(SignedReleaseReference::ed25519(
            press_hash,
            b"key_press_01".to_vec(),
            vec![0xAA; 64],
        ));

        let wire = encode_record_descriptor_bytes(&desc).unwrap();
        assert_eq!(&wire[0..4], b"WVR1");
        assert!(wire.len() < 700, "expected compact WVR1 < 700 B, got {} B", wire.len());

        let decoded = decode_record_descriptor_bytes(&wire).unwrap();
        assert_eq!(decoded.title, desc.title);
        assert_eq!(decoded.spiral_family, desc.spiral_family);
        assert_eq!(decoded.tone_field, desc.tone_field);
        assert_eq!(decoded.seek_points, desc.seek_points);
        assert_eq!(decoded.resolved_centre_hole(), CentreHoleKind::SmallSpindle);
        assert_eq!(decoded.resolved_playback_speed().unwrap(), PlaybackSpeed::Rpm45);
    }

    #[test]
    fn post_press_trailer_updates_never_mutate_descriptor_commitment() {
        let mut desc = sample_descriptor();
        let initial_press_commitment = descriptor_commitment(&desc).unwrap();
        desc.signed_release_reference = Some(SignedReleaseReference::ed25519(
            initial_press_commitment,
            b"key_press".to_vec(),
            vec![0x11; 64],
        ));

        // Attach post-press WVS1 sidecar pointer, ISRC/GTIN deferred registration, and WVC1 cache binding!
        desc.bsc_pointer = Some(vec![0x57, 0x56, 0x53, 0x31, 1, 2, 3, 4]);
        desc.isrcs = vec![TrackIsrc {
            track_index: 0,
            code: "GBAYE2600001".to_owned(),
        }];
        desc.upc = Some("036000291452".to_owned());
        let def_hash = deferred_commitment(&desc).unwrap();
        desc.deferred_attestation = Some(SignedReleaseReference::ed25519(
            def_hash,
            b"key_registrar".to_vec(),
            vec![0x22; 64],
        ));
        desc.cache_encryption = Some(CacheEncryptionDescriptor {
            version: 1,
            algorithm: CacheEncryptionAlgorithm::XChaCha20Poly1305,
            key_derivation: CacheKeyDerivation::HkdfSha256,
            secret: vec![0x77; 32],
        });

        // The immutable press commitment is 100% UNCHANGED!
        assert_eq!(
            descriptor_commitment(&desc).unwrap(),
            initial_press_commitment
        );
        verify_deferred_attestation_commitment(&desc).unwrap();

        let wire = encode_record_descriptor_bytes(&desc).unwrap();
        let decoded = decode_record_descriptor_bytes(&wire).unwrap();
        assert_eq!(
            descriptor_commitment(&decoded).unwrap(),
            initial_press_commitment
        );
        verify_deferred_attestation_commitment(&decoded).unwrap();
        assert_eq!(decoded.bsc_pointer, desc.bsc_pointer);
        assert_eq!(decoded.upc.as_deref(), Some("036000291452"));
    }

    #[test]
    fn wvr1_reed_solomon_fec_self_heals_scratches_in_prefix_core_and_trailer() {
        let mut desc = sample_descriptor();
        desc.bsc_pointer = Some(vec![9, 8, 7, 6, 5, 4]);
        let mut wire = encode_record_descriptor_with_fec(&desc, 80).unwrap();

        // Corrupt 2 bytes in the 32-byte prefix (breaking prefix_crc32!) and 20 contiguous bytes in the core!
        wire[14] ^= 0xFF;
        wire[25] ^= 0x55;
        for b in &mut wire[60..80] {
            *b ^= 0xAA;
        }

        let (healed_desc, fixed) = decode_and_repair_record_descriptor_bytes(&wire).unwrap();
        assert_eq!(fixed, 22);
        assert_eq!(healed_desc.title, desc.title);
        assert_eq!(healed_desc.tone_field, desc.tone_field);
        assert_eq!(healed_desc.bsc_pointer, desc.bsc_pointer);
    }

    #[test]
    fn wvc1_cache_envelope_converges_and_authenticates() {
        let mut desc = sample_descriptor();
        desc.cache_encryption = Some(CacheEncryptionDescriptor {
            version: 1,
            algorithm: CacheEncryptionAlgorithm::XChaCha20Poly1305,
            key_derivation: CacheKeyDerivation::HkdfSha256,
            secret: vec![0x33; 32],
        });
        let ctx = CacheEncryptionContext {
            protocol_version: 1,
            cache_format_version: 1,
            cache_store_name: "wavey-pcm-cache".to_owned(),
            cache_key: "rev-0".to_owned(),
            chunk_index: 0,
            packet_offset: 0,
            plaintext_length: 16,
            codec_identifier: "ECDC".to_owned(),
        };
        let env1 = encrypt_cache_envelope(&desc, &ctx, b"decoded-pcm-0000").unwrap();
        let env2 = encrypt_cache_envelope(&desc, &ctx, b"decoded-pcm-0000").unwrap();
        assert_eq!(env1, env2);
        assert_eq!(&env1[0..4], b"WVC1");
        let plain = decrypt_cache_envelope(&desc, &ctx, &env1).unwrap();
        assert_eq!(plain, b"decoded-pcm-0000");
    }

    #[test]
    fn press_time_isrc_gtin_iswc_and_editorial_round_trip_without_deferred_attestation() {
        assert_eq!(normalize_isrc("ISRC: gb-aye-26-00001").unwrap(), "GBAYE2600001");
        assert_eq!(format_isrc("GBAYE2600001").unwrap(), "GB-AYE-26-00001");
        assert_eq!(normalize_iswc("ISWC T-034.524.680-1").unwrap(), "T0345246801");
        assert_eq!(format_iswc("T0345246801").unwrap(), "T-034.524.680-1");
        assert!(normalize_iswc("T-034.524.680-2").is_err());
        assert_eq!(normalize_upc("5061137990003").unwrap(), "5061137990003");
        assert_eq!(normalize_release_date("2024-07-22").unwrap(), "2024-07-22");
        assert!(normalize_release_date("2025-02-29").is_err());

        let mut desc = sample_descriptor();
        desc.press_isrcs = vec![TrackIsrc {
            track_index: 0,
            code: "GB-AYE-26-00001".to_owned(),
        }];
        desc.press_upc = Some("5061137990003".to_owned());
        desc.content_advisory = Some(ContentAdvisory::Explicit);

        let wire = encode_record_descriptor_bytes(&desc).unwrap();
        let decoded = decode_record_descriptor_bytes(&wire).unwrap();
        assert_eq!(decoded.effective_isrcs()[0].code, "GBAYE2600001");
        assert_eq!(decoded.effective_upc(), Some("5061137990003"));
        assert_eq!(decoded.release_date.as_deref(), Some("2026-12-13"));
        assert_eq!(decoded.iswcs[0].code, "T0345246801");
        assert_eq!(decoded.content_advisory, Some(ContentAdvisory::Explicit));
        assert_eq!(decoded.genre.as_deref(), Some("UK Garage"));
        assert_eq!(decoded.language.as_deref(), Some("en-GB"));
    }
}
