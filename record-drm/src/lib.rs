// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Quantum-safe lossless Tape DRM (`BTD1` / `BTE1`) for Bitneedle picture records.
//!
//! Keeps the picture-record EnCodec groove (`BRS1`) completely open for viral offline playback
//! while sealing the lossless studio master (`BTE1`) under a 256-bit Tape Content Key (`TCK`)
//! encapsulated to each authorized device's full 1,216-byte X-Wing (`X25519 + ML-KEM-768`)
//! public key inside the record's `BSC1` sidecar (`BTD1`).
//!
//! See `docs/TAPE_DRM_SPECIFICATION.md` for the complete wire format and security boundary.

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
#[cfg(feature = "wasm")]
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hkdf::Hkdf;
use ml_kem::kem::Decapsulate;
use ml_kem::{B32, Ciphertext, EncapsulateDeterministic, EncodedSizeUser, KemCore, MlKem768};
use serde::{Deserialize, Serialize};
use sha2::{Digest as Sha2Digest, Sha256};
use sha3::digest::{ExtendableOutput, Update, XofReader};
use sha3::{Sha3_256, Shake256};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};

#[cfg(feature = "wasm")]
use wasm_bindgen::prelude::*;

// ---------------------------------------------------------------------------
// Constants — IETF X-Wing (draft-connolly-cfrg-xwing-kem) + BTD1 + BTE1
// ---------------------------------------------------------------------------

/// Official X-Wing combiner label: `\.//^\` (6 bytes)
const XWING_LABEL: &[u8; 6] = b"\\.//^\\";
pub const XWING_SEED_LEN: usize = 32;
pub const MLKEM768_EK_LEN: usize = 1184;
pub const MLKEM768_CT_LEN: usize = 1088;
pub const X25519_KEY_LEN: usize = 32;
pub const XWING_PK_LEN: usize = MLKEM768_EK_LEN + X25519_KEY_LEN; // 1216 bytes
pub const XWING_CT_LEN: usize = MLKEM768_CT_LEN + X25519_KEY_LEN; // 1120 bytes
pub const XWING_SS_LEN: usize = 32;

pub const BTD1_MAGIC: &[u8; 4] = b"BTD1";
pub const BTD1_VERSION: u8 = 1;
pub const BTD1_SUITE_XWING_XCHACHA_ED25519: u8 = 1;
pub const BTD1_FLAG_FULL_PK_EMBEDDED: u16 = 1 << 0;
pub const BTD1_FLAG_TRANSFERABLE: u16 = 1 << 1;
pub const BTD1_HKDF_INFO: &[u8] = b"bitneedle-tape-drm-v1";
pub const BTD1_WRAPPED_TCK_LEN: usize = 24 + 32 + 16; // 72 bytes
pub const BTD1_ISSUER_KEY_ID_LEN: usize = 8;
pub const BTD1_ED25519_SIG_LEN: usize = 64;
pub const BTD1_SIDECAR_ITEM_NAME: &str = "bitneedle-tape-drm.bin";
pub const BTD1_SIDECAR_ITEM_MIME: &str = "application/vnd.bitneedle.tape-drm";

pub const BTE1_MAGIC: &[u8; 4] = b"BTE1";
pub const BTE1_VERSION: u8 = 1;
pub const BTE1_HEADER_LEN: usize = 4 + 1 + 1 + 4 + 32 + 24; // 66 bytes

#[cfg(feature = "wasm")]
fn to_js_err(err: anyhow::Error) -> JsValue {
    JsValue::from_str(&format!("{err:#}"))
}

fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode_exact<const N: usize>(s: &str, label: &str) -> Result<[u8; N]> {
    let clean = s.trim().strip_prefix("0x").unwrap_or(s.trim());
    if clean.len() != N * 2 {
        bail!("{label} must be {} hex chars (got {})", N * 2, clean.len());
    }
    let mut out = [0u8; N];
    let bytes = clean.as_bytes();
    for i in 0..N {
        let hi = hex_nibble(bytes[i * 2])
            .with_context(|| format!("invalid hex in {label}"))?;
        let lo = hex_nibble(bytes[i * 2 + 1])
            .with_context(|| format!("invalid hex in {label}"))?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => bail!("invalid hex character"),
    }
}

// ---------------------------------------------------------------------------
// IETF X-Wing (`ML-KEM-768 + X25519`)
// ---------------------------------------------------------------------------

fn xwing_expand_seed(seed: &[u8; XWING_SEED_LEN]) -> (B32, B32, [u8; 32]) {
    let mut xof = Shake256::default();
    xof.update(seed);
    let mut reader = xof.finalize_xof();
    let mut expanded = [0u8; 96];
    reader.read(&mut expanded);

    let mut d = [0u8; 32];
    let mut z = [0u8; 32];
    let mut sk_x = [0u8; 32];
    d.copy_from_slice(&expanded[0..32]);
    z.copy_from_slice(&expanded[32..64]);
    sk_x.copy_from_slice(&expanded[64..96]);
    (B32::from(d), B32::from(z), sk_x)
}

fn xwing_combine(
    ss_m: &[u8; 32],
    ss_x: &[u8; 32],
    ct_x: &[u8; 32],
    pk_x: &[u8; 32],
) -> [u8; 32] {
    let mut h = Sha3_256::new();
    Sha2Digest::update(&mut h, ss_m);
    Sha2Digest::update(&mut h, ss_x);
    Sha2Digest::update(&mut h, ct_x);
    Sha2Digest::update(&mut h, pk_x);
    Sha2Digest::update(&mut h, XWING_LABEL);
    let digest = h.finalize();
    let mut ss = [0u8; 32];
    ss.copy_from_slice(&digest);
    ss
}

pub fn xwing_public_key_from_seed(seed_bytes: &[u8]) -> Result<[u8; XWING_PK_LEN]> {
    let seed: [u8; 32] = seed_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("X-Wing seed must be 32 bytes"))?;
    let (d, z, sk_x_bytes) = xwing_expand_seed(&seed);
    let (_dk_m, ek_m) = MlKem768::generate_deterministic(&d, &z);
    let ek_m_bytes = ek_m.as_bytes();
    let sk_x = X25519StaticSecret::from(sk_x_bytes);
    let pk_x = X25519PublicKey::from(&sk_x);

    let mut pk = [0u8; XWING_PK_LEN];
    pk[..MLKEM768_EK_LEN].copy_from_slice(ek_m_bytes.as_slice());
    pk[MLKEM768_EK_LEN..].copy_from_slice(pk_x.as_bytes());
    Ok(pk)
}

pub fn xwing_encapsulate(
    pk_bytes: &[u8],
    random64: &[u8],
) -> Result<([u8; XWING_CT_LEN], [u8; XWING_SS_LEN])> {
    if pk_bytes.len() != XWING_PK_LEN {
        bail!("X-Wing public key must be {XWING_PK_LEN} bytes (got {})", pk_bytes.len());
    }
    if random64.len() != 64 {
        bail!("X-Wing encapsulation randomness must be 64 bytes");
    }

    let mut m_arr = [0u8; 32];
    m_arr.copy_from_slice(&random64[0..32]);
    let mut ek_x_arr = [0u8; 32];
    ek_x_arr.copy_from_slice(&random64[32..64]);

    let ek_m_encoded = ml_kem::Encoded::<<MlKem768 as KemCore>::EncapsulationKey>::try_from(
        &pk_bytes[..MLKEM768_EK_LEN],
    )
    .map_err(|_| anyhow::anyhow!("invalid ML-KEM-768 encapsulation key length"))?;
    let ek_m = <MlKem768 as KemCore>::EncapsulationKey::from_bytes(&ek_m_encoded);
    let (ct_m, ss_m_key) = ek_m
        .encapsulate_deterministic(&B32::from(m_arr))
        .map_err(|_| anyhow::anyhow!("ML-KEM-768 encapsulation failed"))?;

    let mut pk_x_arr = [0u8; 32];
    pk_x_arr.copy_from_slice(&pk_bytes[MLKEM768_EK_LEN..]);
    let pk_x = X25519PublicKey::from(pk_x_arr);

    let sk_e = X25519StaticSecret::from(ek_x_arr);
    let ct_x = X25519PublicKey::from(&sk_e);
    let ss_x = sk_e.diffie_hellman(&pk_x);

    let mut ss_m = [0u8; 32];
    ss_m.copy_from_slice(ss_m_key.as_slice());
    let ss = xwing_combine(&ss_m, ss_x.as_bytes(), ct_x.as_bytes(), pk_x.as_bytes());

    let mut ct = [0u8; XWING_CT_LEN];
    ct[..MLKEM768_CT_LEN].copy_from_slice(ct_m.as_slice());
    ct[MLKEM768_CT_LEN..].copy_from_slice(ct_x.as_bytes());
    Ok((ct, ss))
}

pub fn xwing_decapsulate(seed_bytes: &[u8], ct_bytes: &[u8]) -> Result<[u8; XWING_SS_LEN]> {
    let seed: [u8; 32] = seed_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("X-Wing seed must be 32 bytes"))?;
    if ct_bytes.len() != XWING_CT_LEN {
        bail!("X-Wing ciphertext must be {XWING_CT_LEN} bytes (got {})", ct_bytes.len());
    }

    let (d, z, sk_x_bytes) = xwing_expand_seed(&seed);
    let (dk_m, _ek_m) = MlKem768::generate_deterministic(&d, &z);
    let sk_x = X25519StaticSecret::from(sk_x_bytes);
    let pk_x = X25519PublicKey::from(&sk_x);

    let ct_m = Ciphertext::<MlKem768>::try_from(&ct_bytes[..MLKEM768_CT_LEN])
        .map_err(|_| anyhow::anyhow!("invalid ML-KEM-768 ciphertext length"))?;
    let ss_m_key = dk_m
        .decapsulate(&ct_m)
        .map_err(|_| anyhow::anyhow!("ML-KEM-768 decapsulation failed"))?;

    let mut ct_x_arr = [0u8; 32];
    ct_x_arr.copy_from_slice(&ct_bytes[MLKEM768_CT_LEN..]);
    let ct_x = X25519PublicKey::from(ct_x_arr);
    let ss_x = sk_x.diffie_hellman(&ct_x);

    let mut ss_m = [0u8; 32];
    ss_m.copy_from_slice(ss_m_key.as_slice());
    let ss = xwing_combine(&ss_m, ss_x.as_bytes(), ct_x.as_bytes(), pk_x.as_bytes());
    Ok(ss)
}

// ---------------------------------------------------------------------------
// BTD1 — Bitneedle Tape DRM Capsule
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Btd1BuildParams {
    pub edition_id_hex: String,
    pub release_binding_hash_hex: String,
    #[serde(default)]
    pub edition_number: u32,
    #[serde(default)]
    pub edition_total: u32,
    #[serde(default = "default_max_devices")]
    pub max_devices: u8,
    #[serde(default = "default_slot_epoch")]
    pub slot_epoch: u32,
    #[serde(default = "default_transferable")]
    pub transferable: bool,
    #[serde(default)]
    pub tape_url: String,
}

fn default_max_devices() -> u8 {
    3
}
fn default_slot_epoch() -> u32 {
    1
}
fn default_transferable() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Btd1ParsedSummary {
    pub valid: bool,
    pub signature_verified: Option<bool>,
    pub version: u8,
    pub suite_id: u8,
    pub suite_name: String,
    pub flags: u16,
    pub full_pk_embedded: bool,
    pub transferable: bool,
    pub max_devices: u8,
    pub slot_epoch: u32,
    pub edition_id_hex: String,
    pub edition_number: u32,
    pub edition_total: u32,
    pub release_binding_hash_hex: String,
    pub tape_url: String,
    pub owner_pk_base64: String,
    pub owner_pk_sha256_hex: String,
    pub issuer_key_id_hex: String,
    pub byte_length: usize,
}

struct ParsedBtd1Raw<'a> {
    version: u8,
    suite_id: u8,
    flags: u16,
    max_devices: u8,
    slot_epoch: u32,
    edition_id: [u8; 16],
    edition_number: u32,
    edition_total: u32,
    release_binding_hash: [u8; 32],
    tape_url: String,
    owner_pk: &'a [u8],
    kem_ciphertext: &'a [u8],
    wrapped_tck: &'a [u8],
    issuer_key_id: [u8; 8],
    issuer_sig: [u8; 64],
    signed_prefix: &'a [u8],
    aad_header: &'a [u8],
}

fn derive_btd1_kek(shared_secret: &[u8; 32], release_binding_hash: &[u8; 32]) -> Result<[u8; 32]> {
    let hk = Hkdf::<Sha256>::new(Some(release_binding_hash), shared_secret);
    let mut kek = [0u8; 32];
    hk.expand(BTD1_HKDF_INFO, &mut kek)
        .map_err(|_| anyhow::anyhow!("HKDF expand failed"))?;
    Ok(kek)
}

fn issuer_key_id_from_pk(verifying_key: &VerifyingKey) -> [u8; 8] {
    let digest = Sha256::digest(verifying_key.as_bytes());
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

fn parse_btd1_raw(bytes: &[u8]) -> Result<ParsedBtd1Raw<'_>> {
    let min_fixed = 4 + 1 + 1 + 2 + 1 + 4 + 16 + 4 + 4 + 32 + 2;
    if bytes.len() < min_fixed + XWING_PK_LEN + XWING_CT_LEN + BTD1_WRAPPED_TCK_LEN + 8 + 64 {
        bail!("BTD1 capsule truncated ({} bytes)", bytes.len());
    }
    if &bytes[0..4] != BTD1_MAGIC {
        bail!("invalid BTD1 magic");
    }
    let version = bytes[4];
    if version != BTD1_VERSION {
        bail!("unsupported BTD1 version {version}");
    }
    let suite_id = bytes[5];
    if suite_id != BTD1_SUITE_XWING_XCHACHA_ED25519 {
        bail!("unsupported BTD1 suite {suite_id}");
    }
    let flags = u16::from_be_bytes([bytes[6], bytes[7]]);
    if (flags & BTD1_FLAG_FULL_PK_EMBEDDED) == 0 {
        bail!("BTD1 v1 requires full public key embedded");
    }
    let max_devices = bytes[8];
    if max_devices == 0 {
        bail!("BTD1 max_devices must be >= 1");
    }
    let slot_epoch = u32::from_be_bytes(bytes[9..13].try_into()?);
    let mut edition_id = [0u8; 16];
    edition_id.copy_from_slice(&bytes[13..29]);
    let edition_number = u32::from_be_bytes(bytes[29..33].try_into()?);
    let edition_total = u32::from_be_bytes(bytes[33..37].try_into()?);
    let mut release_binding_hash = [0u8; 32];
    release_binding_hash.copy_from_slice(&bytes[37..69]);

    let tape_url_len = u16::from_be_bytes([bytes[69], bytes[70]]) as usize;
    let url_end = 71 + tape_url_len;
    let expected_total = url_end + XWING_PK_LEN + XWING_CT_LEN + BTD1_WRAPPED_TCK_LEN + 8 + 64;
    if bytes.len() != expected_total {
        bail!(
            "BTD1 capsule length mismatch: expected {expected_total}, got {}",
            bytes.len()
        );
    }
    let tape_url = std::str::from_utf8(&bytes[71..url_end])
        .context("invalid UTF-8 in BTD1 tape_url")?
        .to_string();

    let pk_end = url_end + XWING_PK_LEN;
    let ct_end = pk_end + XWING_CT_LEN;
    let wrap_end = ct_end + BTD1_WRAPPED_TCK_LEN;
    let key_id_end = wrap_end + BTD1_ISSUER_KEY_ID_LEN;

    let owner_pk = &bytes[url_end..pk_end];
    let kem_ciphertext = &bytes[pk_end..ct_end];
    let wrapped_tck = &bytes[ct_end..wrap_end];
    let mut issuer_key_id = [0u8; 8];
    issuer_key_id.copy_from_slice(&bytes[wrap_end..key_id_end]);
    let mut issuer_sig = [0u8; 64];
    issuer_sig.copy_from_slice(&bytes[key_id_end..expected_total]);

    Ok(ParsedBtd1Raw {
        version,
        suite_id,
        flags,
        max_devices,
        slot_epoch,
        edition_id,
        edition_number,
        edition_total,
        release_binding_hash,
        tape_url,
        owner_pk,
        kem_ciphertext,
        wrapped_tck,
        issuer_key_id,
        issuer_sig,
        signed_prefix: &bytes[..key_id_end],
        aad_header: &bytes[..pk_end],
    })
}

pub fn build_signed_btd1_capsule(
    params: &Btd1BuildParams,
    owner_pk: &[u8],
    tck: &[u8],
    issuer_sk_seed: &[u8],
    random88: &[u8],
) -> Result<Vec<u8>> {
    if owner_pk.len() != XWING_PK_LEN {
        bail!("owner_pk must be {XWING_PK_LEN} bytes");
    }
    if tck.len() != 32 {
        bail!("TCK must be 32 bytes");
    }
    if random88.len() != 88 {
        bail!("random88 must be 88 bytes (64 encap + 24 nonce)");
    }
    if params.max_devices == 0 || params.max_devices > 32 {
        bail!("max_devices must be between 1 and 32");
    }
    let edition_id = hex_decode_exact::<16>(&params.edition_id_hex, "editionIdHex")?;
    let release_binding_hash =
        hex_decode_exact::<32>(&params.release_binding_hash_hex, "releaseBindingHashHex")?;
    let issuer_seed: [u8; 32] = issuer_sk_seed
        .try_into()
        .map_err(|_| anyhow::anyhow!("issuer secret key seed must be 32 bytes"))?;
    let signing_key = SigningKey::from_bytes(&issuer_seed);
    let verifying_key = signing_key.verifying_key();
    let issuer_key_id = issuer_key_id_from_pk(&verifying_key);

    let url_bytes = params.tape_url.as_bytes();
    if url_bytes.len() > 512 {
        bail!("tape_url too long");
    }

    let mut flags = BTD1_FLAG_FULL_PK_EMBEDDED;
    if params.transferable {
        flags |= BTD1_FLAG_TRANSFERABLE;
    }

    let (ct, ss) = xwing_encapsulate(owner_pk, &random88[0..64])?;
    let kek = derive_btd1_kek(&ss, &release_binding_hash)?;

    let total_len =
        71 + url_bytes.len() + XWING_PK_LEN + XWING_CT_LEN + BTD1_WRAPPED_TCK_LEN + 8 + 64;
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(BTD1_MAGIC);
    out.push(BTD1_VERSION);
    out.push(BTD1_SUITE_XWING_XCHACHA_ED25519);
    out.extend_from_slice(&flags.to_be_bytes());
    out.push(params.max_devices);
    out.extend_from_slice(&params.slot_epoch.to_be_bytes());
    out.extend_from_slice(&edition_id);
    out.extend_from_slice(&params.edition_number.to_be_bytes());
    out.extend_from_slice(&params.edition_total.to_be_bytes());
    out.extend_from_slice(&release_binding_hash);
    out.extend_from_slice(&(url_bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(url_bytes);
    out.extend_from_slice(owner_pk);

    let cipher = XChaCha20Poly1305::new(Key::from_slice(&kek));
    let nonce = XNonce::from_slice(&random88[64..88]);
    let ct_tck = cipher
        .encrypt(
            nonce,
            Payload {
                msg: tck,
                aad: &out,
            },
        )
        .map_err(|_| anyhow::anyhow!("XChaCha20-Poly1305 TCK wrap failed"))?;
    if ct_tck.len() != 32 + 16 {
        bail!("unexpected wrapped TCK ciphertext length");
    }

    out.extend_from_slice(&ct);
    out.extend_from_slice(&random88[64..88]);
    out.extend_from_slice(&ct_tck);
    out.extend_from_slice(&issuer_key_id);

    let sig: Signature = signing_key.sign(&out);
    out.extend_from_slice(&sig.to_bytes());
    Ok(out)
}

fn verify_btd1_signature(parsed: &ParsedBtd1Raw<'_>, issuer_pk_bytes: &[u8]) -> Result<bool> {
    let pk_arr: [u8; 32] = issuer_pk_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("issuer public key must be 32 bytes"))?;
    let vk = VerifyingKey::from_bytes(&pk_arr)
        .map_err(|_| anyhow::anyhow!("invalid Ed25519 issuer public key"))?;
    let sig = Signature::from_bytes(&parsed.issuer_sig);
    Ok(vk.verify(parsed.signed_prefix, &sig).is_ok())
}

pub fn parse_btd1_summary(
    bytes: &[u8],
    issuer_pk: Option<&[u8]>,
) -> Result<Btd1ParsedSummary> {
    let parsed = parse_btd1_raw(bytes)?;
    let sig_ok = match issuer_pk {
        Some(pk) if !pk.is_empty() => Some(verify_btd1_signature(&parsed, pk)?),
        _ => None,
    };
    let pk_hash = Sha256::digest(parsed.owner_pk);
    Ok(Btd1ParsedSummary {
        valid: sig_ok.unwrap_or(true),
        signature_verified: sig_ok,
        version: parsed.version,
        suite_id: parsed.suite_id,
        suite_name: "X-Wing (X25519 + ML-KEM-768) / XChaCha20-Poly1305".to_string(),
        flags: parsed.flags,
        full_pk_embedded: (parsed.flags & BTD1_FLAG_FULL_PK_EMBEDDED) != 0,
        transferable: (parsed.flags & BTD1_FLAG_TRANSFERABLE) != 0,
        max_devices: parsed.max_devices,
        slot_epoch: parsed.slot_epoch,
        edition_id_hex: hex_encode(&parsed.edition_id),
        edition_number: parsed.edition_number,
        edition_total: parsed.edition_total,
        release_binding_hash_hex: hex_encode(&parsed.release_binding_hash),
        tape_url: parsed.tape_url,
        owner_pk_base64: BASE64_STD.encode(parsed.owner_pk),
        owner_pk_sha256_hex: hex_encode(&pk_hash),
        issuer_key_id_hex: hex_encode(&parsed.issuer_key_id),
        byte_length: bytes.len(),
    })
}

pub fn unlock_btd1_capsule(
    bytes: &[u8],
    device_seed: &[u8],
    expected_release_binding_hex: Option<&str>,
    issuer_pk: Option<&[u8]>,
) -> Result<[u8; 32]> {
    let parsed = parse_btd1_raw(bytes)?;
    if let Some(pk) = issuer_pk {
        if !pk.is_empty() && !verify_btd1_signature(&parsed, pk)? {
            bail!("BTD1 issuer signature verification failed");
        }
    }
    if let Some(expected_hex) = expected_release_binding_hex {
        if !expected_hex.trim().is_empty() {
            let expected = hex_decode_exact::<32>(expected_hex, "expectedReleaseBindingHashHex")?;
            if expected != parsed.release_binding_hash {
                bail!("BTD1 capsule is bound to a different release");
            }
        }
    }
    let device_pk = xwing_public_key_from_seed(device_seed)?;
    if device_pk.as_slice() != parsed.owner_pk {
        bail!("This device is not authorized for the lossless tape on this record");
    }

    let ss = xwing_decapsulate(device_seed, parsed.kem_ciphertext)?;
    let kek = derive_btd1_kek(&ss, &parsed.release_binding_hash)?;
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&kek));
    let nonce = XNonce::from_slice(&parsed.wrapped_tck[0..24]);
    let pt = cipher
        .decrypt(
            nonce,
            Payload {
                msg: &parsed.wrapped_tck[24..],
                aad: parsed.aad_header,
            },
        )
        .map_err(|_| anyhow::anyhow!("Failed to unwrap lossless tape key"))?;
    let tck: [u8; 32] = pt
        .try_into()
        .map_err(|_| anyhow::anyhow!("unwrapped TCK length mismatch"))?;
    Ok(tck)
}

// ---------------------------------------------------------------------------
// BTE1 — Encrypted Lossless Tape Envelope (`XChaCha20-Poly1305`)
// ---------------------------------------------------------------------------

pub fn seal_tape_bte1(
    tck: &[u8],
    release_binding_hash_hex: &str,
    chunk_index: u32,
    plaintext: &[u8],
    nonce24: &[u8],
) -> Result<Vec<u8>> {
    if tck.len() != 32 {
        bail!("TCK must be 32 bytes");
    }
    if nonce24.len() != 24 {
        bail!("nonce must be 24 bytes");
    }
    let binding = hex_decode_exact::<32>(release_binding_hash_hex, "releaseBindingHashHex")?;

    let mut header = Vec::with_capacity(BTE1_HEADER_LEN);
    header.extend_from_slice(BTE1_MAGIC);
    header.push(BTE1_VERSION);
    header.push(1);
    header.extend_from_slice(&chunk_index.to_be_bytes());
    header.extend_from_slice(&binding);
    header.extend_from_slice(nonce24);

    let cipher = XChaCha20Poly1305::new(Key::from_slice(tck));
    let ct = cipher
        .encrypt(
            XNonce::from_slice(nonce24),
            Payload {
                msg: plaintext,
                aad: &header,
            },
        )
        .map_err(|_| anyhow::anyhow!("BTE1 tape encryption failed"))?;

    let mut out = Vec::with_capacity(header.len() + ct.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ct);
    Ok(out)
}

pub fn open_tape_bte1(
    tck: &[u8],
    expected_binding_hex: &str,
    expected_chunk_index: u32,
    envelope: &[u8],
) -> Result<Vec<u8>> {
    if tck.len() != 32 {
        bail!("TCK must be 32 bytes");
    }
    if envelope.len() < BTE1_HEADER_LEN + 16 {
        bail!("BTE1 envelope truncated");
    }
    if &envelope[0..4] != BTE1_MAGIC {
        bail!("invalid BTE1 magic");
    }
    if envelope[4] != BTE1_VERSION || envelope[5] != 1 {
        bail!("unsupported BTE1 version or algorithm");
    }
    let chunk_index = u32::from_be_bytes(envelope[6..10].try_into()?);
    if chunk_index != expected_chunk_index {
        bail!("BTE1 chunk index mismatch");
    }
    let expected_binding = hex_decode_exact::<32>(expected_binding_hex, "releaseBindingHashHex")?;
    if &envelope[10..42] != expected_binding.as_slice() {
        bail!("BTE1 release binding hash mismatch");
    }
    let header = &envelope[..BTE1_HEADER_LEN];
    let nonce = XNonce::from_slice(&envelope[42..66]);
    let cipher = XChaCha20Poly1305::new(Key::from_slice(tck));
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &envelope[BTE1_HEADER_LEN..],
                aad: header,
            },
        )
        .map_err(|_| anyhow::anyhow!("BTE1 tape decryption failed"))
}

// ---------------------------------------------------------------------------
// Generic AEAD Key Wrap (at-rest TCK wrapping)
// ---------------------------------------------------------------------------

pub fn wrap_key_aead(
    kek32: &[u8],
    aad: &[u8],
    plaintext: &[u8],
    nonce24: &[u8],
) -> Result<Vec<u8>> {
    if kek32.len() != 32 || nonce24.len() != 24 {
        bail!("wrap_key_aead expects 32-byte KEK and 24-byte nonce");
    }
    let cipher = XChaCha20Poly1305::new(Key::from_slice(kek32));
    let ct = cipher
        .encrypt(
            XNonce::from_slice(nonce24),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("AEAD wrap failed"))?;
    let mut out = Vec::with_capacity(24 + ct.len());
    out.extend_from_slice(nonce24);
    out.extend_from_slice(&ct);
    Ok(out)
}

pub fn unwrap_key_aead(kek32: &[u8], aad: &[u8], wrapped: &[u8]) -> Result<Vec<u8>> {
    if kek32.len() != 32 || wrapped.len() < 24 + 16 {
        bail!("invalid wrapped key input");
    }
    let cipher = XChaCha20Poly1305::new(Key::from_slice(kek32));
    cipher
        .decrypt(
            XNonce::from_slice(&wrapped[..24]),
            Payload {
                msg: &wrapped[24..],
                aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("AEAD unwrap failed"))
}

// ---------------------------------------------------------------------------
// PNG + WVS1 Sidecar Helpers (enabled under `feature = "png"`)
// ---------------------------------------------------------------------------

#[cfg(feature = "png")]
pub fn record_release_binding_hash_hex(png_bytes: &[u8]) -> Result<String> {
    let (_profile, mut descriptor) =
        record_decode::decode_record_descriptor_from_png(png_bytes, None)
            .context("could not decode WVR1 descriptor from PNG")?;
    // Exclude mutable sidecar pointer and cache-encryption trailer segment so the
    // release commitment stays invariant before stamping, after Device 1 stamping,
    // and after Device 2..N re-stamping on transfer.
    descriptor.bsc_pointer = None;
    descriptor.cache_encryption = None;
    record_descriptor::cache_encryption_record_binding_hash_hex(&descriptor)
        .context("could not compute record binding hash")
}

#[cfg(feature = "png")]
pub fn decode_record_descriptor_summary_json(png_bytes: &[u8]) -> Result<String> {
    let (profile, descriptor) =
        record_decode::decode_record_descriptor_from_png(png_bytes, None)
            .context("could not decode WVR1 descriptor from PNG")?;
    Ok(serde_json::json!({
        "recordProfile": profile,
        "title": descriptor.title,
        "artist": descriptor.artist,
        "label": descriptor.label,
        "catalogNumber": descriptor.catalog_number,
        "copyrightYear": descriptor.copyright_year,
        "copyrightHolder": descriptor.copyright_holder,
        "releaseId": descriptor.release_id,
    })
    .to_string())
}

#[cfg(feature = "png")]
pub fn embed_btd1_in_record_png(
    png_bytes: &[u8],
    btd1_bytes: &[u8],
) -> Result<(Vec<u8>, serde_json::Value)> {
    let _ = parse_btd1_raw(btd1_bytes)?;

    let mut items: Vec<serde_json::Value> = Vec::new();
    if let Ok(Some(inspection)) = record_sidecar::inspect_record_png_sidecar(png_bytes, None) {
        for item in inspection.decoded.items {
            if item.item_type == record_sidecar::SIDECAR_TYPE_TAPE_CAPSULE
                || item.name == BTD1_SIDECAR_ITEM_NAME
                || item.mime == BTD1_SIDECAR_ITEM_MIME
            {
                continue;
            }
            items.push(serde_json::json!({
                "type": item.item_type,
                "codec": item.codec,
                "name": item.name,
                "mime": item.mime,
                "dataBase64": item.data_base64,
                "flags": item.flags,
            }));
        }
    }

    items.push(serde_json::json!({
        "type": record_sidecar::SIDECAR_TYPE_TAPE_CAPSULE,
        "codec": record_sidecar::SIDECAR_CODEC_RAW,
        "name": BTD1_SIDECAR_ITEM_NAME,
        "mime": BTD1_SIDECAR_ITEM_MIME,
        "dataBase64": BASE64_STD.encode(btd1_bytes),
        "flags": 0,
    }));

    let render_options = serde_json::json!({
        "sidecar": {
            "scheme": record_sidecar::SIDECAR_SCHEME_PAIRSIGN_SAFE_LUMA_V2,
            "carriers": ["silent_groove", "trailer", "leadIn", "intergroove", "label"],
            "items": items,
        }
    });
    let (rewritten, summary) =
        record_sidecar::rewrite_record_png(png_bytes, &render_options.to_string(), None)
            .context("could not embed BTD1 DRM capsule into record PNG WVS1 sidecar")?;

    Ok((rewritten, serde_json::to_value(summary)?))
}

#[cfg(feature = "png")]
pub fn extract_btd1_from_record_png(png_bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    let Some(inspection) = record_sidecar::inspect_record_png_sidecar(png_bytes, None)? else {
        return Ok(None);
    };
    for item in inspection.decoded.items {
        if item.item_type == record_sidecar::SIDECAR_TYPE_TAPE_CAPSULE
            || item.name == BTD1_SIDECAR_ITEM_NAME
            || item.mime == BTD1_SIDECAR_ITEM_MIME
        {
            let bytes = BASE64_STD
                .decode(&item.data_base64)
                .context("invalid base64 in BTD1 sidecar item")?;
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Optional WASM Bindings (enabled under `feature = "wasm"`)
// ---------------------------------------------------------------------------

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = drmBuildInfoJson)]
pub fn wasm_drm_build_info_json() -> String {
    serde_json::json!({
        "crate": "record-drm",
        "version": env!("CARGO_PKG_VERSION"),
        "kem": "X-Wing (X25519 + ML-KEM-768)",
        "aead": "XChaCha20-Poly1305",
        "signature": "Ed25519",
        "btd1Version": BTD1_VERSION,
        "bte1Version": BTE1_VERSION,
        "pngSidecarEnabled": cfg!(feature = "png"),
    })
    .to_string()
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = xwingPublicKeyFromSeed)]
pub fn wasm_xwing_public_key_from_seed(seed32: &[u8]) -> Result<Vec<u8>, JsValue> {
    xwing_public_key_from_seed(seed32)
        .map(|pk| pk.to_vec())
        .map_err(to_js_err)
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = xwingEncapsulate)]
pub fn wasm_xwing_encapsulate(pk1216: &[u8], random64: &[u8]) -> Result<Vec<u8>, JsValue> {
    let (ct, ss) = xwing_encapsulate(pk1216, random64).map_err(to_js_err)?;
    let mut out = Vec::with_capacity(XWING_CT_LEN + XWING_SS_LEN);
    out.extend_from_slice(&ct);
    out.extend_from_slice(&ss);
    Ok(out)
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = xwingDecapsulate)]
pub fn wasm_xwing_decapsulate(seed32: &[u8], ct1120: &[u8]) -> Result<Vec<u8>, JsValue> {
    xwing_decapsulate(seed32, ct1120)
        .map(|ss| ss.to_vec())
        .map_err(to_js_err)
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = ed25519PublicKeyFromSeed)]
pub fn wasm_ed25519_public_key_from_seed(seed32: &[u8]) -> Result<Vec<u8>, JsValue> {
    let seed: [u8; 32] = seed32
        .try_into()
        .map_err(|_| JsValue::from_str("Ed25519 seed must be 32 bytes"))?;
    let sk = SigningKey::from_bytes(&seed);
    Ok(sk.verifying_key().as_bytes().to_vec())
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = buildSignedBtd1Capsule)]
pub fn wasm_build_signed_btd1_capsule(
    params_json: &str,
    owner_pk1216: &[u8],
    tck32: &[u8],
    issuer_sk32: &[u8],
    random88: &[u8],
) -> Result<Vec<u8>, JsValue> {
    let params: Btd1BuildParams = serde_json::from_str(params_json)
        .map_err(|e| JsValue::from_str(&format!("invalid Btd1BuildParams JSON: {e}")))?;
    build_signed_btd1_capsule(&params, owner_pk1216, tck32, issuer_sk32, random88)
        .map_err(to_js_err)
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = parseBtd1CapsuleJson)]
pub fn wasm_parse_btd1_capsule_json(
    btd1_bytes: &[u8],
    issuer_pk32: Option<Vec<u8>>,
) -> Result<String, JsValue> {
    let summary = parse_btd1_summary(btd1_bytes, issuer_pk32.as_deref()).map_err(to_js_err)?;
    serde_json::to_string(&summary).map_err(|e| JsValue::from_str(&e.to_string()))
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = unlockBtd1Capsule)]
pub fn wasm_unlock_btd1_capsule(
    btd1_bytes: &[u8],
    device_seed32: &[u8],
    expected_release_binding_hex: Option<String>,
    issuer_pk32: Option<Vec<u8>>,
) -> Result<Vec<u8>, JsValue> {
    unlock_btd1_capsule(
        btd1_bytes,
        device_seed32,
        expected_release_binding_hex.as_deref(),
        issuer_pk32.as_deref(),
    )
    .map(|tck| tck.to_vec())
    .map_err(to_js_err)
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = sealTapeBte1)]
pub fn wasm_seal_tape_bte1(
    tck32: &[u8],
    release_binding_hash_hex: &str,
    chunk_index: u32,
    plaintext: &[u8],
    nonce24: &[u8],
) -> Result<Vec<u8>, JsValue> {
    seal_tape_bte1(tck32, release_binding_hash_hex, chunk_index, plaintext, nonce24)
        .map_err(to_js_err)
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = openTapeBte1)]
pub fn wasm_open_tape_bte1(
    tck32: &[u8],
    release_binding_hash_hex: &str,
    chunk_index: u32,
    envelope: &[u8],
) -> Result<Vec<u8>, JsValue> {
    open_tape_bte1(tck32, release_binding_hash_hex, chunk_index, envelope).map_err(to_js_err)
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = wrapKeyAead)]
pub fn wasm_wrap_key_aead(
    kek32: &[u8],
    aad: &[u8],
    plaintext: &[u8],
    nonce24: &[u8],
) -> Result<Vec<u8>, JsValue> {
    wrap_key_aead(kek32, aad, plaintext, nonce24).map_err(to_js_err)
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = unwrapKeyAead)]
pub fn wasm_unwrap_key_aead(
    kek32: &[u8],
    aad: &[u8],
    wrapped: &[u8],
) -> Result<Vec<u8>, JsValue> {
    unwrap_key_aead(kek32, aad, wrapped).map_err(to_js_err)
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = sha256Hex)]
pub fn wasm_sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

#[cfg(feature = "wasm")]
#[wasm_bindgen(js_name = base64UrlEncode)]
pub fn wasm_base64url_encode(bytes: &[u8]) -> String {
    BASE64_URL.encode(bytes)
}

#[cfg(all(feature = "wasm", feature = "png"))]
#[wasm_bindgen(js_name = recordReleaseBindingHashHex)]
pub fn wasm_record_release_binding_hash_hex(png_bytes: &[u8]) -> Result<String, JsValue> {
    record_release_binding_hash_hex(png_bytes).map_err(to_js_err)
}

#[cfg(all(feature = "wasm", feature = "png"))]
#[wasm_bindgen(js_name = decodeRecordDescriptorSummaryJson)]
pub fn wasm_decode_record_descriptor_summary_json(png_bytes: &[u8]) -> Result<String, JsValue> {
    decode_record_descriptor_summary_json(png_bytes).map_err(to_js_err)
}

#[cfg(all(feature = "wasm", feature = "png"))]
#[wasm_bindgen(js_name = embedBtd1InRecordPng)]
pub fn wasm_embed_btd1_in_record_png(
    png_bytes: &[u8],
    btd1_bytes: &[u8],
) -> Result<Vec<u8>, JsValue> {
    embed_btd1_in_record_png(png_bytes, btd1_bytes)
        .map(|(png, _)| png)
        .map_err(to_js_err)
}

#[cfg(all(feature = "wasm", feature = "png"))]
#[wasm_bindgen(js_name = extractBtd1FromRecordPng)]
pub fn wasm_extract_btd1_from_record_png(png_bytes: &[u8]) -> Result<Option<Vec<u8>>, JsValue> {
    extract_btd1_from_record_png(png_bytes).map_err(to_js_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xwing_roundtrip_and_wrong_key_mismatch() {
        let seed_a = [0x11u8; 32];
        let seed_b = [0x22u8; 32];
        let pk_a = xwing_public_key_from_seed(&seed_a).unwrap();
        assert_eq!(pk_a.len(), 1216);

        let rand64 = [0x33u8; 64];
        let (ct, ss_enc) = xwing_encapsulate(&pk_a, &rand64).unwrap();
        assert_eq!(ct.len(), 1120);

        let ss_dec_a = xwing_decapsulate(&seed_a, &ct).unwrap();
        assert_eq!(ss_enc, ss_dec_a);

        let ss_dec_b = xwing_decapsulate(&seed_b, &ct).unwrap();
        assert_ne!(ss_enc, ss_dec_b);
    }

    #[test]
    fn btd1_capsule_unlock_viral_reject_and_reencap() {
        let dev1_seed = [0xA1u8; 32];
        let dev2_seed = [0xB2u8; 32];
        let friend_seed = [0xF9u8; 32];
        let issuer_sk = [0x55u8; 32];
        let issuer_pk = SigningKey::from_bytes(&issuer_sk).verifying_key().to_bytes();
        let tck = [0x77u8; 32];
        let binding_hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        let pk1 = xwing_public_key_from_seed(&dev1_seed).unwrap();
        let params = Btd1BuildParams {
            edition_id_hex: "019a0000000000000000000000000042".to_string(),
            release_binding_hash_hex: binding_hex.to_string(),
            edition_number: 42,
            edition_total: 500,
            max_devices: 3,
            slot_epoch: 1,
            transferable: true,
            tape_url: format!("https://example.invalid/tape/{binding_hex}"),
        };

        let capsule1 =
            build_signed_btd1_capsule(&params, &pk1, &tck, &issuer_sk, &[0x44u8; 88]).unwrap();
        assert!(capsule1.len() > 2500 && capsule1.len() < 2700);

        let summary = parse_btd1_summary(&capsule1, Some(&issuer_pk)).unwrap();
        assert!(summary.valid);
        assert_eq!(summary.signature_verified, Some(true));
        assert_eq!(summary.max_devices, 3);
        assert_eq!(summary.edition_number, 42);

        let unlocked =
            unlock_btd1_capsule(&capsule1, &dev1_seed, Some(binding_hex), Some(&issuer_pk))
                .unwrap();
        assert_eq!(unlocked, tck);

        assert!(unlock_btd1_capsule(&capsule1, &friend_seed, Some(binding_hex), Some(&issuer_pk)).is_err());

        let pk2 = xwing_public_key_from_seed(&dev2_seed).unwrap();
        let capsule2 =
            build_signed_btd1_capsule(&params, &pk2, &tck, &issuer_sk, &[0x88u8; 88]).unwrap();
        let unlocked2 =
            unlock_btd1_capsule(&capsule2, &dev2_seed, Some(binding_hex), Some(&issuer_pk))
                .unwrap();
        assert_eq!(unlocked2, tck);

        let flac_dummy = b"fLaC-lossless-master-bytes-24bit-48khz";
        let env = seal_tape_bte1(&tck, binding_hex, 0, flac_dummy, &[0x99u8; 24]).unwrap();
        let opened = open_tape_bte1(&unlocked2, binding_hex, 0, &env).unwrap();
        assert_eq!(opened.as_slice(), flac_dummy);
    }
}
