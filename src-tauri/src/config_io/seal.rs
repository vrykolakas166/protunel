use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use rand::TryRng;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;

/// The secrets map, sealed. Salt and nonce are freshly generated on every
/// export, so the same passphrase never produces the same key twice and nonce
/// reuse is not reachable.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SealedSecrets {
    pub kdf: String,
    pub salt: String,
    pub nonce: String,
    pub ciphertext: String,
}

fn random_bytes(len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    rand::rngs::SysRng
        .try_fill_bytes(&mut buf)
        .map_err(|e| format!("failed to gather randomness: {e}"))?;
    Ok(buf)
}

/// Derive a 32-byte AES key using the original export format's Argon2id parameters.
/// The caller zeroizes the derived key once the cipher has been built.
fn derive_key(passphrase: &str, salt: &[u8]) -> Result<[u8; 32], String> {
    use argon2::{Algorithm, Argon2, Params, Version};

    let mut key = [0u8; 32];
    let params = Params::new(19 * 1024, 2, 1, Some(key.len()))
        .map_err(|e| format!("key derivation failed: {e}"))?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|e| format!("key derivation failed: {e}"))?;
    Ok(key)
}

pub fn seal(plaintext: &[u8], passphrase: &str) -> Result<SealedSecrets, String> {
    let salt = random_bytes(SALT_LEN)?;
    let nonce_bytes = random_bytes(NONCE_LEN)?;

    let mut key_bytes = derive_key(passphrase, &salt)?;
    let key = Key::<Aes256Gcm>::try_from(&key_bytes[..])
        .map_err(|_| "derived key has the wrong length".to_string())?;
    let cipher = Aes256Gcm::new(&key);
    key_bytes.zeroize();

    let nonce =
        Nonce::try_from(&nonce_bytes[..]).map_err(|_| "nonce has the wrong length".to_string())?;
    let ciphertext = cipher
        .encrypt(&nonce, plaintext)
        .map_err(|_| "failed to encrypt secrets".to_string())?;

    Ok(SealedSecrets {
        kdf: "argon2id".to_string(),
        salt: BASE64.encode(&salt),
        nonce: BASE64.encode(&nonce_bytes),
        ciphertext: BASE64.encode(&ciphertext),
    })
}

pub fn open(sealed: &SealedSecrets, passphrase: &str) -> Result<Vec<u8>, String> {
    if sealed.kdf != "argon2id" {
        return Err(format!("unsupported key derivation: {}", sealed.kdf));
    }
    let salt = BASE64
        .decode(&sealed.salt)
        .map_err(|_| "corrupt salt in export file".to_string())?;
    let nonce_bytes = BASE64
        .decode(&sealed.nonce)
        .map_err(|_| "corrupt nonce in export file".to_string())?;
    let ciphertext = BASE64
        .decode(&sealed.ciphertext)
        .map_err(|_| "corrupt ciphertext in export file".to_string())?;
    if nonce_bytes.len() != NONCE_LEN {
        return Err("corrupt nonce in export file".to_string());
    }

    let mut key_bytes = derive_key(passphrase, &salt)?;
    let key = Key::<Aes256Gcm>::try_from(&key_bytes[..])
        .map_err(|_| "derived key has the wrong length".to_string())?;
    let cipher = Aes256Gcm::new(&key);
    key_bytes.zeroize();

    let nonce = Nonce::try_from(&nonce_bytes[..])
        .map_err(|_| "corrupt nonce in export file".to_string())?;
    // A failed authentication tag is overwhelmingly a wrong passphrase, and
    // saying "decryption failed" sends people hunting for a corrupt file.
    cipher
        .decrypt(&nonce, ciphertext.as_ref())
        .map_err(|_| "wrong passphrase (or the file has been modified)".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open_round_trip() {
        let sealed = seal(b"{\"a\":\"secret\"}", "correct horse").unwrap();
        let opened = open(&sealed, "correct horse").unwrap();
        assert_eq!(opened, b"{\"a\":\"secret\"}");
    }

    #[test]
    fn opens_export_with_original_argon2_parameters() {
        let sealed = SealedSecrets {
            kdf: "argon2id".into(),
            salt: "MDEyMzQ1Njc4OWFiY2RlZg==".into(),
            nonce: "MDEyMzQ1Njc4OWFi".into(),
            ciphertext: "i6H7RECXEBOWTIATU2mL1ORprVjl/jF5qm2zNEoW".into(),
        };
        assert_eq!(open(&sealed, "legacy-test").unwrap(), b"legacy secrets");
    }

    #[test]
    fn wrong_passphrase_is_reported_as_such() {
        let sealed = seal(b"payload", "right").unwrap();
        let err = open(&sealed, "wrong").unwrap_err();
        assert!(err.contains("wrong passphrase"), "got: {err}");
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let mut sealed = seal(b"payload", "pw").unwrap();
        let mut raw = BASE64.decode(&sealed.ciphertext).unwrap();
        raw[0] ^= 0xff;
        sealed.ciphertext = BASE64.encode(&raw);
        assert!(open(&sealed, "pw").is_err());
    }

    #[test]
    fn each_seal_uses_a_fresh_salt_and_nonce() {
        let a = seal(b"payload", "pw").unwrap();
        let b = seal(b"payload", "pw").unwrap();
        assert_ne!(a.salt, b.salt);
        assert_ne!(a.nonce, b.nonce);
        // Same plaintext and passphrase must not produce the same ciphertext.
        assert_ne!(a.ciphertext, b.ciphertext);
    }
}
