// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Canonical Bitneedle 1.0 domain-separated cryptographic commitments.
//!
//! All commitments hash canonical wire byte slices directly with explicit
//! NUL-terminated domain tags so immutable press cores (`WVR1` tags `0x01..=0x06`),
//! post-press registrar deferred fields (`0x11`), and post-press `WVS1` sidecars
//! (`0x10`) bind cleanly without circular hash dependencies.

use sha2::{Digest, Sha256};

pub const REVOLUTION_DOMAIN: &[u8] = b"wavey.record.revolution.v1\0";
pub const RELEASE_DOMAIN: &[u8] = b"wavey.record.press.v1\0";
pub const DEFERRED_DOMAIN: &[u8] = b"wavey.record.deferred.v1\0";
pub const SIDECAR_DOMAIN: &[u8] = b"wavey.record.sidecar.v1\0";

/// SHA-256 over one groove packet / revolution commitment preimage:
/// `REVOLUTION_DOMAIN || release_id || packet_index (u32be) || packet_sha256`.
pub fn revolution_commitment(
    release_id: [u8; 16],
    revolution_index: u32,
    packet_sha256: [u8; 32],
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(REVOLUTION_DOMAIN);
    hasher.update(release_id);
    hasher.update(revolution_index.to_be_bytes());
    hasher.update(packet_sha256);
    hasher.finalize().into()
}

/// SHA-256 over the immutable 1.0 press commitment preimage:
/// `RELEASE_DOMAIN || release_id || [record_profile_code, payload_encoding_code] || wva1_sha256 || wvr1_core_sha256 || count_u32be || revolution_commitments...`
///
/// Notice that `wvr1_core_sha256` hashes only the fixed `WVR1` prefix (with
/// `trailer_len` zeroed) plus immutable core tags `0x01..=0x06`, excluding the
/// post-press mutable trailer (`0x10..=0x12`). Adding a `WVS1` sidecar or
/// deferred ISRC/GTIN registration after press time therefore never invalidates
/// the press signature.
pub fn release_commitment_v2(
    release_id: [u8; 16],
    record_profile_code: u8,
    payload_encoding_code: u8,
    wva1_sha256: [u8; 32],
    wvr1_core_sha256: [u8; 32],
    revolution_commitments: &[[u8; 32]],
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(RELEASE_DOMAIN);
    hasher.update(release_id);
    hasher.update([record_profile_code, payload_encoding_code]);
    hasher.update(wva1_sha256);
    hasher.update(wvr1_core_sha256);
    hasher.update((revolution_commitments.len() as u32).to_be_bytes());
    for commitment in revolution_commitments {
        hasher.update(commitment);
    }
    hasher.finalize().into()
}

/// Alias of [`release_commitment_v2`] when no separate descriptor digest is
/// supplied (uses all-zero `wvr1_core_sha256`).
pub fn release_commitment(
    release_id: [u8; 16],
    record_profile_code: u8,
    payload_encoding_code: u8,
    wva1_sha256: [u8; 32],
    revolution_commitments: &[[u8; 32]],
) -> [u8; 32] {
    release_commitment_v2(
        release_id,
        record_profile_code,
        payload_encoding_code,
        wva1_sha256,
        [0u8; 32],
        revolution_commitments,
    )
}

/// Registrar signing input. The payload starts with the flags of tag `0x11`
/// and ends immediately before the signature reference's length prefix.
pub fn deferred_identity_bytes(wvr1_core_sha256: [u8; 32], deferred_wire_bytes: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(DEFERRED_DOMAIN.len() + 32 + 4 + deferred_wire_bytes.len());
    bytes.extend_from_slice(DEFERRED_DOMAIN);
    bytes.extend_from_slice(&wvr1_core_sha256);
    bytes.extend_from_slice(&(deferred_wire_bytes.len() as u32).to_be_bytes());
    bytes.extend_from_slice(deferred_wire_bytes);
    bytes
}

/// Binds the post-press registrar fields to the immutable descriptor core.
pub fn deferred_commitment(wvr1_core_sha256: [u8; 32], deferred_wire_bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(deferred_identity_bytes(wvr1_core_sha256, deferred_wire_bytes)).into()
}

/// SHA-256 preimage for `SidecarAttestation` (signing a `WVS1` sidecar bound to
/// the immutable `press_commitment` without circularity).
pub fn sidecar_commitment(press_commitment: [u8; 32], wvs1_sha256: [u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(SIDECAR_DOMAIN);
    hasher.update(press_commitment);
    hasher.update(wvs1_sha256);
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_id() -> [u8; 16] {
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]
    }

    #[test]
    fn press_deferred_and_sidecar_commitments_are_domain_separated() {
        let rid = sample_id();
        let wva1: [u8; 32] = Sha256::digest(b"wva1").into();
        let core: [u8; 32] = Sha256::digest(b"wvr1-core").into();
        let revs = [revolution_commitment(rid, 0, wva1)];

        let press = release_commitment_v2(rid, 0, 1, wva1, core, &revs);
        let def = deferred_commitment(core, b"isrc-payload");
        let sc = sidecar_commitment(press, Sha256::digest(b"wvs1").into());

        assert_ne!(press, def);
        assert_ne!(press, sc);
        assert_ne!(def, sc);
    }
}
