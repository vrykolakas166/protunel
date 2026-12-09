//! `plugin.json` manifest validation and platform executable selection
//! (Sections 8.1, 9, and 12.1 of `docs/vpn-plugin-protocol.md`).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use protunel_plugin::{
    ConfigFieldKind, Feature, FieldTarget, Manifest, ManifestExecutables, MANIFEST_VERSION,
    PROTOCOL_VERSION,
};

const ALLOWED_MANIFEST_KEYS: &[&str] = &[
    "manifestVersion",
    "id",
    "name",
    "version",
    "description",
    "author",
    "license",
    "homepage",
    "protocol",
    "executables",
    "parser",
    "features",
    "import",
    "configFields",
    "signing",
];

/// Returns the `<os>-<arch>` platform key used in `plugin.json` `executables` and `parser`.
pub fn platform_key_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("linux", "aarch64") => Some("linux-aarch64"),
        ("windows", "x86_64") => Some("windows-x86_64"),
        ("windows", "aarch64") => Some("windows-aarch64"),
        _ => None,
    }
}

/// Returns the `<os>-<arch>` key for the current build target.
pub fn current_platform_key() -> Option<&'static str> {
    platform_key_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// Reads and validates `<plugin_dir>/plugin.json` against the protocol v1 manifest contract.
pub fn load_and_validate_manifest(plugin_dir: &Path) -> Result<Manifest, String> {
    let manifest_path = plugin_dir.join("plugin.json");
    let raw = fs::read_to_string(&manifest_path).map_err(|e| {
        format!(
            "failed to read {}: {e}",
            manifest_path.display()
        )
    })?;
    parse_and_validate_manifest(&raw)
}

/// Parses and validates a raw UTF-8 `plugin.json` string against Section 9 /
/// `docs/schemas/plugin-manifest.schema.json`.
pub fn parse_and_validate_manifest(raw: &str) -> Result<Manifest, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid JSON in plugin.json: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "plugin.json root must be a JSON object".to_string())?;

    for key in obj.keys() {
        if !ALLOWED_MANIFEST_KEYS.contains(&key.as_str()) {
            return Err(format!("unknown top-level manifest field `{key}`"));
        }
    }

    let manifest: Manifest = serde_json::from_value(value)
        .map_err(|e| format!("manifest does not match schema: {e}"))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Validates semantic and schema constraints on a deserialized [`Manifest`].
pub fn validate_manifest(manifest: &Manifest) -> Result<(), String> {
    if manifest.manifest_version != MANIFEST_VERSION {
        return Err(format!(
            "unsupported manifestVersion {} (expected {MANIFEST_VERSION})",
            manifest.manifest_version
        ));
    }

    if !is_valid_plugin_id(&manifest.id) {
        return Err(format!(
            "invalid plugin id `{}` (expected 2..=64 chars matching ^[a-z0-9]+(-[a-z0-9]+)*$)",
            manifest.id
        ));
    }

    if manifest.name.is_empty() || manifest.name.len() > 80 {
        return Err("manifest.name must be 1..=80 characters".to_string());
    }

    if !is_valid_semver(&manifest.version) {
        return Err(format!(
            "invalid manifest.version `{}` (expected SemVer 2.0.0)",
            manifest.version
        ));
    }

    if manifest.description.is_empty() || manifest.description.len() > 240 {
        return Err("manifest.description must be 1..=240 characters".to_string());
    }

    if manifest.author.is_empty() || manifest.author.len() > 120 {
        return Err("manifest.author must be 1..=120 characters".to_string());
    }

    if manifest.license.is_empty() || manifest.license.len() > 64 {
        return Err("manifest.license must be 1..=64 characters".to_string());
    }

    if let Some(homepage) = &manifest.homepage {
        if !homepage.starts_with("https://") || homepage.len() > 512 {
            return Err("manifest.homepage must start with `https://` and be <= 512 chars".into());
        }
    }

    if !manifest.protocol.is_valid() {
        return Err(format!(
            "invalid protocol range {}..={}",
            manifest.protocol.min, manifest.protocol.max
        ));
    }
    if !manifest.protocol.contains(PROTOCOL_VERSION) {
        return Err(format!(
            "manifest protocol range {}..={} does not support protocol v{PROTOCOL_VERSION}",
            manifest.protocol.min, manifest.protocol.max
        ));
    }

    if manifest.executables.is_empty() {
        return Err("manifest.executables must declare at least one platform".to_string());
    }
    validate_executables_map("executables", &manifest.executables)?;
    if let Some(parser) = &manifest.parser {
        validate_executables_map("parser", parser)?;
    }

    let mut seen_features = HashSet::new();
    for feat in &manifest.features {
        if !seen_features.insert(*feat) {
            return Err(format!("duplicate feature `{feat}` in manifest.features"));
        }
    }

    if manifest.features.contains(&Feature::Parse) {
        let import = manifest.import.as_ref().ok_or_else(|| {
            "manifest.import is required when `parse` is in manifest.features".to_string()
        })?;
        if import.extensions.is_empty() || import.extensions.len() > 16 {
            return Err("manifest.import.extensions must have 1..=16 entries".to_string());
        }
        let mut seen_exts = HashSet::new();
        for ext in &import.extensions {
            if !is_valid_extension(ext) {
                return Err(format!(
                    "invalid import extension `{ext}` (expected ^\\.[a-z0-9]{{1,16}}$)"
                ));
            }
            if !seen_exts.insert(ext.as_str()) {
                return Err(format!("duplicate import extension `{ext}`"));
            }
        }
        if import.label.is_empty() || import.label.len() > 80 {
            return Err("manifest.import.label must be 1..=80 characters".to_string());
        }
    }

    if let Some(fields) = &manifest.config_fields {
        if fields.len() > 64 {
            return Err("manifest.configFields exceeds maximum of 64 entries".to_string());
        }
        for field in fields {
            if field.name.is_empty() || field.name.len() > 64 || !is_valid_field_name(&field.name) {
                return Err(format!("invalid configField name `{}`", field.name));
            }
            if field.label.is_empty() || field.label.len() > 80 {
                return Err(format!("invalid configField label for `{}`", field.name));
            }
            match field.kind {
                ConfigFieldKind::Select => {
                    let opts = field.options.as_ref().ok_or_else(|| {
                        format!("select configField `{}` requires non-empty options", field.name)
                    })?;
                    if opts.is_empty() || opts.len() > 100 {
                        return Err(format!(
                            "select configField `{}` options must have 1..=100 items",
                            field.name
                        ));
                    }
                }
                _ => {
                    if field.options.is_some() {
                        return Err(format!(
                            "non-select configField `{}` must omit options",
                            field.name
                        ));
                    }
                }
            }
            if matches!(field.kind, ConfigFieldKind::Password | ConfigFieldKind::Pem)
                && field.target != FieldTarget::Secrets
            {
                return Err(format!(
                    "configField `{}` with kind {:?} must target `secrets`",
                    field.name, field.kind
                ));
            }
            if field.target == FieldTarget::Secrets && field.default.is_some() {
                return Err(format!(
                    "secret configField `{}` must not declare a default value",
                    field.name
                ));
            }
        }
    }

    if let Some(signing) = &manifest.signing {
        let key = &signing.minisign_public_key;
        if !key.starts_with("RW") || key.len() < 54 || key.len() > 56 {
            return Err("manifest.signing.minisignPublicKey has invalid format".to_string());
        }
    }

    Ok(())
}

fn validate_executables_map(field_name: &str, map: &ManifestExecutables) -> Result<(), String> {
    for (plat, rel) in [
        ("linux-x86_64", map.linux_x86_64.as_deref()),
        ("windows-x86_64", map.windows_x86_64.as_deref()),
        ("linux-aarch64", map.linux_aarch64.as_deref()),
        ("windows-aarch64", map.windows_aarch64.as_deref()),
    ] {
        if let Some(path) = rel {
            if !is_valid_relative_executable_path(path) {
                return Err(format!(
                    "manifest.{field_name}.{plat} has invalid relative path `{path}`"
                ));
            }
        }
    }
    Ok(())
}

/// Validates a relative POSIX-style executable path inside the plugin directory:
/// no leading `/`, no `\`, no `..` segment, no `//`, only `[A-Za-z0-9._-/]`, 1..=256 chars.
pub fn is_valid_relative_executable_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 256 {
        return false;
    }
    if path.starts_with('/') || path.ends_with('/') || path.contains('\\') || path.contains("//") {
        return false;
    }
    for seg in path.split('/') {
        if seg.is_empty() || seg == ".." || seg == "." {
            return false;
        }
        if !seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return false;
        }
    }
    true
}

/// Selects the relative session executable path for `platform_key`.
pub fn select_session_executable_rel<'a>(
    manifest: &'a Manifest,
    platform_key: &str,
) -> Result<&'a str, String> {
    manifest
        .executables
        .get(platform_key)
        .ok_or_else(|| format!("manifest.executables has no entry for platform `{platform_key}`"))
}

/// Selects the relative `--parse` executable path for `platform_key`, falling back to
/// `manifest.executables` when `manifest.parser` is absent or omits `platform_key` (Section 8.1).
pub fn select_parser_executable_rel<'a>(
    manifest: &'a Manifest,
    platform_key: &str,
) -> Result<&'a str, String> {
    if let Some(parser) = &manifest.parser {
        if let Some(rel) = parser.get(platform_key) {
            return Ok(rel);
        }
    }
    select_session_executable_rel(manifest, platform_key)
}

/// Resolves a relative executable path inside `plugin_dir`, verifying containment (no
/// `..` or symlink escape), existence as a regular file, and executable permission on Unix.
pub fn resolve_plugin_executable(plugin_dir: &Path, rel_path: &str) -> Result<PathBuf, String> {
    if !is_valid_relative_executable_path(rel_path) {
        return Err(format!("invalid relative executable path `{rel_path}`"));
    }

    let canon_dir = fs::canonicalize(plugin_dir).map_err(|e| {
        format!(
            "failed to canonicalize plugin directory {}: {e}",
            plugin_dir.display()
        )
    })?;

    let candidate = plugin_dir.join(rel_path);
    let canon_exe = fs::canonicalize(&candidate).map_err(|e| {
        format!(
            "executable `{rel_path}` not found under {}: {e}",
            plugin_dir.display()
        )
    })?;

    if !canon_exe.starts_with(&canon_dir) {
        return Err(format!(
            "executable `{rel_path}` resolves outside plugin directory"
        ));
    }

    let meta = fs::metadata(&canon_exe)
        .map_err(|e| format!("failed to stat executable `{rel_path}`: {e}"))?;
    if !meta.is_file() {
        return Err(format!("executable `{rel_path}` is not a regular file"));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(format!(
                "executable `{rel_path}` does not have execute permission bits set"
            ));
        }
    }

    Ok(canon_exe)
}

fn is_valid_plugin_id(id: &str) -> bool {
    if id.len() < 2 || id.len() > 64 {
        return false;
    }
    if id.starts_with('-') || id.ends_with('-') || id.contains("--") {
        return false;
    }
    id.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_valid_semver(v: &str) -> bool {
    if v.len() < 5 || v.len() > 64 {
        return false;
    }
    let (without_build, build) = match v.split_once('+') {
        Some((a, b)) => (a, Some(b)),
        None => (v, None),
    };
    let (core, pre) = match without_build.split_once('-') {
        Some((a, b)) => (a, Some(b)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let (Some(maj), Some(min), Some(pat), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    for p in [maj, min, pat] {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if p.len() > 1 && p.starts_with('0') {
            return false;
        }
    }
    if let Some(pre) = pre {
        if pre.is_empty()
            || !pre.split('.').all(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return false;
        }
    }
    if let Some(build) = build {
        if build.is_empty()
            || !build.split('.').all(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return false;
        }
    }
    true
}

fn is_valid_extension(ext: &str) -> bool {
    let Some(rest) = ext.strip_prefix('.') else {
        return false;
    };
    !rest.is_empty()
        && rest.len() <= 16
        && rest
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn is_valid_field_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_MANIFEST: &str = r#"{
      "manifestVersion": 1,
      "id": "openvpn",
      "name": "OpenVPN",
      "version": "0.1.0",
      "description": "Userspace OpenVPN 3 client plugin",
      "author": "protunel contributors",
      "license": "MPL-2.0",
      "protocol": { "min": 1, "max": 1 },
      "executables": {
        "linux-x86_64": "bin/protunel-vpn-openvpn",
        "windows-x86_64": "bin/protunel-vpn-openvpn.exe"
      },
      "parser": {
        "linux-x86_64": "bin/protunel-ovpn-parse"
      },
      "features": ["ipv6", "session-token", "parse"],
      "import": {
        "extensions": [".ovpn", ".conf"],
        "label": "OpenVPN profile"
      }
    }"#;

    #[test]
    fn validates_good_manifest_and_selects_executables() {
        let manifest = parse_and_validate_manifest(VALID_MANIFEST).unwrap();
        assert_eq!(
            select_session_executable_rel(&manifest, "linux-x86_64").unwrap(),
            "bin/protunel-vpn-openvpn"
        );
        assert_eq!(
            select_parser_executable_rel(&manifest, "linux-x86_64").unwrap(),
            "bin/protunel-ovpn-parse"
        );
        // Falls back to `executables` when `parser` omits the platform.
        assert_eq!(
            select_parser_executable_rel(&manifest, "windows-x86_64").unwrap(),
            "bin/protunel-vpn-openvpn.exe"
        );
        assert!(select_session_executable_rel(&manifest, "linux-aarch64").is_err());
    }

    #[test]
    fn rejects_traversal_and_missing_import_spec() {
        assert!(!is_valid_relative_executable_path("../bin/plugin"));
        assert!(!is_valid_relative_executable_path("/usr/bin/plugin"));
        assert!(!is_valid_relative_executable_path("bin\\plugin.exe"));
        assert!(!is_valid_relative_executable_path("bin//plugin"));
        assert!(is_valid_relative_executable_path("bin/plugin-v1"));

        let missing_import = r#"{
          "manifestVersion": 1,
          "id": "demo",
          "name": "Demo",
          "version": "1.0.0",
          "description": "Demo plugin",
          "author": "Test",
          "license": "MIT",
          "protocol": { "min": 1, "max": 1 },
          "executables": { "linux-x86_64": "bin/demo" },
          "features": ["parse"]
        }"#;
        let err = parse_and_validate_manifest(missing_import).unwrap_err();
        assert!(err.contains("manifest.import"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_unknown_top_level_fields() {
        let extra = r#"{
          "manifestVersion": 1,
          "id": "demo",
          "name": "Demo",
          "version": "1.0.0",
          "description": "Demo plugin",
          "author": "Test",
          "license": "MIT",
          "protocol": { "min": 1, "max": 1 },
          "executables": { "linux-x86_64": "bin/demo" },
          "features": [],
          "unexpectedField": true
        }"#;
        let err = parse_and_validate_manifest(extra).unwrap_err();
        assert!(err.contains("unexpectedField"), "unexpected error: {err}");
    }
}
