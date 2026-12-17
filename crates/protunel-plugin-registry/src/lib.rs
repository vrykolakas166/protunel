//! Client-side verification, selection, pinning, and atomic installation for
//! the `protunel` online plugin library.
//!
//! This crate performs no networking and has no UI dependencies; callers fetch
//! `index.json`, `index.json.minisig`, and `.ptplugin` archives themselves and
//! pass the raw bytes here.

#![forbid(unsafe_code)]

pub mod crypto;
pub mod error;
pub mod index;
pub mod package;
pub mod pin;

pub use crate::crypto::{public_key_id, sha256_hex};
pub use crate::error::RegistryError;
pub use crate::index::{
    is_revoked, select_version, utc_now, verify_index, verify_index_at, Badge, Index, PackageRef, PluginEntry, Publisher,
    Revoked, VersionEntry, INDEX_FORMAT_VERSION, KNOWN_PLATFORMS,
};
pub use crate::package::{
    check_listed_manifest, install, verify_package, verify_installed_dir, VerifiedPackage, MAX_PACKAGE_FILES, MAX_UNPACKED_SIZE,
};
pub use crate::pin::{check_pin, pinned_key, MemoryPinStore, PinDecision, PinStore};
