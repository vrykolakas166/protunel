//! Secret store for VPN connections.
//!
//! A VPN profile's secrets (private key, `tls-crypt`, passwords) are too big
//! for one vault entry: Windows Credential Manager caps a credential at 2,560
//! bytes, and an inline RSA key plus `<tls-crypt>` is larger. So each VPN gets
//! one random 32-byte key in the OS vault, and its secret map is stored in
//! SQLite (`vpn_secrets`) as AES-256-GCM ciphertext under that key. The
//! plaintext never touches disk; the database alone opens nothing.
//!
//! The VPN id is bound into the ciphertext as associated data, so a row copied
//! onto another VPN's id fails to open instead of handing over its secrets.

// Wired into the app by the VPN integration (W8); only tests call it so far.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Mutex;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use rand::TryRng;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::db::{Db, VpnSecretBlob};

const SERVICE: &str = "com.admin.protunel";
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
/// `vpn_secrets.format`: 1 = AES-256-GCM over the JSON secret map, 12-byte
/// nonce, associated data [`aad`].
const FORMAT_V1: i64 = 1;

/// Serializes writes and deletes, so two saves of a new VPN never create two
/// different vault keys (the loser's row would be unreadable).
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// A VPN's secret map, block or field name to value. Values are wiped from
/// memory on drop and never printed by `Debug`.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct VpnSecrets(BTreeMap<String, String>);

impl VpnSecrets {
    pub fn new(map: BTreeMap<String, String>) -> Self {
        Self(map)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    pub fn insert(&mut self, name: impl Into<String>, value: impl Into<String>) {
        if let Some(mut old) = self.0.insert(name.into(), value.into()) {
            old.zeroize();
        }
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_map(&self) -> &BTreeMap<String, String> {
        &self.0
    }
}

impl Drop for VpnSecrets {
    fn drop(&mut self) {
        for value in self.0.values_mut() {
            value.zeroize();
        }
    }
}

impl fmt::Debug for VpnSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VpnSecrets")
            .field("names", &self.0.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum VpnSecretError {
    Vault(keyring::Error),
    Db(rusqlite::Error),
    /// The database has this VPN's secrets but the vault has no key for them
    /// (vault reset, or the database copied from another machine). The secrets
    /// are gone; the user has to import the profile again.
    MissingKey,
    /// The row or the vault key is damaged, or the row belongs to another VPN.
    Corrupt,
    UnsupportedFormat(i64),
    Random(String),
}

impl fmt::Display for VpnSecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vault(e) => write!(f, "credential vault error: {e}"),
            Self::Db(e) => write!(f, "database error: {e}"),
            Self::MissingKey => write!(
                f,
                "the VPN's key is missing from the credential vault; import the profile again"
            ),
            Self::Corrupt => write!(f, "the VPN's stored secrets cannot be decrypted"),
            Self::UnsupportedFormat(v) => write!(f, "unsupported VPN secret format {v}"),
            Self::Random(e) => write!(f, "failed to gather randomness: {e}"),
        }
    }
}

impl std::error::Error for VpnSecretError {}

impl From<keyring::Error> for VpnSecretError {
    fn from(e: keyring::Error) -> Self {
        Self::Vault(e)
    }
}

impl From<rusqlite::Error> for VpnSecretError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

/// Where the per-VPN keys live: the OS vault in the app, memory in tests.
pub trait KeyStore {
    fn get(&self, vpn_id: Uuid) -> keyring::Result<Option<String>>;
    fn set(&self, vpn_id: Uuid, key_b64: &str) -> keyring::Result<()>;
    fn delete(&self, vpn_id: Uuid) -> keyring::Result<()>;
}

/// The OS credential vault. Entries are named `vpn-<id>`, apart from the
/// tunnel secrets that `secrets.rs` keys by the bare tunnel id.
pub struct OsVault;

impl OsVault {
    fn entry(vpn_id: Uuid) -> keyring::Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, &format!("vpn-{vpn_id}"))
    }
}

impl KeyStore for OsVault {
    fn get(&self, vpn_id: Uuid) -> keyring::Result<Option<String>> {
        match Self::entry(vpn_id)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn set(&self, vpn_id: Uuid, key_b64: &str) -> keyring::Result<()> {
        Self::entry(vpn_id)?.set_password(key_b64)
    }

    fn delete(&self, vpn_id: Uuid) -> keyring::Result<()> {
        match Self::entry(vpn_id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// Encrypt and store a VPN's secrets, replacing any stored before. The vault
/// key is created on the first save and kept on later ones.
pub fn put(
    db: &Db,
    vault: &dyn KeyStore,
    vpn_id: Uuid,
    secrets: &VpnSecrets,
) -> Result<(), VpnSecretError> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let key = match load_key(vault, vpn_id)? {
        Some(key) => key,
        None => {
            // A key without a row would be left behind if the DB write below
            // failed; harmless, and the next save reuses it.
            let key = Zeroizing::new(random_array::<KEY_LEN>()?);
            let encoded = Zeroizing::new(BASE64.encode(&key[..]));
            vault.set(vpn_id, &encoded)?;
            key
        }
    };
    let plaintext = Zeroizing::new(
        serde_json::to_vec(&secrets.0).expect("a string map always serializes"),
    );
    let nonce_bytes = random_array::<NONCE_LEN>()?;
    let ciphertext = cipher(&key)
        .encrypt(
            &Nonce::from(nonce_bytes),
            Payload {
                msg: &plaintext,
                aad: &aad(vpn_id),
            },
        )
        .map_err(|_| VpnSecretError::Corrupt)?;
    db.put_vpn_secret_blob(
        vpn_id,
        &VpnSecretBlob {
            format: FORMAT_V1,
            nonce: nonce_bytes.to_vec(),
            ciphertext,
        },
    )?;
    Ok(())
}

/// The VPN's secrets, or `None` when none were ever stored.
pub fn get(db: &Db, vault: &dyn KeyStore, vpn_id: Uuid) -> Result<Option<VpnSecrets>, VpnSecretError> {
    let Some(blob) = db.get_vpn_secret_blob(vpn_id)? else {
        return Ok(None);
    };
    if blob.format != FORMAT_V1 {
        return Err(VpnSecretError::UnsupportedFormat(blob.format));
    }
    let key = load_key(vault, vpn_id)?.ok_or(VpnSecretError::MissingKey)?;
    let nonce: [u8; NONCE_LEN] = blob
        .nonce
        .as_slice()
        .try_into()
        .map_err(|_| VpnSecretError::Corrupt)?;
    let plaintext = Zeroizing::new(
        cipher(&key)
            .decrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: &blob.ciphertext,
                    aad: &aad(vpn_id),
                },
            )
            .map_err(|_| VpnSecretError::Corrupt)?,
    );
    let map: BTreeMap<String, String> =
        serde_json::from_slice(&plaintext).map_err(|_| VpnSecretError::Corrupt)?;
    Ok(Some(VpnSecrets(map)))
}

/// Remove a VPN's secrets and its vault key. Removing what is not there is
/// not an error. The row goes first: a key left behind opens nothing.
pub fn delete(db: &Db, vault: &dyn KeyStore, vpn_id: Uuid) -> Result<(), VpnSecretError> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    db.delete_vpn_secret_blob(vpn_id)?;
    vault.delete(vpn_id)?;
    Ok(())
}

fn load_key(
    vault: &dyn KeyStore,
    vpn_id: Uuid,
) -> Result<Option<Zeroizing<[u8; KEY_LEN]>>, VpnSecretError> {
    let Some(encoded) = vault.get(vpn_id)? else {
        return Ok(None);
    };
    let encoded = Zeroizing::new(encoded);
    let bytes = Zeroizing::new(
        BASE64
            .decode(encoded.as_bytes())
            .map_err(|_| VpnSecretError::Corrupt)?,
    );
    let key: [u8; KEY_LEN] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| VpnSecretError::Corrupt)?;
    Ok(Some(Zeroizing::new(key)))
}

fn cipher(key: &[u8; KEY_LEN]) -> Aes256Gcm {
    Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key))
}

fn aad(vpn_id: Uuid) -> Vec<u8> {
    format!("protunel-vpn-secrets-v1:{vpn_id}").into_bytes()
}

fn random_array<const N: usize>() -> Result<[u8; N], VpnSecretError> {
    let mut buf = [0u8; N];
    rand::rngs::SysRng
        .try_fill_bytes(&mut buf)
        .map_err(|e| VpnSecretError::Random(e.to_string()))?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::Path;

    #[derive(Default)]
    struct MemVault(RefCell<HashMap<Uuid, String>>);

    impl KeyStore for MemVault {
        fn get(&self, vpn_id: Uuid) -> keyring::Result<Option<String>> {
            Ok(self.0.borrow().get(&vpn_id).cloned())
        }
        fn set(&self, vpn_id: Uuid, key_b64: &str) -> keyring::Result<()> {
            self.0.borrow_mut().insert(vpn_id, key_b64.to_string());
            Ok(())
        }
        fn delete(&self, vpn_id: Uuid) -> keyring::Result<()> {
            self.0.borrow_mut().remove(&vpn_id);
            Ok(())
        }
    }

    fn db() -> Db {
        Db::open(Path::new(":memory:")).unwrap()
    }

    fn sample() -> VpnSecrets {
        let mut s = VpnSecrets::default();
        s.insert("key", "-----BEGIN PRIVATE KEY-----\nFAKEKEYDATA\n-----END PRIVATE KEY-----");
        s.insert("tls-crypt", "FAKE-TLS-CRYPT ".repeat(200));
        s.insert("password", "hunter2");
        s
    }

    #[test]
    fn round_trip_and_large_maps() {
        let (db, vault, id) = (db(), MemVault::default(), Uuid::new_v4());
        let secrets = sample();
        put(&db, &vault, id, &secrets).unwrap();
        assert_eq!(get(&db, &vault, id).unwrap(), Some(secrets));
    }

    #[test]
    fn nothing_stored_is_none() {
        assert_eq!(get(&db(), &MemVault::default(), Uuid::new_v4()).unwrap(), None);
    }

    #[test]
    fn database_holds_no_plaintext() {
        let (db, vault, id) = (db(), MemVault::default(), Uuid::new_v4());
        put(&db, &vault, id, &sample()).unwrap();
        let blob = db.get_vpn_secret_blob(id).unwrap().unwrap();
        let text = String::from_utf8_lossy(&blob.ciphertext);
        assert!(!text.contains("FAKEKEYDATA") && !text.contains("hunter2"));
        assert_eq!(blob.format, FORMAT_V1);
        assert_eq!(blob.nonce.len(), NONCE_LEN);
    }

    #[test]
    fn overwrite_keeps_key_and_uses_fresh_nonce() {
        let (db, vault, id) = (db(), MemVault::default(), Uuid::new_v4());
        put(&db, &vault, id, &sample()).unwrap();
        let key1 = vault.get(id).unwrap().unwrap();
        let nonce1 = db.get_vpn_secret_blob(id).unwrap().unwrap().nonce;

        let mut changed = sample();
        changed.insert("password", "new one");
        put(&db, &vault, id, &changed).unwrap();
        assert_eq!(vault.get(id).unwrap().unwrap(), key1);
        assert_ne!(db.get_vpn_secret_blob(id).unwrap().unwrap().nonce, nonce1);
        assert_eq!(get(&db, &vault, id).unwrap().unwrap().get("password"), Some("new one"));
    }

    #[test]
    fn missing_vault_key_is_reported() {
        let (db, vault, id) = (db(), MemVault::default(), Uuid::new_v4());
        put(&db, &vault, id, &sample()).unwrap();
        vault.delete(id).unwrap();
        assert!(matches!(get(&db, &vault, id), Err(VpnSecretError::MissingKey)));
    }

    #[test]
    fn row_moved_to_another_vpn_does_not_open() {
        let (db, vault) = (db(), MemVault::default());
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        put(&db, &vault, a, &sample()).unwrap();
        // B has a valid key of its own and A's ciphertext under B's id.
        let blob = db.get_vpn_secret_blob(a).unwrap().unwrap();
        vault.set(b, &vault.get(a).unwrap().unwrap()).unwrap();
        db.put_vpn_secret_blob(b, &blob).unwrap();
        assert!(matches!(get(&db, &vault, b), Err(VpnSecretError::Corrupt)));
    }

    #[test]
    fn tampered_ciphertext_and_bad_key_are_corrupt() {
        let (db, vault, id) = (db(), MemVault::default(), Uuid::new_v4());
        put(&db, &vault, id, &sample()).unwrap();
        let mut blob = db.get_vpn_secret_blob(id).unwrap().unwrap();
        blob.ciphertext[0] ^= 1;
        db.put_vpn_secret_blob(id, &blob).unwrap();
        assert!(matches!(get(&db, &vault, id), Err(VpnSecretError::Corrupt)));

        vault.set(id, "not base64!").unwrap();
        assert!(matches!(get(&db, &vault, id), Err(VpnSecretError::Corrupt)));
    }

    #[test]
    fn unknown_format_is_refused() {
        let (db, vault, id) = (db(), MemVault::default(), Uuid::new_v4());
        put(&db, &vault, id, &sample()).unwrap();
        let mut blob = db.get_vpn_secret_blob(id).unwrap().unwrap();
        blob.format = 2;
        db.put_vpn_secret_blob(id, &blob).unwrap();
        assert!(matches!(get(&db, &vault, id), Err(VpnSecretError::UnsupportedFormat(2))));
    }

    #[test]
    fn delete_removes_row_and_key_and_is_idempotent() {
        let (db, vault, id) = (db(), MemVault::default(), Uuid::new_v4());
        put(&db, &vault, id, &sample()).unwrap();
        delete(&db, &vault, id).unwrap();
        assert_eq!(db.get_vpn_secret_blob(id).unwrap(), None);
        assert_eq!(vault.get(id).unwrap(), None);
        delete(&db, &vault, id).unwrap();
    }

    /// Real OS vault (Secret Service, Credential Manager): run by hand with
    /// `cargo test --lib os_vault -- --ignored`.
    #[test]
    #[ignore]
    fn os_vault_round_trip() {
        let (db, id) = (db(), Uuid::new_v4());
        put(&db, &OsVault, id, &sample()).unwrap();
        let result = get(&db, &OsVault, id);
        delete(&db, &OsVault, id).unwrap();
        assert_eq!(result.unwrap(), Some(sample()));
        assert_eq!(OsVault.get(id).unwrap(), None);
    }

    #[test]
    fn debug_never_prints_values() {
        let shown = format!("{:?}", sample());
        assert!(shown.contains("password") && !shown.contains("hunter2"));
    }
}
