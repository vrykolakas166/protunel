//! Minisign verification, key-id extraction, and SHA-256 helpers.

use std::fmt::Write as _;

use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};

use crate::error::RegistryError;

/// Computes the lowercase hexadecimal SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Verifies a minisign signature over `payload` using a base64-encoded public
/// key (`RW...`), returning the verified trusted comment on success.
///
/// Legacy (non-prehashed) signatures are rejected.
pub(crate) fn verify_minisign(
    payload: &[u8],
    sig_str: &str,
    pubkey_b64: &str,
) -> Result<String, RegistryError> {
    let pk = parse_public_key(pubkey_b64)?;
    let sig = Signature::decode(sig_str)
        .map_err(|e| RegistryError::BadSignature(format!("invalid minisign signature: {e}")))?;
    pk.verify(payload, &sig, false)
        .map_err(|e| RegistryError::BadSignature(format!("signature verification failed: {e}")))?;
    Ok(sig.trusted_comment().to_string())
}

/// Parses and validates a base64-encoded minisign public key (`RW...`).
pub(crate) fn parse_public_key(pubkey_b64: &str) -> Result<PublicKey, RegistryError> {
    let trimmed = pubkey_b64.trim();
    if !trimmed.starts_with("RW") {
        return Err(RegistryError::BadSignature(
            "minisign public key must start with 'RW'".to_string(),
        ));
    }
    PublicKey::from_base64(trimmed)
        .map_err(|e| RegistryError::BadSignature(format!("invalid minisign public key: {e}")))
}

/// Validates a base64-encoded minisign public key and returns its 16-character
/// uppercase hexadecimal key ID (matching `minisign`'s display format).
pub fn public_key_id(pubkey_b64: &str) -> Result<String, RegistryError> {
    let trimmed = pubkey_b64.trim();
    let _ = parse_public_key(trimmed)?;
    let raw = decode_base64(trimmed)
        .ok_or_else(|| RegistryError::BadSignature("invalid base64 in public key".to_string()))?;
    if raw.len() != 42 {
        return Err(RegistryError::BadSignature(format!(
            "unexpected decoded public key length: {}",
            raw.len()
        )));
    }
    let mut id_bytes = [0u8; 8];
    id_bytes.copy_from_slice(&raw[2..10]);
    let key_id = u64::from_le_bytes(id_bytes);
    Ok(format!("{key_id:016X}"))
}

/// Minimal standard Base64 decoder (RFC 4648) used only to extract the 8-byte
/// key ID from an already-validated minisign public key.
fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.chunks_exact(4) {
        let v0 = b64_val(chunk[0])?;
        let v1 = b64_val(chunk[1])?;
        out.push((v0 << 2) | (v1 >> 4));
        if chunk[2] != b'=' {
            let v2 = b64_val(chunk[2])?;
            out.push((v1 << 4) | (v2 >> 2));
            if chunk[3] != b'=' {
                let v3 = b64_val(chunk[3])?;
                out.push((v2 << 6) | v3);
            }
        } else if chunk[3] != b'=' {
            return None;
        }
    }
    Some(out)
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_standard_minisign_key_id() {
        // Known minisign public key from minisign-verify's documentation/tests.
        let pk = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        assert_eq!(public_key_id(pk).unwrap(), "E7620F1842B4E81F");
    }

    #[test]
    fn rejects_non_rw_key() {
        let err = public_key_id("not-a-key").unwrap_err();
        assert!(matches!(err, RegistryError::BadSignature(_)));
    }
}
