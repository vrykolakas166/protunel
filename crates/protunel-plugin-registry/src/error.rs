//! Structured error type for plugin registry verification and installation.

use std::io;

use thiserror::Error;

/// Errors returned by registry index verification, package verification,
/// key pinning, and atomic installation.
#[derive(Debug, Error)]
pub enum RegistryError {
    /// Minisign public key, signature, or trusted comment failed verification.
    #[error("invalid signature: {0}")]
    BadSignature(String),

    /// The index `generatedAt` timestamp is older than the previously seen index.
    #[error("index rollback detected: generatedAt {got} is older than last seen {last_seen}")]
    Rollback { got: String, last_seen: String },

    /// The index is past its `expires` time: a mirror or attacker may be
    /// serving an old copy that hides newer revocations.
    #[error("the plugin library index expired at {expires}")]
    Expired { expires: String },

    /// The downloaded package size does not match the signed index metadata.
    #[error("package size mismatch: expected {expected} bytes, got {actual} bytes")]
    SizeMismatch { expected: u64, actual: u64 },

    /// A SHA-256 digest (outer archive or payload file) did not match.
    #[error("hash mismatch for {subject}: expected {expected}, got {actual}")]
    HashMismatch {
        subject: String,
        expected: String,
        actual: String,
    },

    /// An archive entry or manifest executable path is absolute, contains `..`,
    /// uses backslashes, or is otherwise unsafe.
    #[error("unsafe archive path: {0}")]
    UnsafePath(String),

    /// A symbolic link was encountered inside a `.ptplugin` archive.
    #[error("symlink not allowed in package: {0}")]
    Symlink(String),

    /// The archive exceeds the unpacked byte limit or entry count limit.
    #[error("package exceeds size or entry limit: {0}")]
    TooLarge(String),

    /// `plugin.json` does not match the expected plugin id, version, protocol,
    /// or signing metadata.
    #[error("manifest mismatch: {0}")]
    ManifestMismatch(String),

    /// The executable (or parser executable) declared for the target platform
    /// is missing from `plugin.json` or from the archive.
    #[error("missing executable for platform {platform}: {path}")]
    MissingExecutable { platform: String, path: String },

    /// A plugin's publisher key changed from the previously pinned key.
    #[error("publisher key changed for plugin {id}: pinned key {pinned_key_id}, got key {new_key_id}")]
    KeyChanged {
        id: String,
        pinned_key_id: String,
        new_key_id: String,
    },

    /// A plugin id is already pinned to a different registry.
    #[error("plugin {id} is already pinned to registry '{pinned_registry}', refusing '{requested_registry}'")]
    OtherRegistry {
        id: String,
        pinned_registry: String,
        requested_registry: String,
    },

    /// The requested plugin version appears in the registry's revocation list.
    #[error("plugin {id} version {version} is revoked: {reason}")]
    Revoked {
        id: String,
        version: String,
        reason: String,
    },

    /// Index JSON, `SHA256SUMS`, `plugin.json`, or archive structure is invalid.
    #[error("malformed registry or package data: {0}")]
    Malformed(String),

    /// Filesystem or archive I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}
