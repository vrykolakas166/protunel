//! Secret redaction and leak detection helpers.
//!
//! Secret values must never be printed in any log, error message, or check output.

use std::collections::BTreeMap;

/// Placeholder substituted for redacted secret values.
pub const REDACTED: &str = "<REDACTED>";

/// Minimum secret value length checked when scanning plugin output for accidental leaks.
/// Avoids false positives on trivial 1-3 character strings while catching real passwords,
/// tokens, PEM blocks, and test canaries.
const MIN_LEAK_CHECK_LEN: usize = 4;

/// Returns a copy of `secrets` with every value replaced by [`REDACTED`].
pub fn redact_secrets_map(secrets: &BTreeMap<String, String>) -> BTreeMap<String, &'static str> {
    secrets
        .keys()
        .map(|k| (k.clone(), REDACTED))
        .collect()
}

/// Formats a secrets map safely as `{key1: <REDACTED>, ...}` without exposing any values.
pub fn format_redacted_secrets(secrets: &BTreeMap<String, String>) -> String {
    if secrets.is_empty() {
        return "{}".to_string();
    }
    let inner = secrets
        .keys()
        .map(|k| format!("{k}: {REDACTED}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{{inner}}}")
}

/// Replaces any occurrence of a non-empty secret value in `text` with [`REDACTED`].
/// Longer secrets are replaced first so substrings do not leave partial leaks behind.
pub fn redact_text(text: &str, secrets: &BTreeMap<String, String>) -> String {
    if secrets.is_empty() || text.is_empty() {
        return text.to_string();
    }
    let mut values: Vec<&str> = secrets
        .values()
        .map(String::as_str)
        .filter(|v| !v.is_empty())
        .collect();
    values.sort_by(|a, b| b.len().cmp(&a.len()));
    values.dedup();

    let mut out = text.to_string();
    for val in values {
        if out.contains(val) {
            out = out.replace(val, REDACTED);
        }
    }
    out
}

/// Scans `text` for any leaked secret value (length >= 4 bytes) and returns the
/// matching secret **key** name (never the secret value itself).
pub fn find_leaked_secret_key(text: &str, secrets: &BTreeMap<String, String>) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    for (key, val) in secrets {
        if val.len() >= MIN_LEAK_CHECK_LEN && text.contains(val.as_str()) {
            return Some(key.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_map_and_text_without_leaking_values() {
        let mut secrets = BTreeMap::new();
        secrets.insert("password".into(), "super-secret-pass".into());
        secrets.insert("token".into(), "tok-12345".into());

        let map = redact_secrets_map(&secrets);
        assert_eq!(map.get("password"), Some(&REDACTED));
        assert_eq!(map.get("token"), Some(&REDACTED));

        let formatted = format_redacted_secrets(&secrets);
        assert!(!formatted.contains("super-secret-pass"));
        assert!(!formatted.contains("tok-12345"));
        assert!(formatted.contains("password: <REDACTED>"));

        let line = "auth failed for super-secret-pass with tok-12345";
        let scrubbed = redact_text(line, &secrets);
        assert_eq!(scrubbed, "auth failed for <REDACTED> with <REDACTED>");
        assert_eq!(
            find_leaked_secret_key(line, &secrets).as_deref(),
            Some("password")
        );
        assert_eq!(find_leaked_secret_key(&scrubbed, &secrets), None);
    }

    #[test]
    fn ignores_very_short_values_in_leak_scan() {
        let mut secrets = BTreeMap::new();
        secrets.insert("tiny".into(), "ok".into());
        assert_eq!(find_leaked_secret_key("status ok", &secrets), None);
    }
}
