//! Per-plugin publisher key and registry pinning.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::crypto::public_key_id;
use crate::error::RegistryError;

/// Storage abstraction for pinned plugin keys (and their originating registry).
pub trait PinStore {
    /// Returns the stored pin value for plugin `id`, if any.
    fn get(&self, id: &str) -> Option<String>;

    /// Persists the pin value for plugin `id`.
    fn set(&mut self, id: &str, key: &str);
}

/// Outcome of [`check_pin`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinDecision {
    /// First install for this plugin id: publisher key and registry were pinned.
    Pinned,
    /// Plugin id was already pinned to the same registry and publisher key.
    Matched,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PinRecord {
    registry: String,
    key: String,
}

/// Checks a plugin's `(publisher_key, registry_name)` against `store`.
///
/// - On first install (no existing pin), pins both `registry_name` and
///   `publisher_key` and returns [`PinDecision::Pinned`].
/// - If already pinned to a different registry, returns
///   [`RegistryError::OtherRegistry`].
/// - If already pinned to the same registry with a different publisher key,
///   returns [`RegistryError::KeyChanged`] naming both minisign key IDs.
/// - If both registry and key match, returns [`PinDecision::Matched`].
pub fn check_pin<S: PinStore + ?Sized>(
    store: &mut S,
    id: &str,
    publisher_key: &str,
    registry_name: &str,
) -> Result<PinDecision, RegistryError> {
    let normalized_key = publisher_key.trim();
    let new_key_id = public_key_id(normalized_key)?;

    match store.get(id) {
        None => {
            let record = PinRecord {
                registry: registry_name.to_string(),
                key: normalized_key.to_string(),
            };
            let encoded = serde_json::to_string(&record)
                .map_err(|e| RegistryError::Malformed(format!("failed encoding pin record: {e}")))?;
            store.set(id, &encoded);
            Ok(PinDecision::Pinned)
        }
        Some(existing) => {
            let record: PinRecord = serde_json::from_str(&existing).map_err(|e| {
                RegistryError::Malformed(format!("corrupt pin record for plugin '{id}': {e}"))
            })?;

            if record.registry != registry_name {
                return Err(RegistryError::OtherRegistry {
                    id: id.to_string(),
                    pinned_registry: record.registry,
                    requested_registry: registry_name.to_string(),
                });
            }

            if record.key.trim() != normalized_key {
                let pinned_key_id = public_key_id(record.key.trim())
                    .unwrap_or_else(|_| record.key.clone());
                return Err(RegistryError::KeyChanged {
                    id: id.to_string(),
                    pinned_key_id,
                    new_key_id,
                });
            }

            Ok(PinDecision::Matched)
        }
    }
}

/// Reads the publisher key from a stored pin. Bare keys from early installs
/// remain readable; malformed records fail closed.
pub fn pinned_key<S: PinStore + ?Sized>(store: &S, id: &str) -> Result<Option<String>, RegistryError> {
    let Some(value) = store.get(id) else { return Ok(None) };
    let key = if value.trim().starts_with("RW") {
        value.trim().to_string()
    } else {
        serde_json::from_str::<PinRecord>(&value)
            .map_err(|e| RegistryError::Malformed(format!("corrupt pin record for plugin '{id}': {e}")))?
            .key
    };
    public_key_id(&key)?;
    Ok(Some(key))
}

/// Simple in-memory [`PinStore`] backed by a [`BTreeMap`].
#[derive(Debug, Clone, Default)]
pub struct MemoryPinStore {
    entries: BTreeMap<String, String>,
}

impl MemoryPinStore {
    /// Creates an empty in-memory pin store.
    pub fn new() -> Self {
        Self::default()
    }
}

impl PinStore for MemoryPinStore {
    fn get(&self, id: &str) -> Option<String> {
        self.entries.get(id).cloned()
    }

    fn set(&mut self, id: &str, key: &str) {
        self.entries.insert(id.to_string(), key.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: &str = "RWTJ3x8eumFtbX2myiVNwCPKsnyuLBJiOD+qLlGlUhjmB+dvrTXs3QH5";

    #[test]
    fn pinned_key_reads_record_and_legacy_key() {
        let mut store = MemoryPinStore::new();
        check_pin(&mut store, "demo", KEY, "official").unwrap();
        assert_eq!(pinned_key(&store, "demo").unwrap().as_deref(), Some(KEY));
        store.set("old", KEY);
        assert_eq!(pinned_key(&store, "old").unwrap().as_deref(), Some(KEY));
    }
}
