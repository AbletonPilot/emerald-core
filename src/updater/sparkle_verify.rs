//! Sparkle Ed25519 signature verification.
//!
//! Sparkle's modern update flow signs each enclosure with Ed25519. The public
//! key (`SUPublicEDKey`) is shipped inside the app's `Info.plist`, and the
//! signature (`sparkle:edSignature`) is attached to the `<enclosure>` element
//! of each appcast `<item>`.
//!
//! This module provides the *pure verification primitive* — given downloaded
//! bytes plus the two base64 strings from the plist and appcast, it returns
//! `Ok(())` on a valid signature and a typed error otherwise.
//!
//! Standard base64 (RFC 4648 with `+/=`) is accepted, matching Sparkle's
//! serialization. URL-safe variants are *not* accepted on purpose: Sparkle
//! never emits them and quietly allowing both would broaden the attack
//! surface (e.g., accepting a signature that looks valid under one alphabet
//! but not the other).
//!
//! # Example
//!
//! ```no_run
//! use emerald_core::updater::sparkle_verify::verify_ed_signature;
//!
//! let dmg_bytes = std::fs::read("Example.dmg").unwrap();
//! // Values extracted from Info.plist + appcast.
//! let public_key_b64 = "SUPublicEDKeyBase64Here==";
//! let signature_b64 = "sparkleEdSignatureBase64Here==";
//!
//! verify_ed_signature(&dmg_bytes, public_key_b64, signature_b64)
//!     .expect("signature must verify before install");
//! ```

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};

/// Errors produced by [`verify_ed_signature`].
///
/// Every variant corresponds to a distinct failure mode; in particular,
/// [`SparkleVerifyError::VerificationFailed`] means the inputs parsed cleanly
/// but the signature does **not** match the bytes — the strongest negative
/// signal and the one that must block install.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SparkleVerifyError {
    /// `SUPublicEDKey` was not valid base64 or did not decode to 32 bytes.
    #[error("invalid Ed25519 public key (expected 32 bytes of standard base64)")]
    InvalidPublicKey,

    /// `sparkle:edSignature` was not valid base64 or did not decode to 64 bytes.
    #[error("invalid Ed25519 signature encoding (expected 64 bytes of standard base64)")]
    InvalidSignature,

    /// Inputs parsed but cryptographic verification rejected the signature.
    #[error("Ed25519 signature does not match data")]
    VerificationFailed,
}

/// Verify that `signature_b64` is a valid Ed25519 signature over `data`
/// under `public_key_b64`.
///
/// Both strings must be standard base64 (RFC 4648, `+/=` alphabet) as emitted
/// by Sparkle's `generate_keys` / `sign_update` tooling.
///
/// Returns `Ok(())` on a verified match. Any other outcome — bad encoding,
/// wrong key length, wrong signature length, or a mathematically invalid
/// signature — produces a typed [`SparkleVerifyError`] and **must** block
/// the install pipeline.
pub fn verify_ed_signature(
    data: &[u8],
    public_key_b64: &str,
    signature_b64: &str,
) -> Result<(), SparkleVerifyError> {
    let key_bytes = STANDARD
        .decode(public_key_b64.trim())
        .map_err(|_| SparkleVerifyError::InvalidPublicKey)?;
    let key_array: [u8; 32] = key_bytes
        .as_slice()
        .try_into()
        .map_err(|_| SparkleVerifyError::InvalidPublicKey)?;
    let verifying_key =
        VerifyingKey::from_bytes(&key_array).map_err(|_| SparkleVerifyError::InvalidPublicKey)?;

    let sig_bytes = STANDARD
        .decode(signature_b64.trim())
        .map_err(|_| SparkleVerifyError::InvalidSignature)?;
    let signature = Signature::from_slice(sig_bytes.as_slice())
        .map_err(|_| SparkleVerifyError::InvalidSignature)?;

    verifying_key
        .verify(data, &signature)
        .map_err(|_| SparkleVerifyError::VerificationFailed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey, SECRET_KEY_LENGTH};
    use rand::{rngs::OsRng, TryRngCore};

    struct Fixture {
        data: Vec<u8>,
        public_key_b64: String,
        signature_b64: String,
    }

    fn sign(data: &[u8]) -> Fixture {
        // Fresh random keypair per fixture — avoids cross-test interference
        // and keeps tests independent of any fixed signing key.
        let mut secret = [0u8; SECRET_KEY_LENGTH];
        OsRng.try_fill_bytes(&mut secret).unwrap();
        let signing = SigningKey::from_bytes(&secret);
        let verifying = signing.verifying_key();
        let sig = signing.sign(data);
        Fixture {
            data: data.to_vec(),
            public_key_b64: STANDARD.encode(verifying.as_bytes()),
            signature_b64: STANDARD.encode(sig.to_bytes()),
        }
    }

    #[test]
    fn accepts_valid_signature() {
        let fx = sign(b"hello sparkle");
        verify_ed_signature(&fx.data, &fx.public_key_b64, &fx.signature_b64)
            .expect("known-good signature must verify");
    }

    #[test]
    fn tolerates_surrounding_whitespace_in_base64() {
        let fx = sign(b"plist values often have leading whitespace");
        let padded_key = format!("  \n{}\n\t", fx.public_key_b64);
        let padded_sig = format!("\n  {}  \n", fx.signature_b64);
        verify_ed_signature(&fx.data, &padded_key, &padded_sig)
            .expect("trimmed base64 must still verify");
    }

    #[test]
    fn rejects_tampered_payload() {
        let fx = sign(b"original bytes");
        let tampered = b"tampered bytes";
        let err = verify_ed_signature(tampered, &fx.public_key_b64, &fx.signature_b64).unwrap_err();
        assert_eq!(err, SparkleVerifyError::VerificationFailed);
    }

    #[test]
    fn rejects_signature_from_wrong_key() {
        let fx = sign(b"data under key A");
        // A signature from an unrelated key over the same bytes.
        let other = sign(&fx.data);
        let err =
            verify_ed_signature(&fx.data, &fx.public_key_b64, &other.signature_b64).unwrap_err();
        assert_eq!(err, SparkleVerifyError::VerificationFailed);
    }

    #[test]
    fn rejects_public_key_with_wrong_length() {
        let fx = sign(b"payload");
        let short_key = STANDARD.encode([0u8; 31]); // 31 != 32
        let err = verify_ed_signature(&fx.data, &short_key, &fx.signature_b64).unwrap_err();
        assert_eq!(err, SparkleVerifyError::InvalidPublicKey);
    }

    #[test]
    fn rejects_public_key_with_invalid_base64() {
        let fx = sign(b"payload");
        let err = verify_ed_signature(&fx.data, "!!!not-base64!!!", &fx.signature_b64).unwrap_err();
        assert_eq!(err, SparkleVerifyError::InvalidPublicKey);
    }

    #[test]
    fn rejects_signature_with_wrong_length() {
        let fx = sign(b"payload");
        let short_sig = STANDARD.encode([0u8; 63]); // 63 != 64
        let err = verify_ed_signature(&fx.data, &fx.public_key_b64, &short_sig).unwrap_err();
        assert_eq!(err, SparkleVerifyError::InvalidSignature);
    }

    #[test]
    fn rejects_signature_with_invalid_base64() {
        let fx = sign(b"payload");
        let err =
            verify_ed_signature(&fx.data, &fx.public_key_b64, "###not base64###").unwrap_err();
        assert_eq!(err, SparkleVerifyError::InvalidSignature);
    }

    #[test]
    fn rejects_empty_public_key() {
        let fx = sign(b"payload");
        let err = verify_ed_signature(&fx.data, "", &fx.signature_b64).unwrap_err();
        assert_eq!(err, SparkleVerifyError::InvalidPublicKey);
    }

    #[test]
    fn rejects_empty_signature() {
        let fx = sign(b"payload");
        let err = verify_ed_signature(&fx.data, &fx.public_key_b64, "").unwrap_err();
        assert_eq!(err, SparkleVerifyError::InvalidSignature);
    }

    #[test]
    fn verifies_zero_byte_payload() {
        // Ed25519 is defined over arbitrary-length messages including empty.
        let fx = sign(&[]);
        verify_ed_signature(&fx.data, &fx.public_key_b64, &fx.signature_b64)
            .expect("empty payload must verify under its own signature");
    }
}
