//! Registry `index.json` types, cryptographic & structural verification,
//! revocation lookup, and compatible version selection.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use protunel_plugin::ProtocolRange;
use serde::{Deserialize, Serialize};

use crate::crypto::{parse_public_key, verify_minisign};
use crate::error::RegistryError;
use crate::package::MAX_UNPACKED_SIZE;

/// Expected `index.json` format version.
pub const INDEX_FORMAT_VERSION: u32 = 1;

/// Supported `<os>-<arch>` platform keys in the registry index.
pub const KNOWN_PLATFORMS: &[&str] = &[
    "linux-x86_64",
    "linux-aarch64",
    "windows-x86_64",
    "windows-aarch64",
];

/// Trusted comment prefix required on `index.json.minisig`.
const INDEX_TRUSTED_COMMENT_PREFIX: &str = "protunel-plugins index ";

/// Signed registry index (`index.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    pub format: u32,
    pub generated_at: String,
    /// After this time the index is refused (freeze protection). The
    /// registry re-signs the index well before then.
    pub expires: String,
    pub plugins: Vec<PluginEntry>,
    pub revoked: Vec<Revoked>,
}

/// Trust badge assigned to a plugin entry by the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Badge {
    Official,
    Verified,
}

/// Publisher identity metadata for a plugin entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Publisher {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// A single plugin listing inside [`Index::plugins`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub publisher: Publisher,
    pub homepage: String,
    pub license: String,
    pub badge: Badge,
    pub publisher_key: String,
    pub versions: Vec<VersionEntry>,
}

/// A single published version of a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionEntry {
    pub version: String,
    pub protocol: ProtocolRange,
    pub min_protunel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_notes: Option<String>,
    pub packages: BTreeMap<String, PackageRef>,
    /// The version's `plugin.json`, exactly as in its packages (checked by
    /// [`crate::check_listed_manifest`] after download). Lets a host show and
    /// describe a plugin before installing it. Kept as JSON so a newer
    /// manifest still reads on an older host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<serde_json::Value>,
}

/// Download location and integrity metadata for one platform's `.ptplugin` archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageRef {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// Revocation record (kill switch) inside [`Index::revoked`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Revoked {
    pub id: String,
    pub version: String,
    pub reason: String,
}

/// Verifies `index.json` bytes against its minisign signature, trusted comment,
/// format version, anti-rollback `last_seen` timestamp, and structural rules.
pub fn verify_index(
    index: &[u8],
    sig: &str,
    registry_pubkey: &str,
    last_seen: Option<&str>,
) -> Result<Index, RegistryError> {
    verify_index_at(index, sig, registry_pubkey, last_seen, &utc_now())
}

/// [`verify_index`] at a given time (`YYYY-MM-DDTHH:MM:SSZ`), which also
/// refuses an index past its `expires`.
pub fn verify_index_at(
    index: &[u8],
    sig: &str,
    registry_pubkey: &str,
    last_seen: Option<&str>,
    now: &str,
) -> Result<Index, RegistryError> {
    let trusted_comment = verify_minisign(index, sig, registry_pubkey)?;

    let parsed: Index = serde_json::from_slice(index).map_err(|e| {
        let message = if e.to_string().contains("missing field `expires`") {
            "index.json is missing required expires timestamp".to_string()
        } else {
            format!("invalid index.json: {e}")
        };
        RegistryError::Malformed(message)
    })?;

    if parsed.format != INDEX_FORMAT_VERSION {
        return Err(RegistryError::Malformed(format!(
            "unsupported index format {}, expected {INDEX_FORMAT_VERSION}",
            parsed.format
        )));
    }

    if !is_valid_utc_timestamp(&parsed.generated_at) {
        return Err(RegistryError::Malformed(format!(
            "invalid generatedAt timestamp '{}', expected YYYY-MM-DDTHH:MM:SSZ",
            parsed.generated_at
        )));
    }

    let expected_comment = format!("{INDEX_TRUSTED_COMMENT_PREFIX}{}", parsed.generated_at);
    if trusted_comment != expected_comment {
        return Err(RegistryError::BadSignature(format!(
            "trusted comment mismatch: expected '{expected_comment}', got '{trusted_comment}'"
        )));
    }

    if let Some(prev) = last_seen {
        if !is_valid_utc_timestamp(prev) {
            return Err(RegistryError::Malformed(format!(
                "invalid last_seen timestamp '{prev}', expected YYYY-MM-DDTHH:MM:SSZ"
            )));
        }
        if parsed.generated_at.as_str() < prev {
            return Err(RegistryError::Rollback {
                got: parsed.generated_at,
                last_seen: prev.to_string(),
            });
        }
    }

    {
        let expires = &parsed.expires;
        if !is_valid_utc_timestamp(expires) {
            return Err(RegistryError::Malformed(format!(
                "invalid expires timestamp '{expires}', expected YYYY-MM-DDTHH:MM:SSZ"
            )));
        }
        // Same fixed-width format: string order is time order.
        if now >= expires.as_str() {
            return Err(RegistryError::Expired { expires: expires.clone() });
        }
    }

    validate_index_structure(&parsed)?;
    Ok(parsed)
}

/// The current UTC time as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_utc(secs)
}

/// Seconds since the Unix epoch as `YYYY-MM-DDTHH:MM:SSZ`.
pub(crate) fn format_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Returns the revocation record for `(id, version)` if it has been revoked.
pub fn is_revoked<'a>(index: &'a Index, id: &str, version: &str) -> Option<&'a Revoked> {
    index
        .revoked
        .iter()
        .find(|r| r.id == id && r.version == version)
}

/// Selects the newest non-revoked version of `entry` that:
/// - has a package for `platform`,
/// - has `minProtunel <= protunel_version`, and
/// - has a protocol range overlapping `host_protocol`.
pub fn select_version<'a>(
    entry: &'a PluginEntry,
    platform: &str,
    protunel_version: &semver::Version,
    host_protocol: RangeInclusive<u32>,
    revoked: &[Revoked],
) -> Option<&'a VersionEntry> {
    if host_protocol.is_empty() {
        return None;
    }
    let host_min = *host_protocol.start();
    let host_max = *host_protocol.end();

    let mut best: Option<(semver::Version, &'a VersionEntry)> = None;

    for v in &entry.versions {
        if !v.packages.contains_key(platform) {
            continue;
        }
        if revoked
            .iter()
            .any(|r| r.id == entry.id && r.version == v.version)
        {
            continue;
        }
        if !v.protocol.is_valid() {
            continue;
        }
        let overlaps = v.protocol.min <= host_max && host_min <= v.protocol.max;
        if !overlaps {
            continue;
        }
        let Ok(min_app) = semver::Version::parse(&v.min_protunel) else {
            continue;
        };
        if min_app > *protunel_version {
            continue;
        }
        let Ok(ver) = semver::Version::parse(&v.version) else {
            continue;
        };
        if best
            .as_ref()
            .map_or(true, |(best_ver, _)| ver > *best_ver)
        {
            best = Some((ver, v));
        }
    }

    best.map(|(_, v)| v)
}

fn validate_index_structure(index: &Index) -> Result<(), RegistryError> {
    let mut seen_ids = BTreeSet::new();

    for entry in &index.plugins {
        if !is_valid_plugin_id(&entry.id) {
            return Err(RegistryError::Malformed(format!(
                "invalid plugin id '{}'",
                entry.id
            )));
        }
        if !seen_ids.insert(entry.id.as_str()) {
            return Err(RegistryError::Malformed(format!(
                "duplicate plugin id '{}'",
                entry.id
            )));
        }
        if entry.name.trim().is_empty() || entry.name.chars().count() > 80 {
            return Err(RegistryError::Malformed(format!(
                "invalid name for plugin '{}'",
                entry.id
            )));
        }
        if entry.description.trim().is_empty() || entry.description.chars().count() > 240 {
            return Err(RegistryError::Malformed(format!(
                "invalid description for plugin '{}'",
                entry.id
            )));
        }
        if entry.publisher.name.trim().is_empty() {
            return Err(RegistryError::Malformed(format!(
                "empty publisher name for plugin '{}'",
                entry.id
            )));
        }
        if let Some(url) = &entry.publisher.url {
            if !is_https_url(url) {
                return Err(RegistryError::Malformed(format!(
                    "publisher url must use https:// for plugin '{}'",
                    entry.id
                )));
            }
        }
        if !is_https_url(&entry.homepage) {
            return Err(RegistryError::Malformed(format!(
                "homepage must use https:// for plugin '{}'",
                entry.id
            )));
        }
        if entry.license.trim().is_empty() {
            return Err(RegistryError::Malformed(format!(
                "empty license for plugin '{}'",
                entry.id
            )));
        }
        parse_public_key(&entry.publisher_key).map_err(|e| {
            RegistryError::Malformed(format!(
                "invalid publisherKey for plugin '{}': {e}",
                entry.id
            ))
        })?;
        if entry.versions.is_empty() {
            return Err(RegistryError::Malformed(format!(
                "plugin '{}' has no versions",
                entry.id
            )));
        }

        let mut seen_versions = BTreeSet::new();
        for v in &entry.versions {
            if semver::Version::parse(&v.version).is_err() {
                return Err(RegistryError::Malformed(format!(
                    "invalid semver version '{}' for plugin '{}'",
                    v.version, entry.id
                )));
            }
            if !seen_versions.insert(v.version.as_str()) {
                return Err(RegistryError::Malformed(format!(
                    "duplicate version '{}' for plugin '{}'",
                    v.version, entry.id
                )));
            }
            if !v.protocol.is_valid() {
                return Err(RegistryError::Malformed(format!(
                    "invalid protocol range {:?} for plugin '{}' version '{}'",
                    v.protocol, entry.id, v.version
                )));
            }
            if semver::Version::parse(&v.min_protunel).is_err() {
                return Err(RegistryError::Malformed(format!(
                    "invalid minProtunel '{}' for plugin '{}' version '{}'",
                    v.min_protunel, entry.id, v.version
                )));
            }
            if v.packages.is_empty() {
                return Err(RegistryError::Malformed(format!(
                    "no packages listed for plugin '{}' version '{}'",
                    entry.id, v.version
                )));
            }
            for (platform, pkg) in &v.packages {
                if !KNOWN_PLATFORMS.contains(&platform.as_str()) {
                    return Err(RegistryError::Malformed(format!(
                        "unknown platform '{platform}' for plugin '{}' version '{}'",
                        entry.id, v.version
                    )));
                }
                if !is_https_url(&pkg.url) {
                    return Err(RegistryError::Malformed(format!(
                        "package url must use https:// for '{}' '{}' '{platform}'",
                        entry.id, v.version
                    )));
                }
                if !is_lowercase_sha256_hex(&pkg.sha256) {
                    return Err(RegistryError::Malformed(format!(
                        "invalid sha256 '{}' for '{}' '{}' '{platform}'",
                        pkg.sha256, entry.id, v.version
                    )));
                }
                if pkg.size == 0 || pkg.size > MAX_UNPACKED_SIZE {
                    return Err(RegistryError::Malformed(format!(
                        "invalid package size {} for '{}' '{}' '{platform}'",
                        pkg.size, entry.id, v.version
                    )));
                }
            }
        }
    }

    for rev in &index.revoked {
        if !is_valid_plugin_id(&rev.id) {
            return Err(RegistryError::Malformed(format!(
                "invalid revoked plugin id '{}'",
                rev.id
            )));
        }
        if semver::Version::parse(&rev.version).is_err() {
            return Err(RegistryError::Malformed(format!(
                "invalid revoked version '{}' for plugin '{}'",
                rev.version, rev.id
            )));
        }
        if rev.reason.trim().is_empty() {
            return Err(RegistryError::Malformed(format!(
                "empty revocation reason for '{}' '{}'",
                rev.id, rev.version
            )));
        }
    }

    Ok(())
}

/// Validates a plugin identifier (`^[a-z0-9]+(-[a-z0-9]+)*$`, 2..=64 chars).
pub(crate) fn is_valid_plugin_id(id: &str) -> bool {
    let len = id.len();
    if !(2..=64).contains(&len) {
        return false;
    }
    let bytes = id.as_bytes();
    if bytes[0] == b'-' || bytes[len - 1] == b'-' {
        return false;
    }
    let mut prev_hyphen = false;
    for &b in bytes {
        if b == b'-' {
            if prev_hyphen {
                return false;
            }
            prev_hyphen = true;
        } else if b.is_ascii_lowercase() || b.is_ascii_digit() {
            prev_hyphen = false;
        } else {
            return false;
        }
    }
    true
}

/// Validates a 64-character lowercase hexadecimal SHA-256 string.
pub(crate) fn is_lowercase_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_https_url(url: &str) -> bool {
    url.starts_with("https://") && url.len() > "https://".len()
}

/// Strictly validates `YYYY-MM-DDTHH:MM:SSZ`.
pub(crate) fn is_valid_utc_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 20 {
        return false;
    }
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || b[19] != b'Z'
    {
        return false;
    }
    let Some(year) = parse_ascii_u32(&b[0..4]) else {
        return false;
    };
    let Some(month) = parse_ascii_u32(&b[5..7]) else {
        return false;
    };
    let Some(day) = parse_ascii_u32(&b[8..10]) else {
        return false;
    };
    let Some(hour) = parse_ascii_u32(&b[11..13]) else {
        return false;
    };
    let Some(minute) = parse_ascii_u32(&b[14..16]) else {
        return false;
    };
    let Some(second) = parse_ascii_u32(&b[17..19]) else {
        return false;
    };

    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return false;
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

fn parse_ascii_u32(bytes: &[u8]) -> Option<u32> {
    let mut acc: u32 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + u32::from(b - b'0');
    }
    Some(acc)
}

#[cfg(test)]
mod format_tests {
    use super::{format_utc, is_valid_utc_timestamp};

    #[test]
    fn formats_utc_times() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_utc(1_796_814_000), "2026-12-09T11:00:00Z");
        assert!(is_valid_utc_timestamp(&super::utc_now()));
    }
}
