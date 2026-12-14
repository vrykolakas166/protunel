//! `.ptplugin` archive verification and atomic installation.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};

use protunel_plugin::{Manifest, MANIFEST_VERSION};
use zip::ZipArchive;

use crate::crypto::{parse_public_key, sha256_hex, verify_minisign};
use crate::error::RegistryError;
use crate::index::{is_lowercase_sha256_hex, is_valid_plugin_id, PackageRef};

/// Maximum total unpacked size of a `.ptplugin` archive (300 MiB).
pub const MAX_UNPACKED_SIZE: u64 = 300 * 1024 * 1024;

/// Maximum number of entries allowed in a `.ptplugin` archive.
pub const MAX_PACKAGE_FILES: usize = 1024;

const SHA256SUMS_PATH: &str = "SHA256SUMS";
const SHA256SUMS_SIG_PATH: &str = "SHA256SUMS.minisig";
const MANIFEST_PATH: &str = "plugin.json";

/// Unix file type mask (`S_IFMT`) and known mode constants.
const S_IFMT: u32 = 0o170000;
const S_IFLNK: u32 = 0o120000;
const S_IFREG: u32 = 0o100000;
const S_IFDIR: u32 = 0o040000;

/// Re-check an installed tree immediately before execution. Directory entries
/// are walked rather than trusting paths from the checksum file.
pub fn verify_installed_dir(dir: &Path, key: &str, id: &str, version: &str) -> Result<Manifest, RegistryError> {
    if fs::symlink_metadata(dir)?.file_type().is_symlink() { return Err(RegistryError::Symlink(dir.display().to_string())); }
    if let Some(parent) = dir.parent() {
        if fs::symlink_metadata(parent)?.file_type().is_symlink() { return Err(RegistryError::Symlink(parent.display().to_string())); }
    }
    let sums = fs::read(dir.join(SHA256SUMS_PATH))?;
    let sig = fs::read_to_string(dir.join(SHA256SUMS_SIG_PATH))?;
    verify_minisign(&sums, &sig, key)?;
    verify_installed_files(dir, &sums, id, version)
}

fn verify_installed_files(dir: &Path, sums: &[u8], id: &str, version: &str) -> Result<Manifest, RegistryError> {
    let listed = parse_sha256sums(std::str::from_utf8(&sums)
        .map_err(|_| RegistryError::Malformed("SHA256SUMS is not UTF-8".into()))?)?;
    let mut seen = BTreeSet::new();
    let mut pending = vec![(dir.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = pending.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| RegistryError::Malformed("non-UTF-8 plugin path".into()))?;
            let rel = format!("{prefix}{name}");
            let kind = entry.file_type()?;
            if kind.is_symlink() { return Err(RegistryError::Malformed(format!("symlink in plugin: {rel}"))); }
            if kind.is_dir() { pending.push((entry.path(), format!("{rel}/"))); continue; }
            if !kind.is_file() { return Err(RegistryError::Malformed(format!("non-regular plugin file: {rel}"))); }
            if rel == SHA256SUMS_PATH || rel == SHA256SUMS_SIG_PATH { continue; }
            let expected = listed.get(&rel).ok_or_else(|| RegistryError::Malformed(format!("unlisted plugin file: {rel}")))?;
            let actual = sha256_hex(&fs::read(entry.path())?);
            if &actual != expected { return Err(RegistryError::HashMismatch { subject: rel, expected: expected.clone(), actual }); }
            seen.insert(rel);
        }
    }
    if seen.len() != listed.len() { return Err(RegistryError::Malformed("listed plugin file is missing".into())); }
    let manifest: Manifest = serde_json::from_slice(&fs::read(dir.join(MANIFEST_PATH))?)
        .map_err(|e| RegistryError::Malformed(format!("invalid plugin.json: {e}")))?;
    if manifest.id != id || manifest.version != version {
        return Err(RegistryError::Malformed("installed plugin identity changed".into()));
    }
    Ok(manifest)
}

#[cfg(test)]
mod installed_tests {
    use super::*;

    #[test]
    fn installed_files_reject_tampering_and_unlisted_files() {
        let root = std::env::temp_dir().join(format!("pt-verify-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let manifest = br#"{"manifestVersion":1,"id":"demo","name":"Demo","version":"0.2.0","description":"d","author":"a","license":"MIT","protocol":{"min":1,"max":1},"executables":{"linux-x86_64":"bin/demo"},"features":[]}"#;
        fs::write(root.join("plugin.json"), manifest).unwrap();
        let sums = format!("{}  plugin.json", sha256_hex(manifest));
        assert!(verify_installed_files(&root, sums.as_bytes(), "demo", "0.2.0").is_ok());
        fs::write(root.join("extra"), b"x").unwrap();
        assert!(verify_installed_files(&root, sums.as_bytes(), "demo", "0.2.0").is_err());
        fs::remove_file(root.join("extra")).unwrap();
        fs::write(root.join("plugin.json"), b"changed").unwrap();
        assert!(verify_installed_files(&root, sums.as_bytes(), "demo", "0.2.0").is_err());
        fs::remove_dir_all(root).unwrap();
    }
}

/// A `.ptplugin` package whose outer hash, size, zip safety, publisher
/// signature, `SHA256SUMS`, and `plugin.json` manifest have all been verified.
#[derive(Debug, Clone)]
pub struct VerifiedPackage {
    manifest: Manifest,
    platform: String,
    payload_files: BTreeMap<String, Vec<u8>>,
    sha256sums: Vec<u8>,
    sha256sums_sig: Vec<u8>,
}

impl VerifiedPackage {
    /// Returns the parsed and verified `plugin.json` manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Returns the target `<os>-<arch>` platform verified for this package.
    pub fn platform(&self) -> &str {
        &self.platform
    }

    /// Returns the verified payload files (excluding `SHA256SUMS` and
    /// `SHA256SUMS.minisig`), keyed by normalized relative forward-slash path.
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.payload_files
    }
}

/// Verifies a `.ptplugin` zip archive in memory against the signed index's
/// [`PackageRef`], the publisher's minisign public key, and expected identity.
pub fn verify_package(
    bytes: &[u8],
    expected: &PackageRef,
    publisher_key: &str,
    entry_id: &str,
    version: &str,
    platform: &str,
) -> Result<VerifiedPackage, RegistryError> {
    // 1. Check archive byte length.
    let actual_size = bytes.len() as u64;
    if actual_size != expected.size {
        return Err(RegistryError::SizeMismatch {
            expected: expected.size,
            actual: actual_size,
        });
    }

    // 2. Check outer archive SHA-256.
    let actual_sha256 = sha256_hex(bytes);
    if actual_sha256 != expected.sha256 {
        return Err(RegistryError::HashMismatch {
            subject: "package".to_string(),
            expected: expected.sha256.clone(),
            actual: actual_sha256,
        });
    }

    // 3. Validate publisher key upfront.
    let _ = parse_public_key(publisher_key)?;

    // 4. Open zip and enforce safety & resource limits.
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| RegistryError::Malformed(format!("invalid zip archive: {e}")))?;

    if archive.len() > MAX_PACKAGE_FILES {
        return Err(RegistryError::TooLarge(format!(
            "archive contains {} entries, exceeding limit of {MAX_PACKAGE_FILES}",
            archive.len()
        )));
    }

    let mut total_unpacked: u64 = 0;
    let mut payload_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut sha256sums: Option<Vec<u8>> = None;
    let mut sha256sums_sig: Option<Vec<u8>> = None;

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| RegistryError::Malformed(format!("failed reading zip entry {i}: {e}")))?;

        let raw_name = entry
            .name()
            .map_err(|e| RegistryError::Malformed(format!("invalid zip entry name at {i}: {e}")))?
            .into_owned();

        // Reject symlinks via both zip helper and explicit Unix mode bits.
        if entry.is_symlink()
            || entry
                .unix_mode()
                .is_some_and(|mode| (mode & S_IFMT) == S_IFLNK)
        {
            return Err(RegistryError::Symlink(raw_name));
        }

        // Reject special Unix file types (FIFOs, device nodes, sockets).
        if let Some(mode) = entry.unix_mode() {
            let file_type = mode & S_IFMT;
            if file_type != 0 && file_type != S_IFREG && file_type != S_IFDIR {
                return Err(RegistryError::UnsafePath(format!(
                    "disallowed unix file mode {mode:#o} for '{raw_name}'"
                )));
            }
        }

        let is_dir = entry.is_dir();
        let clean_path = validate_archive_path(&raw_name, is_dir)?;
        if is_dir {
            continue;
        }

        // Enforce unpacked size limit using both declared size and bounded reads
        // so crafted headers cannot exhaust memory.
        let declared = entry.size();
        if total_unpacked.saturating_add(declared) > MAX_UNPACKED_SIZE {
            return Err(RegistryError::TooLarge(format!(
                "unpacked archive exceeds {MAX_UNPACKED_SIZE} bytes"
            )));
        }

        let remaining = MAX_UNPACKED_SIZE - total_unpacked;
        let mut buf = Vec::with_capacity(declared.min(64 * 1024) as usize);
        let mut limited = entry.take(remaining.saturating_add(1));
        limited.read_to_end(&mut buf)?;

        if (buf.len() as u64) > remaining {
            return Err(RegistryError::TooLarge(format!(
                "unpacked archive exceeds {MAX_UNPACKED_SIZE} bytes"
            )));
        }
        total_unpacked = total_unpacked.saturating_add(buf.len() as u64);

        match clean_path.as_str() {
            SHA256SUMS_PATH => {
                if sha256sums.replace(buf).is_some() {
                    return Err(RegistryError::Malformed(format!(
                        "duplicate archive entry: {SHA256SUMS_PATH}"
                    )));
                }
            }
            SHA256SUMS_SIG_PATH => {
                if sha256sums_sig.replace(buf).is_some() {
                    return Err(RegistryError::Malformed(format!(
                        "duplicate archive entry: {SHA256SUMS_SIG_PATH}"
                    )));
                }
            }
            _ => {
                if payload_files.insert(clean_path.clone(), buf).is_some() {
                    return Err(RegistryError::Malformed(format!(
                        "duplicate archive entry: {clean_path}"
                    )));
                }
            }
        }
    }

    // 5. Verify SHA256SUMS.minisig with publisher_key.
    let sha256sums = sha256sums
        .ok_or_else(|| RegistryError::Malformed(format!("missing {SHA256SUMS_PATH} in package")))?;
    let sha256sums_sig = sha256sums_sig.ok_or_else(|| {
        RegistryError::Malformed(format!("missing {SHA256SUMS_SIG_PATH} in package"))
    })?;
    let sig_str = std::str::from_utf8(&sha256sums_sig).map_err(|_| {
        RegistryError::BadSignature(format!("{SHA256SUMS_SIG_PATH} is not valid UTF-8"))
    })?;
    let _ = verify_minisign(&sha256sums, sig_str, publisher_key)?;

    // 6. Parse SHA256SUMS and verify exact file list & hashes.
    let sums_str = std::str::from_utf8(&sha256sums)
        .map_err(|_| RegistryError::Malformed(format!("{SHA256SUMS_PATH} is not valid UTF-8")))?;
    let listed_hashes = parse_sha256sums(sums_str)?;

    for path in payload_files.keys() {
        if !listed_hashes.contains_key(path) {
            return Err(RegistryError::Malformed(format!(
                "extra file in archive not listed in {SHA256SUMS_PATH}: {path}"
            )));
        }
    }
    for (path, expected_hash) in &listed_hashes {
        let Some(data) = payload_files.get(path) else {
            return Err(RegistryError::Malformed(format!(
                "file listed in {SHA256SUMS_PATH} is missing from archive: {path}"
            )));
        };
        let actual_hash = sha256_hex(data);
        if &actual_hash != expected_hash {
            return Err(RegistryError::HashMismatch {
                subject: path.clone(),
                expected: expected_hash.clone(),
                actual: actual_hash,
            });
        }
    }

    // 7. Parse and cross-check plugin.json manifest.
    let manifest_bytes = payload_files
        .get(MANIFEST_PATH)
        .ok_or_else(|| RegistryError::Malformed(format!("missing {MANIFEST_PATH} in package")))?;
    let manifest: Manifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| RegistryError::Malformed(format!("invalid {MANIFEST_PATH}: {e}")))?;

    if manifest.manifest_version != MANIFEST_VERSION {
        return Err(RegistryError::ManifestMismatch(format!(
            "manifestVersion {} does not match expected {MANIFEST_VERSION}",
            manifest.manifest_version
        )));
    }
    if !is_valid_plugin_id(&manifest.id) {
        return Err(RegistryError::ManifestMismatch(format!(
            "invalid manifest id '{}'",
            manifest.id
        )));
    }
    if manifest.id != entry_id {
        return Err(RegistryError::ManifestMismatch(format!(
            "manifest id '{}' does not match expected '{entry_id}'",
            manifest.id
        )));
    }
    if semver::Version::parse(&manifest.version).is_err() {
        return Err(RegistryError::ManifestMismatch(format!(
            "invalid manifest version '{}'",
            manifest.version
        )));
    }
    if manifest.version != version {
        return Err(RegistryError::ManifestMismatch(format!(
            "manifest version '{}' does not match expected '{version}'",
            manifest.version
        )));
    }
    if !manifest.protocol.is_valid() {
        return Err(RegistryError::ManifestMismatch(format!(
            "invalid manifest protocol range {:?}",
            manifest.protocol
        )));
    }
    if let Some(signing) = &manifest.signing {
        if signing.minisign_public_key.trim() != publisher_key.trim() {
            return Err(RegistryError::ManifestMismatch(
                "manifest signing.minisignPublicKey does not match publisherKey".to_string(),
            ));
        }
    }

    // 8. Verify executable (and optional parser) for the target platform.
    let exec_path = manifest.executables.get(platform).ok_or_else(|| {
        RegistryError::MissingExecutable {
            platform: platform.to_string(),
            path: "<not declared in plugin.json>".to_string(),
        }
    })?;
    let clean_exec = validate_archive_path(exec_path, false)?;
    if !payload_files.contains_key(&clean_exec) {
        return Err(RegistryError::MissingExecutable {
            platform: platform.to_string(),
            path: exec_path.to_string(),
        });
    }

    if let Some(parser) = &manifest.parser {
        if let Some(parser_path) = parser.get(platform) {
            let clean_parser = validate_archive_path(parser_path, false)?;
            if !payload_files.contains_key(&clean_parser) {
                return Err(RegistryError::MissingExecutable {
                    platform: platform.to_string(),
                    path: parser_path.to_string(),
                });
            }
        }
    }

    Ok(VerifiedPackage {
        manifest,
        platform: platform.to_string(),
        payload_files,
        sha256sums,
        sha256sums_sig,
    })
}

/// Unpacks a [`VerifiedPackage`] into `plugins_dir/<id>/<version>` atomically.
///
/// Files are written into a sibling temporary directory
/// `<version>.tmp-<random>`, executable bits are set on Unix for the manifest's
/// executables and parser, files are `fsync`ed, and the temporary directory is
/// renamed into place. Refuses to overwrite an existing version directory and
/// removes the temporary directory on any error.
/// Checks a downloaded package's `plugin.json` against the manifest its
/// index entry lists. Both are compared as JSON values, so formatting and key
/// order do not matter but every field does: what the host showed before the
/// install is what it installs. An entry with no listed manifest passes.
pub fn check_listed_manifest(
    listed: Option<&serde_json::Value>,
    verified: &VerifiedPackage,
) -> Result<(), RegistryError> {
    let Some(listed) = listed else {
        return Ok(());
    };
    let raw = verified
        .files()
        .get("plugin.json")
        .ok_or_else(|| RegistryError::ManifestMismatch("package has no plugin.json".into()))?;
    let actual: serde_json::Value = serde_json::from_slice(raw)
        .map_err(|e| RegistryError::ManifestMismatch(format!("plugin.json is not JSON: {e}")))?;
    if &actual != listed {
        return Err(RegistryError::ManifestMismatch(
            "plugin.json differs from the manifest the library lists for this version".into(),
        ));
    }
    Ok(())
}

pub fn install(verified: &VerifiedPackage, plugins_dir: &Path) -> Result<PathBuf, RegistryError> {
    let id = &verified.manifest.id;
    let version = &verified.manifest.version;

    validate_single_segment(id)?;
    validate_single_segment(version)?;

    let plugin_dir = plugins_dir.join(id);
    let final_dir = plugin_dir.join(version);

    if final_dir.exists() {
        return Err(RegistryError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("plugin version directory already exists: {}", final_dir.display()),
        )));
    }

    fs::create_dir_all(&plugin_dir)?;

    let temp_dir = tempfile::Builder::new()
        .prefix(&format!("{version}.tmp-"))
        .tempdir_in(&plugin_dir)?;

    // Write payload files plus SHA256SUMS and SHA256SUMS.minisig so load-time
    // re-verification can check the installed directory against the pinned key.
    for (rel_path, content) in &verified.payload_files {
        write_file_synced(temp_dir.path(), rel_path, content)?;
    }
    write_file_synced(temp_dir.path(), SHA256SUMS_PATH, &verified.sha256sums)?;
    write_file_synced(
        temp_dir.path(),
        SHA256SUMS_SIG_PATH,
        &verified.sha256sums_sig,
    )?;

    #[cfg(unix)]
    set_executable_permissions(temp_dir.path(), &verified.manifest)?;

    if final_dir.exists() {
        return Err(RegistryError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("plugin version directory already exists: {}", final_dir.display()),
        )));
    }

    // Rename into place while `temp_dir` is still owned; if rename fails,
    // `temp_dir` cleans up on drop. Once rename succeeds, disarm cleanup.
    fs::rename(temp_dir.path(), &final_dir)?;
    let _ = temp_dir.keep();

    #[cfg(unix)]
    {
        if let Ok(dir_handle) = File::open(&plugin_dir) {
            let _ = dir_handle.sync_all();
        }
    }

    Ok(final_dir)
}

fn write_file_synced(root: &Path, rel_path: &str, content: &[u8]) -> Result<(), RegistryError> {
    let clean = validate_archive_path(rel_path, false)?;
    let mut dest = root.to_path_buf();
    for segment in clean.split('/') {
        dest.push(segment);
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = File::create(&dest)?;
    file.write_all(content)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(unix)]
fn set_executable_permissions(root: &Path, manifest: &Manifest) -> Result<(), RegistryError> {
    use std::os::unix::fs::PermissionsExt;

    let mut exec_paths = BTreeSet::new();
    collect_manifest_executables(&manifest.executables, &mut exec_paths);
    if let Some(parser) = &manifest.parser {
        collect_manifest_executables(parser, &mut exec_paths);
    }

    for rel_path in exec_paths {
        let clean = validate_archive_path(&rel_path, false)?;
        let mut full = root.to_path_buf();
        for segment in clean.split('/') {
            full.push(segment);
        }
        if full.is_file() {
            fs::set_permissions(&full, fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn collect_manifest_executables(
    execs: &protunel_plugin::ManifestExecutables,
    out: &mut BTreeSet<String>,
) {
    for candidate in [
        &execs.linux_x86_64,
        &execs.linux_aarch64,
        &execs.windows_x86_64,
        &execs.windows_aarch64,
    ]
    .into_iter()
    .flatten()
    {
        out.insert(candidate.clone());
    }
}

fn parse_sha256sums(contents: &str) -> Result<BTreeMap<String, String>, RegistryError> {
    let mut map = BTreeMap::new();
    for (idx, raw_line) in contents.lines().enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            return Err(RegistryError::Malformed(format!(
                "empty line {} in {SHA256SUMS_PATH}",
                idx + 1
            )));
        }
        let Some((hash, path)) = line.split_once("  ") else {
            return Err(RegistryError::Malformed(format!(
                "malformed line {} in {SHA256SUMS_PATH}: expected '<sha256>  <path>'",
                idx + 1
            )));
        };
        if !is_lowercase_sha256_hex(hash) {
            return Err(RegistryError::Malformed(format!(
                "invalid sha256 on line {} in {SHA256SUMS_PATH}",
                idx + 1
            )));
        }
        let clean_path = validate_archive_path(path, false)?;
        if clean_path == SHA256SUMS_PATH || clean_path == SHA256SUMS_SIG_PATH {
            return Err(RegistryError::Malformed(format!(
                "{SHA256SUMS_PATH} must not list signature file '{clean_path}'"
            )));
        }
        if map.insert(clean_path.clone(), hash.to_string()).is_some() {
            return Err(RegistryError::Malformed(format!(
                "duplicate path '{clean_path}' in {SHA256SUMS_PATH}"
            )));
        }
    }
    if map.is_empty() {
        return Err(RegistryError::Malformed(format!(
            "{SHA256SUMS_PATH} is empty"
        )));
    }
    Ok(map)
}

/// Validates a relative forward-slash archive path, rejecting absolute paths,
/// backslashes, NUL bytes, Windows drive prefixes, `.` and `..` segments, and
/// empty segments.
pub(crate) fn validate_archive_path(raw: &str, is_dir: bool) -> Result<String, RegistryError> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') || raw.starts_with('/') {
        return Err(RegistryError::UnsafePath(raw.to_string()));
    }

    let trimmed = if is_dir {
        raw.strip_suffix('/').unwrap_or(raw)
    } else {
        if raw.ends_with('/') {
            return Err(RegistryError::UnsafePath(raw.to_string()));
        }
        raw
    };

    if trimmed.is_empty() {
        return Err(RegistryError::UnsafePath(raw.to_string()));
    }

    for (idx, segment) in trimmed.split('/').enumerate() {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(RegistryError::UnsafePath(raw.to_string()));
        }
        if idx == 0 && segment.contains(':') {
            return Err(RegistryError::UnsafePath(raw.to_string()));
        }
    }

    Ok(trimmed.to_string())
}

fn validate_single_segment(segment: &str) -> Result<(), RegistryError> {
    if segment.is_empty()
        || segment == "."
        || segment == ".."
        || segment.contains('/')
        || segment.contains('\\')
        || segment.contains('\0')
        || segment.contains(':')
    {
        return Err(RegistryError::UnsafePath(segment.to_string()));
    }
    Ok(())
}
