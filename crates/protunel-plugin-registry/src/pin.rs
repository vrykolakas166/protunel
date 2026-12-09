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
