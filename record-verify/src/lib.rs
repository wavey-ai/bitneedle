// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Public trust and cryptographic verification for Bitneedle 1.0 picture records.
//!
//! Verifies both immutable `WVR1` `PressAttestation` (`SignedReleaseReference`)
//! and post-press `DeferredAttestation` (signing ISRC, GTIN/UPC, and chain
//! anchors bound to `descriptor_commitment`).

use anyhow::{anyhow, Result};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use record_descriptor::{
    deferred_commitment, verify_deferred_attestation_commitment, RecordDescriptor,
    SignedReleaseReference, SIG_ALG_ED25519, SIG_ALG_ED25519_ML_DSA_65,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedReleaseStatus {
    Missing,
    Verified,
    Invalid,
    Unsupported,
    UntrustedKey,
}

pub trait SignedReleaseVerifier {
    fn verify(
        &mut self,
        release_commitment_sha256: &[u8],
        key_id: &[u8],
        signature: &[u8],
    ) -> Result<()>;
}

impl<F> SignedReleaseVerifier for F
where
    F: FnMut(&[u8], &[u8], &[u8]) -> Result<()>,
{
    fn verify(
        &mut self,
        release_commitment_sha256: &[u8],
        key_id: &[u8],
        signature: &[u8],
    ) -> Result<()> {
        self(release_commitment_sha256, key_id, signature)
    }
}

pub fn verify_signed_release(
    reference: Option<&SignedReleaseReference>,
    verifier: &mut impl SignedReleaseVerifier,
) -> SignedReleaseStatus {
    let Some(reference) = reference else {
        return SignedReleaseStatus::Missing;
    };

    if reference.validate().is_err() {
        return SignedReleaseStatus::Invalid;
    }
    if !matches!(reference.sig_alg, SIG_ALG_ED25519 | SIG_ALG_ED25519_ML_DSA_65) {
        return SignedReleaseStatus::Unsupported;
    }

    match verifier.verify(
        &reference.release_commitment_sha256,
        &reference.key_id,
        &reference.signature,
    ) {
        Ok(()) => SignedReleaseStatus::Verified,
        Err(_) => SignedReleaseStatus::Invalid,
    }
}

/// Verifies an inline 64-byte Ed25519 [`SignedReleaseReference`] directly against
/// a 32-byte Ed25519 public key.
pub fn verify_ed25519_reference(
    reference: &SignedReleaseReference,
    public_key_bytes: &[u8; 32],
) -> Result<()> {
    reference.validate()?;
    let vk = VerifyingKey::from_bytes(public_key_bytes)
        .map_err(|e| anyhow!("invalid Ed25519 public key: {e}"))?;
    let sig_bytes: [u8; 64] = reference
        .signature
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("Ed25519 signature must be 64 bytes"))?;
    let sig = Signature::from_bytes(&sig_bytes);
    vk.verify(&reference.release_commitment_sha256, &sig)
        .map_err(|e| anyhow!("Ed25519 signature verification failed: {e}"))
}

/// Verifies a descriptor's post-press `DeferredAttestation` (both commitment
/// binding to `descriptor_commitment` + deferred fields AND cryptographic
/// signature via `verifier`).
pub fn verify_deferred_release(
    descriptor: &RecordDescriptor,
    verifier: &mut impl SignedReleaseVerifier,
) -> SignedReleaseStatus {
    if verify_deferred_attestation_commitment(descriptor).is_err() {
        return SignedReleaseStatus::Invalid;
    }
    let Some(attestation) = descriptor.deferred_attestation.as_ref() else {
        return SignedReleaseStatus::Missing;
    };
    let Ok(expected) = deferred_commitment(descriptor) else {
        return SignedReleaseStatus::Invalid;
    };
    if attestation.release_commitment_sha256 != expected {
        return SignedReleaseStatus::Invalid;
    }
    verify_signed_release(Some(attestation), verifier)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn verifies_real_ed25519_press_signature() {
        let sk = SigningKey::from_bytes(&[0x42; 32]);
        let vk_bytes = sk.verifying_key().to_bytes();
        let commitment = [0xAB; 32];
        let sig = sk.sign(&commitment);
        let reference = SignedReleaseReference::ed25519(
            commitment,
            b"press-key-1".to_vec(),
            sig.to_bytes().to_vec(),
        );
        verify_ed25519_reference(&reference, &vk_bytes).unwrap();

        let mut bad_ref = reference.clone();
        bad_ref.release_commitment_sha256[0] ^= 1;
        assert!(verify_ed25519_reference(&bad_ref, &vk_bytes).is_err());
    }
}
