//! Cryptographic Ed25519 device identity (`DMTransport/DeviceIdentity.swift` on Apple).
//!
//! Each server and client generates a persistent 32-byte Ed25519 seed once and stores it in the OS credential store
//! (macOS Keychain / Windows Credential Manager). Peers authenticate by cryptographic `device_id` rather than IP.

use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const DEVICE_ID_DOMAIN: &[u8] = b"EasyApp-DeviceID-v1:";

/// Error constructing or decoding a `DeviceIdentity`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceIdentityError {
    RandomFailed(String),
    InvalidHex,
    InvalidSeedLength { actual: usize },
}

impl fmt::Display for DeviceIdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RandomFailed(detail) => write!(f, "failed to generate cryptographic randomness: {detail}"),
            Self::InvalidHex => f.write_str("invalid hex encoding"),
            Self::InvalidSeedLength { actual } => write!(f, "expected 32-byte Ed25519 seed, got {actual} bytes"),
        }
    }
}

impl std::error::Error for DeviceIdentityError {}

/// Lowercase hex encoding without external crate overhead.
pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0F) as usize] as char);
    }
    out
}

/// Decodes an ASCII hex string (upper or lower case) into bytes.
pub fn decode_hex(input: &str) -> Option<Vec<u8>> {
    let trimmed = input.trim();
    if !trimmed.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    let bytes = trimmed.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

/// Decodes a fixed-size byte array from ASCII hex.
pub fn decode_hex_array<const N: usize>(input: &str) -> Option<[u8; N]> {
    let decoded = decode_hex(input)?;
    decoded.try_into().ok()
}

const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Derives the stable 32-char lowercase hex device ID from a 32-byte Ed25519 public key:
/// `hex(SHA256("EasyApp-DeviceID-v1:" || public_key)[0..16])`.
// parity: P-device-identity
pub fn derive_device_id(public_key: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(DEVICE_ID_DOMAIN);
    hasher.update(public_key);
    let digest = hasher.finalize();
    encode_hex(&digest[..16])
}

/// Formats the first 16 hex characters of `device_id` as uppercase 4x4 groups (`XXXX-XXXX-XXXX-XXXX`).
pub fn format_fingerprint(device_id: &str) -> String {
    let cleaned: Vec<char> = device_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(16)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let mut out = String::with_capacity(19);
    for (index, ch) in cleaned.into_iter().enumerate() {
        if index > 0 && index % 4 == 0 {
            out.push('-');
        }
        out.push(ch);
    }
    out
}

/// Verifies a 64-byte Ed25519 signature under a 32-byte public key.
pub fn verify_signature(public_key: &[u8; 32], message: &[u8], signature_bytes: &[u8; 64]) -> bool {
    let Ok(verifying) = VerifyingKey::from_bytes(public_key) else {
        return false;
    };
    let signature = Signature::from_bytes(signature_bytes);
    verifying.verify(message, &signature).is_ok()
}

/// Persistent Ed25519 signing identity for a server or client device.
#[derive(Clone)]
pub struct DeviceIdentity {
    signing_key: SigningKey,
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("device_id", &self.device_id())
            .field("fingerprint", &self.fingerprint())
            .finish()
    }
}

impl DeviceIdentity {
    /// Generates a fresh Ed25519 identity using OS cryptographic randomness.
    pub fn generate() -> Result<Self, DeviceIdentityError> {
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *seed).map_err(|e| DeviceIdentityError::RandomFailed(e.to_string()))?;
        Ok(Self::from_seed(*seed))
    }

    /// Reconstructs an identity deterministically from a 32-byte Ed25519 seed.
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self { signing_key: SigningKey::from_bytes(&seed) }
    }

    /// Parses an identity from a 64-character hex-encoded 32-byte seed.
    pub fn from_seed_hex(hex: &str) -> Result<Self, DeviceIdentityError> {
        let raw = Zeroizing::new(decode_hex(hex).ok_or(DeviceIdentityError::InvalidHex)?);
        let actual = raw.len();
        let seed: [u8; 32] = raw
            .as_slice()
            .try_into()
            .map_err(|_| DeviceIdentityError::InvalidSeedLength { actual })?;
        Ok(Self::from_seed(seed))
    }

    /// Raw 32-byte private seed (zeroized on drop).
    pub fn seed_bytes(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.signing_key.to_bytes())
    }

    /// Lowercase hex encoding of the 32-byte private seed for credential-store persistence (zeroized on drop).
    pub fn seed_hex(&self) -> Zeroizing<String> {
        Zeroizing::new(encode_hex(&self.seed_bytes()[..]))
    }

    /// Raw 32-byte Ed25519 public key.
    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    /// Lowercase 64-character hex representation of the Ed25519 public key.
    pub fn public_key_hex(&self) -> String {
        encode_hex(&self.public_key_bytes())
    }

    /// Stable 32-character lowercase hex device ID.
    pub fn device_id(&self) -> String {
        derive_device_id(&self.public_key_bytes())
    }

    /// Human-readable `XXXX-XXXX-XXXX-XXXX` fingerprint.
    pub fn fingerprint(&self) -> String {
        format_fingerprint(&self.device_id())
    }

    /// Signs `message` with this device's Ed25519 private key.
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing_key.sign(message).to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_round_trips_signs_and_formats_fingerprint() {
        let id = DeviceIdentity::generate().unwrap();
        let restored = DeviceIdentity::from_seed_hex(&id.seed_hex()).unwrap();
        assert_eq!(id.public_key_bytes(), restored.public_key_bytes());
        assert_eq!(id.device_id(), restored.device_id());
        assert_eq!(id.device_id().len(), 32);
        let fp = id.fingerprint();
        assert_eq!(fp.len(), 19);
        assert_eq!(fp.chars().filter(|&c| c == '-').count(), 3);

        let message = b"test-handshake-transcript";
        let sig = id.sign(message);
        assert!(verify_signature(&id.public_key_bytes(), message, &sig));
        assert!(!verify_signature(&id.public_key_bytes(), b"tampered", &sig));
    }

    #[test]
    fn deterministic_seed_and_fingerprint_formatting() {
        let seed = [0x11u8; 32];
        let id = DeviceIdentity::from_seed(seed);
        assert_eq!(id.device_id(), derive_device_id(&id.public_key_bytes()));
        assert_eq!(format_fingerprint("0123456789abcdef0011223344556677"), "0123-4567-89AB-CDEF");
        assert!(DeviceIdentity::from_seed_hex("not-hex").is_err());
        assert!(DeviceIdentity::from_seed_hex("abcd").is_err());
    }
}
