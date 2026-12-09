#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use ovpn_profile::{
    parse, split_secrets, ParseError, Profile, Proto, RemoteCertTls, RouteGateway, RouteNetwork,
};
use protunel_plugin::{
    ExternalFileEncoding, ExternalFileRef, FieldTarget, JsonObject, ParseErrorCode,
    ParseErrorDetail, ParseFailure, ParseResult, ParseSuccess, SecretFieldDescriptor,
    SecretFieldKind,
};
use serde_json::{json, Value};

/// Maximum accepted profile file size (1 MiB).
const MAX_PROFILE_BYTES: u64 = 1024 * 1024;
const MAX_SUGGESTED_NAME_LEN: usize = 120;
const MAX_SUGGESTED_ROUTES: usize = 4096;
const MAX_SUGGESTED_DOMAINS: usize = 128;
const MAX_EXTERNAL_FILES: usize = 64;
const MAX_SECRET_FIELDS: usize = 64;
const MAX_WARNINGS: usize = 64;
const MAX_WARNING_LEN: usize = 1024;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut out = stdout.lock();
    let mut err = stderr.lock();
    run_cli(&args, &mut out, &mut err)
}

fn run_cli<WOut: Write, WErr: Write>(
    args: &[OsString],
    stdout: &mut WOut,
    stderr: &mut WErr,
) -> ExitCode {
    let path = match parse_args(args) {
        Some(p) => p,
        None => {
            let _ = writeln!(stderr, "usage: protunel-ovpn-parse --parse <file>");
            return ExitCode::from(2);
        }
    };

    let result = parse_profile_file(path);
    let exit_code = if result.is_ok() {
        ExitCode::from(0)
    } else {
        ExitCode::from(1)
    };

    if serde_json::to_writer(&mut *stdout, &result).is_err()
        || stdout.write_all(b"\n").is_err()
        || stdout.flush().is_err()
    {
        let _ = writeln!(stderr, "failed to write parse output to stdout");
        return ExitCode::from(1);
    }

    exit_code
}

fn parse_args(args: &[OsString]) -> Option<&Path> {
    if args.len() != 3 {
        return None;
    }
    if args[1].to_str() != Some("--parse") {
        return None;
    }
    if args[2].is_empty() {
        return None;
    }
    Some(Path::new(&args[2]))
}

fn parse_profile_file(path: &Path) -> ParseResult {
    let text = match read_profile_text(path) {
        Ok(t) => t,
        Err(detail) => return ParseResult::Failure(ParseFailure { error: detail }),
    };

    parse_profile_text(path, &text)
}

fn read_profile_text(path: &Path) -> Result<String, ParseErrorDetail> {
    let file = File::open(path).map_err(|err| ParseErrorDetail {
        code: ParseErrorCode::FileUnreadable,
        message: format!("failed to open profile file: {}", err.kind()),
        line: None,
    })?;

    if let Ok(meta) = file.metadata() {
        if meta.len() > MAX_PROFILE_BYTES {
            return Err(ParseErrorDetail {
                code: ParseErrorCode::FileUnreadable,
                message: format!(
                    "profile file exceeds maximum allowed size of {MAX_PROFILE_BYTES} bytes"
                ),
                line: None,
            });
        }
    }

    let mut buf = Vec::new();
    file.take(MAX_PROFILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|err| ParseErrorDetail {
            code: ParseErrorCode::FileUnreadable,
            message: format!("failed to read profile file: {}", err.kind()),
            line: None,
        })?;

    if (buf.len() as u64) > MAX_PROFILE_BYTES {
        return Err(ParseErrorDetail {
            code: ParseErrorCode::FileUnreadable,
            message: format!(
                "profile file exceeds maximum allowed size of {MAX_PROFILE_BYTES} bytes"
            ),
            line: None,
        });
    }

    String::from_utf8(buf).map_err(|_| ParseErrorDetail {
        code: ParseErrorCode::FileUnreadable,
        message: "profile file is not valid UTF-8".to_string(),
        line: None,
    })
}

fn parse_profile_text(path: &Path, text: &str) -> ParseResult {
    let profile = match parse(text) {
        Ok(p) => p,
        Err(err) => {
            return ParseResult::Failure(ParseFailure {
                error: ParseErrorDetail {
                    code: ParseErrorCode::InvalidProfile,
                    message: err.to_string(),
                    line: parse_error_line(&err),
                },
            });
        }
    };

    let scanned = scan_directives(text);

    if let Some(first_unsupported) = profile.unsupported.first() {
        let line = find_unsupported_line(&scanned, first_unsupported);
        return ParseResult::Failure(ParseFailure {
            error: ParseErrorDetail {
                code: ParseErrorCode::UnsupportedDirective,
                message: first_unsupported.clone(),
                line,
            },
        });
    }

    if profile.remotes.is_empty() {
        return ParseResult::Failure(ParseFailure {
            error: ParseErrorDetail {
                code: ParseErrorCode::InvalidProfile,
                message: "profile does not specify any 'remote' server".to_string(),
                line: None,
            },
        });
    }

    let (public_profile, secrets) = match split_secrets(text) {
        Ok(pair) => pair,
        Err(err) => {
            return ParseResult::Failure(ParseFailure {
                error: ParseErrorDetail {
                    code: ParseErrorCode::InvalidProfile,
                    message: err.to_string(),
                    line: parse_error_line(&err),
                },
            });
        }
    };

    let suggested_name = derive_suggested_name(path, &profile);
    let config = build_config(&profile, public_profile);
    let external_files = build_external_files(&profile, &scanned);
    let secret_fields = build_secret_fields(&profile, &secrets, &external_files);
    let (suggested_routes, suggested_excluded_routes, omitted_defaults) = build_routes(&profile);
    let suggested_domains = build_domains(&profile);
    let warnings = build_warnings(&profile, &scanned, &omitted_defaults);

    ParseResult::Success(ParseSuccess {
        suggested_name,
        config,
        secrets,
        secret_fields,
        suggested_routes,
        suggested_excluded_routes,
        suggested_domains,
        external_files,
        warnings,
    })
}

fn parse_error_line(err: &ParseError) -> Option<usize> {
    match err {
        ParseError::UnterminatedQuote { line }
        | ParseError::TrailingBackslash { line }
        | ParseError::UnexpectedClosingTag { line, .. }
        | ParseError::EmptyDirective { line }
        | ParseError::MissingArgument { line, .. }
        | ParseError::InvalidDirectiveValue { line, .. } => Some(*line),
        ParseError::UnclosedInlineBlock { start_line, .. } => Some(*start_line),
    }
}

struct ScannedDirective {
    line: usize,
    name: String,
}

fn scan_directives(text: &str) -> Vec<ScannedDirective> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut out = Vec::new();
    let mut active_block: Option<String> = None;

    for (idx, raw_line) in text.split('\n').enumerate() {
        let line_no = idx + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();

        if let Some(ref open_tag) = active_block {
            if let Some(close_tag) = parse_close_tag(trimmed) {
                if close_tag == open_tag {
                    active_block = None;
                }
            }
            continue;
        }

        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }

        if let Some(open_tag) = parse_open_tag(trimmed) {
            if open_tag == "connection" {
                out.push(ScannedDirective {
                    line: line_no,
                    name: "<connection>".to_string(),
                });
            }
            active_block = Some(open_tag.to_string());
            continue;
        }

        if let Some(token) = first_directive_token(trimmed) {
            out.push(ScannedDirective {
                line: line_no,
                name: token,
            });
        }
    }

    out
}

fn is_valid_tag_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn parse_open_tag(trimmed: &str) -> Option<&str> {
    let inner = trimmed.strip_prefix('<')?.strip_suffix('>')?;
    if !inner.starts_with('/') && is_valid_tag_name(inner) {
        Some(inner)
    } else {
        None
    }
}

fn parse_close_tag(trimmed: &str) -> Option<&str> {
    let inner = trimmed.strip_prefix("</")?.strip_suffix('>')?;
    if is_valid_tag_name(inner) {
        Some(inner)
    } else {
        None
    }
}

fn first_directive_token(trimmed: &str) -> Option<String> {
    let first = trimmed.split_ascii_whitespace().next()?;
    if first.starts_with('#') || first.starts_with(';') {
        return None;
    }
    let unquoted = first.trim_matches('"').trim_matches('\'');
    let stripped = if first.starts_with('"') || first.starts_with('\'') {
        unquoted
    } else {
        unquoted.strip_prefix("--").unwrap_or(unquoted)
    };
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

fn find_unsupported_line(scanned: &[ScannedDirective], message: &str) -> Option<usize> {
    let prefix = message.split(':').next()?.trim();
    let directive_name = prefix.split_ascii_whitespace().next()?;
    scanned
        .iter()
        .find(|d| d.name == directive_name)
        .map(|d| d.line)
}

fn derive_suggested_name(path: &Path, profile: &Profile) -> Option<String> {
    let raw = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| profile.remotes.first().map(|r| r.host.as_str()))?;

    let truncated = truncate_chars(raw, MAX_SUGGESTED_NAME_LEN);
    if truncated.is_empty() {
        None
    } else {
        Some(truncated)
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn build_config(profile: &Profile, public_profile: String) -> JsonObject {
    let mut config = JsonObject::new();
    config.insert("publicProfile".to_string(), Value::String(public_profile));

    let remotes: Vec<Value> = profile
        .remotes
        .iter()
        .map(|r| {
            let proto = match r.proto {
                Proto::Udp => "udp",
                Proto::Tcp => "tcp",
            };
            json!({
                "host": r.host,
                "port": r.port,
                "proto": proto,
            })
        })
        .collect();
    config.insert("remotes".to_string(), Value::Array(remotes));

    if profile.remote_random {
        config.insert("remoteRandom".to_string(), Value::Bool(true));
    }
    if let Some(ref cipher) = profile.cipher {
        config.insert("cipher".to_string(), Value::String(cipher.clone()));
    }
    if !profile.data_ciphers.is_empty() {
        config.insert(
            "dataCiphers".to_string(),
            Value::Array(
                profile
                    .data_ciphers
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
    }
    if let Some(ref fallback) = profile.data_ciphers_fallback {
        config.insert(
            "dataCiphersFallback".to_string(),
            Value::String(fallback.clone()),
        );
    }
    if let Some(ref auth) = profile.auth {
        config.insert("auth".to_string(), Value::String(auth.clone()));
    }
    if let Some(dir) = profile.key_direction {
        config.insert("keyDirection".to_string(), json!(dir));
    }
    if let Some(rct) = profile.remote_cert_tls {
        let value = match rct {
            RemoteCertTls::Server => "server",
            RemoteCertTls::Client => "client",
        };
        config.insert(
            "remoteCertTls".to_string(),
            Value::String(value.to_string()),
        );
    }
    if let Some(ref verify) = profile.verify_x509_name {
        let mut obj = JsonObject::new();
        obj.insert("name".to_string(), Value::String(verify.name.clone()));
        if let Some(ref mode) = verify.match_type {
            obj.insert("mode".to_string(), Value::String(mode.clone()));
        }
        config.insert("verifyX509Name".to_string(), Value::Object(obj));
    }
    if profile.auth_user_pass {
        config.insert("authUserPass".to_string(), Value::Bool(true));
    }
    if profile.route_nopull {
        config.insert("routeNopull".to_string(), Value::Bool(true));
    }
    if let Some(ref compress) = profile.compress {
        config.insert("compress".to_string(), Value::String(compress.clone()));
    }
    if let Some(ref comp_lzo) = profile.comp_lzo {
        config.insert("compLzo".to_string(), Value::String(comp_lzo.clone()));
    }
    if !profile.dhcp_options.dns.is_empty() {
        config.insert(
            "dnsServers".to_string(),
            Value::Array(
                profile
                    .dhcp_options
                    .dns
                    .iter()
                    .map(|ip| Value::String(ip.to_string()))
                    .collect(),
            ),
        );
    }

    config
}

fn build_external_files(
    profile: &Profile,
    scanned: &[ScannedDirective],
) -> Vec<ExternalFileRef> {
    let mut line_cursors: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for item in scanned {
        line_cursors
            .entry(item.name.as_str())
            .or_default()
            .push(item.line);
    }
    let mut consumed: BTreeMap<&str, usize> = BTreeMap::new();

    let mut out = Vec::new();
    for ext in &profile.external_files {
        if out.len() >= MAX_EXTERNAL_FILES {
            break;
        }
        let directive = ext.directive.as_str();
        let line = line_cursors.get(directive).and_then(|lines| {
            let idx = consumed.entry(directive).or_insert(0);
            let found = lines.get(*idx).copied();
            if found.is_some() {
                *idx += 1;
            }
            found
        });

        let (field, encoding, required) = external_file_mapping(directive);
        out.push(ExternalFileRef {
            directive: ext.directive.clone(),
            path: ext.path.clone(),
            target: FieldTarget::Secrets,
            field: field.to_string(),
            encoding,
            required,
            line,
        });
    }

    out
}

fn external_file_mapping(directive: &str) -> (&str, ExternalFileEncoding, bool) {
    match directive {
        "ca" => ("ca", ExternalFileEncoding::Utf8, true),
        "cert" => ("cert", ExternalFileEncoding::Utf8, true),
        "key" => ("key", ExternalFileEncoding::Utf8, true),
        "tls-auth" => ("tls-auth", ExternalFileEncoding::Utf8, true),
        "tls-crypt" => ("tls-crypt", ExternalFileEncoding::Utf8, true),
        "tls-crypt-v2" => ("tls-crypt-v2", ExternalFileEncoding::Utf8, true),
        "pkcs12" => ("pkcs12", ExternalFileEncoding::Base64, true),
        "secret" => ("secret", ExternalFileEncoding::Utf8, true),
        "auth-user-pass" => ("auth-user-pass", ExternalFileEncoding::Utf8, false),
        "http-proxy-user-pass" => ("http-proxy-user", ExternalFileEncoding::Utf8, false),
        "extra-certs" => ("extra-certs", ExternalFileEncoding::Utf8, false),
        "crl-verify" => ("crl-verify", ExternalFileEncoding::Utf8, false),
        "dh" => ("dh", ExternalFileEncoding::Utf8, false),
        other => (other, ExternalFileEncoding::Utf8, false),
    }
}

fn build_secret_fields(
    profile: &Profile,
    secrets: &BTreeMap<String, String>,
    external_files: &[ExternalFileRef],
) -> Vec<SecretFieldDescriptor> {
    let mut fields = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_field = |desc: SecretFieldDescriptor| {
        if fields.len() < MAX_SECRET_FIELDS && seen.insert(desc.name.clone()) {
            fields.push(desc);
        }
    };

    for (key, value) in secrets {
        let (kind, label) = secret_field_metadata(key);
        push_field(SecretFieldDescriptor {
            name: key.clone(),
            kind,
            label: label.to_string(),
            required: true,
            present: true,
        });

        if key == "key" && is_encrypted_pem(value) {
            push_field(SecretFieldDescriptor {
                name: "keyPassphrase".to_string(),
                kind: SecretFieldKind::Password,
                label: "Private Key Passphrase".to_string(),
                required: true,
                present: false,
            });
        }
    }

    for ext in external_files {
        if ext.target == FieldTarget::Secrets {
            let (kind, label) = secret_field_metadata(&ext.field);
            push_field(SecretFieldDescriptor {
                name: ext.field.clone(),
                kind,
                label: label.to_string(),
                required: ext.required,
                present: secrets.contains_key(&ext.field),
            });
        }
    }

    let has_auth_file = external_files.iter().any(|e| e.field == "auth-user-pass");
    if profile.auth_user_pass && !secrets.contains_key("auth-user-pass") && !has_auth_file {
        push_field(SecretFieldDescriptor {
            name: "password".to_string(),
            kind: SecretFieldKind::Password,
            label: "Account Password".to_string(),
            required: false,
            present: false,
        });
    }

    fields
}

fn secret_field_metadata(name: &str) -> (SecretFieldKind, &'static str) {
    match name {
        "ca" => (SecretFieldKind::Pem, "CA Certificate"),
        "cert" => (SecretFieldKind::Pem, "Client Certificate"),
        "key" => (SecretFieldKind::Pem, "Client Private Key"),
        "tls-auth" => (SecretFieldKind::Pem, "TLS-Auth Static Key"),
        "tls-crypt" => (SecretFieldKind::Pem, "TLS-Crypt Static Key"),
        "tls-crypt-v2" => (SecretFieldKind::Pem, "TLS-Crypt-v2 Key"),
        "pkcs12" => (SecretFieldKind::Base64, "PKCS#12 Bundle"),
        "secret" => (SecretFieldKind::Pem, "Static Pre-Shared Key"),
        "auth-user-pass" => (SecretFieldKind::Text, "Account Credentials"),
        "http-proxy-user" => (SecretFieldKind::Text, "HTTP Proxy Credentials"),
        "extra-certs" => (SecretFieldKind::Pem, "Extra Certificates"),
        "crl-verify" => (SecretFieldKind::Pem, "Certificate Revocation List"),
        "dh" => (SecretFieldKind::Pem, "Diffie-Hellman Parameters"),
        _ => (SecretFieldKind::Text, "Secret Value"),
    }
}

fn is_encrypted_pem(pem: &str) -> bool {
    pem.contains("BEGIN ENCRYPTED PRIVATE KEY") || pem.contains("Proc-Type: 4,ENCRYPTED")
}

fn build_routes(profile: &Profile) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    let mut omitted_defaults = Vec::new();
    let mut seen_inc: HashSet<String> = HashSet::new();
    let mut seen_exc: HashSet<String> = HashSet::new();

    for route in &profile.routes {
        let (cidr, is_default) = match route.network {
            RouteNetwork::V4(net) => (net.to_string(), net.prefix_len() == 0),
            RouteNetwork::V6(net) => (net.to_string(), net.prefix_len() == 0),
        };

        if matches!(route.gateway, Some(RouteGateway::NetGateway)) {
            if excluded.len() < MAX_SUGGESTED_ROUTES && seen_exc.insert(cidr.clone()) {
                excluded.push(cidr);
            }
        } else if is_default {
            if !omitted_defaults.contains(&cidr) {
                omitted_defaults.push(cidr);
            }
        } else if included.len() < MAX_SUGGESTED_ROUTES && seen_inc.insert(cidr.clone()) {
            included.push(cidr);
        }
    }

    (included, excluded, omitted_defaults)
}

fn build_domains(profile: &Profile) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let raw_domains = profile
        .dhcp_options
        .domain
        .iter()
        .chain(profile.dhcp_options.domain_search.iter());

    for raw in raw_domains {
        if out.len() >= MAX_SUGGESTED_DOMAINS {
            break;
        }
        let cleaned = normalize_domain(raw);
        if is_valid_dns_domain(cleaned) {
            let key = cleaned.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(cleaned.to_string());
            }
        }
    }

    out
}

fn normalize_domain(raw: &str) -> &str {
    let s = raw.trim();
    let s = s.strip_prefix("*.").unwrap_or(s);
    let s = s.trim_start_matches('.');
    s.trim_end_matches('.')
}

fn is_valid_dns_domain(domain: &str) -> bool {
    if domain.is_empty() || domain.len() > 253 || !domain.is_ascii() {
        return false;
    }
    domain.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

fn build_warnings(
    profile: &Profile,
    scanned: &[ScannedDirective],
    omitted_defaults: &[String],
) -> Option<Vec<String>> {
    let mut warnings = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_warning = |msg: String| {
        let msg = truncate_chars(&msg, MAX_WARNING_LEN);
        if warnings.len() < MAX_WARNINGS && seen.insert(msg.clone()) {
            warnings.push(msg);
        }
    };

    for item in scanned {
        match item.name.as_str() {
            "redirect-gateway" | "redirect-private" => {
                push_warning(format!(
                    "Directive '{}' does not alter host OS routes in userspace mode; configure routing rules in protunel instead",
                    item.name
                ));
            }
            "block-outside-dns" | "register-dns" => {
                push_warning(format!(
                    "Ignored host OS DNS/firewall directive in userspace mode: {}",
                    item.name
                ));
            }
            "persist-tun" | "persist-key" | "verb" | "mute" | "status" | "log" | "log-append"
            | "user" | "group" | "chroot" | "daemon" | "mlock" | "nice" | "windows-driver"
            | "ip-win32" | "dev-node" | "route-method" | "route-delay" => {
                push_warning(format!("Ignored host-only directive: {}", item.name));
            }
            _ => {}
        }
    }

    if let Some(ref compress) = profile.compress {
        if !matches!(compress.as_str(), "" | "no" | "stub" | "stub-v2") {
            push_warning(format!(
                "Compression option 'compress {}' may be disabled or unsupported by OpenVPN 3",
                compress
            ));
        }
    }
    if let Some(ref comp_lzo) = profile.comp_lzo {
        if comp_lzo != "no" {
            push_warning(format!(
                "Legacy compression option 'comp-lzo {}' may be disabled or unsupported by OpenVPN 3",
                comp_lzo
            ));
        }
    }

    for cidr in omitted_defaults {
        push_warning(format!(
            "Default route '{}' omitted from suggestedRoutes; configure routing rules in protunel if desired",
            cidr
        ));
    }

    for unknown in &profile.unknown_directives {
        push_warning(format!("Unknown or ignored directive: {}", unknown));
    }

    if warnings.is_empty() {
        None
    } else {
        Some(warnings)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempFile {
        path: PathBuf,
    }

    impl TempFile {
        fn write_bytes(name: &str, bytes: &[u8]) -> Self {
            let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "protunel-ovpn-parse-test-{}-{}",
                std::process::id(),
                id
            ));
            fs::create_dir_all(&dir).expect("create temp test dir");
            let path = dir.join(name);
            fs::write(&path, bytes).expect("write temp test file");
            Self { path }
        }

        fn write_str(name: &str, content: &str) -> Self {
            Self::write_bytes(name, content.as_bytes())
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
            if let Some(parent) = self.path.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }

    const FAKE_CA: &str = "\
-----BEGIN CERTIFICATE-----
MIIBFAKECA000000000000000000000000000000000000000000000000000001
-----END CERTIFICATE-----";

    const FAKE_CERT: &str = "\
-----BEGIN CERTIFICATE-----
MIIBFAKECERT0000000000000000000000000000000000000000000000000002
-----END CERTIFICATE-----";

    const FAKE_KEY: &str = "\
-----BEGIN PRIVATE KEY-----
MIIEFAKEKEY00000000000000000000000000000000000000000000000000003
-----END PRIVATE KEY-----";

    const FAKE_TLS_CRYPT: &str = "\
-----BEGIN OpenVPN Static key V1-----
00112233445566778899aabbccddeeff
ffeeddccbbaa99887766554433221100
-----END OpenVPN Static key V1-----";

    fn run_parse_cli(file_path: &Path) -> (ExitCode, String, String) {
        let args = vec![
            OsString::from("protunel-ovpn-parse"),
            OsString::from("--parse"),
            file_path.as_os_str().to_os_string(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run_cli(&args, &mut stdout, &mut stderr);
        (
            code,
            String::from_utf8(stdout).expect("stdout must be UTF-8"),
            String::from_utf8(stderr).expect("stderr must be UTF-8"),
        )
    }

    #[test]
    fn parses_valid_profile_and_moves_secrets_out_of_config() {
        let profile_text = format!(
            "\
client
dev tun
proto tcp
remote 203.0.113.10 1195
nobind
persist-tun
verb 3
redirect-gateway def1
remote-cert-tls server
cipher AES-256-GCM
auth SHA512
verify-x509-name vpn.example.invalid name
route-nopull
route 10.20.1.0 255.255.255.0
route 10.20.2.0 255.255.255.0
dhcp-option DNS 10.20.0.53
dhcp-option DOMAIN .corp.internal.
dhcp-option DOMAIN-SEARCH *.eng.corp.internal
<ca>
{FAKE_CA}
</ca>
<cert>
{FAKE_CERT}
</cert>
<key>
{FAKE_KEY}
</key>
<tls-crypt>
{FAKE_TLS_CRYPT}
</tls-crypt>
<auth-user-pass>
alice
fake-password-only
</auth-user-pass>
"
        );

        let temp = TempFile::write_str("corp-eu-west.ovpn", &profile_text);
        let (code, stdout, stderr) = run_parse_cli(&temp.path);

        assert_eq!(code, ExitCode::from(0));
        assert!(stderr.is_empty(), "stderr should be empty, got: {stderr}");
        assert_eq!(stdout.lines().count(), 1, "must emit exactly one JSON line");

        let parsed: ParseResult =
            serde_json::from_str(&stdout).expect("stdout must deserialize as ParseResult");
        let ParseResult::Success(success) = parsed else {
            panic!("expected ParseResult::Success, got {parsed:?}");
        };

        assert_eq!(success.suggested_name.as_deref(), Some("corp-eu-west"));
        assert_eq!(
            success.suggested_routes,
            vec!["10.20.1.0/24", "10.20.2.0/24"]
        );
        assert!(success.suggested_excluded_routes.is_empty());
        assert_eq!(
            success.suggested_domains,
            vec!["corp.internal", "eng.corp.internal"]
        );
        assert!(success.external_files.is_empty());

        // Secrets must be moved out of config into `secrets`.
        assert_eq!(success.secrets.get("key").map(String::as_str), Some(FAKE_KEY));
        assert_eq!(
            success.secrets.get("tls-crypt").map(String::as_str),
            Some(FAKE_TLS_CRYPT)
        );
        assert_eq!(
            success.secrets.get("auth-user-pass").map(String::as_str),
            Some("alice\nfake-password-only")
        );

        let config_json = serde_json::to_string(&success.config).unwrap();
        assert!(!config_json.contains("MIIEFAKEKEY"));
        assert!(!config_json.contains("0011223344556677"));
        assert!(!config_json.contains("fake-password-only"));
        assert!(!config_json.contains("<key>"));
        assert!(!config_json.contains("<tls-crypt>"));
        assert!(!config_json.contains("<auth-user-pass>"));

        let public_profile = success
            .config
            .get("publicProfile")
            .and_then(Value::as_str)
            .expect("config.profile must be present");
        assert!(public_profile.contains("MIIBFAKECA"));
        assert!(public_profile.contains("MIIBFAKECERT"));

        assert_eq!(
            success.config.get("cipher").and_then(Value::as_str),
            Some("AES-256-GCM")
        );
        assert_eq!(
            success.config.get("auth").and_then(Value::as_str),
            Some("SHA512")
        );
        assert_eq!(
            success.config.get("authUserPass").and_then(Value::as_bool),
            Some(true)
        );

        let warnings = success.warnings.expect("expected warnings");
        assert!(warnings.iter().any(|w| w.contains("redirect-gateway")));
        assert!(warnings.iter().any(|w| w.contains("persist-tun")));
        assert!(warnings.iter().any(|w| w.contains("verb")));
    }

    #[test]
    fn maps_included_excluded_ipv6_and_omits_default_routes() {
        let profile_text = "\
client
dev tun
remote 198.51.100.20 1194 udp
route 10.20.1.0 255.255.255.0
route 10.20.99.0 255.255.255.0 net_gateway
route 0.0.0.0 0.0.0.0
route-ipv6 2001:db8:abcd::/48 vpn_gateway
route-ipv6 2001:db8:dead::/48 net_gateway
route-ipv6 ::/0
";
        let temp = TempFile::write_str("routes.ovpn", profile_text);
        let (code, stdout, _stderr) = run_parse_cli(&temp.path);

        assert_eq!(code, ExitCode::from(0));
        let ParseResult::Success(success) = serde_json::from_str(&stdout).unwrap() else {
            panic!("expected success");
        };

        assert_eq!(
            success.suggested_routes,
            vec!["10.20.1.0/24", "2001:db8:abcd::/48"]
        );
        assert_eq!(
            success.suggested_excluded_routes,
            vec!["10.20.99.0/24", "2001:db8:dead::/48"]
        );
        let warnings = success.warnings.expect("default route warnings expected");
        assert!(warnings.iter().any(|w| w.contains("0.0.0.0/0")));
        assert!(warnings.iter().any(|w| w.contains("::/0")));
    }

    #[test]
    fn lists_external_files_without_opening_them() {
        let profile_text = "\
client
dev tun
remote 203.0.113.50 1194 udp
ca /nonexistent/protunel-canary/ca.crt
tls-crypt ../../etc/shadow
pkcs12 /nonexistent/protunel-canary/bundle.p12
auth-user-pass /nonexistent/protunel-canary/creds.txt
";
        let temp = TempFile::write_str("external-refs.ovpn", profile_text);
        let (code, stdout, stderr) = run_parse_cli(&temp.path);

        assert_eq!(code, ExitCode::from(0));
        assert!(stderr.is_empty());

        let ParseResult::Success(success) = serde_json::from_str(&stdout).unwrap() else {
            panic!("expected success");
        };

        assert_eq!(
            success.external_files,
            vec![
                ExternalFileRef {
                    directive: "ca".to_string(),
                    path: "/nonexistent/protunel-canary/ca.crt".to_string(),
                    target: FieldTarget::Secrets,
                    field: "ca".to_string(),
                    encoding: ExternalFileEncoding::Utf8,
                    required: true,
                    line: Some(4),
                },
                ExternalFileRef {
                    directive: "tls-crypt".to_string(),
                    path: "../../etc/shadow".to_string(),
                    target: FieldTarget::Secrets,
                    field: "tls-crypt".to_string(),
                    encoding: ExternalFileEncoding::Utf8,
                    required: true,
                    line: Some(5),
                },
                ExternalFileRef {
                    directive: "pkcs12".to_string(),
                    path: "/nonexistent/protunel-canary/bundle.p12".to_string(),
                    target: FieldTarget::Secrets,
                    field: "pkcs12".to_string(),
                    encoding: ExternalFileEncoding::Base64,
                    required: true,
                    line: Some(6),
                },
                ExternalFileRef {
                    directive: "auth-user-pass".to_string(),
                    path: "/nonexistent/protunel-canary/creds.txt".to_string(),
                    target: FieldTarget::Secrets,
                    field: "auth-user-pass".to_string(),
                    encoding: ExternalFileEncoding::Utf8,
                    required: false,
                    line: Some(7),
                },
            ]
        );
        assert!(success.secrets.is_empty());
        assert!(success
            .secret_fields
            .iter()
            .any(|f| f.name == "pkcs12" && f.kind == SecretFieldKind::Base64 && !f.present));
    }

    #[test]
    fn rejects_malformed_profile_and_missing_remote_as_invalid_profile() {
        let unclosed = "\
client
remote 203.0.113.10 1194
<tls-crypt>
0011223344556677
";
        let temp1 = TempFile::write_str("malformed.ovpn", unclosed);
        let (code, stdout, stderr) = run_parse_cli(&temp1.path);

        assert_eq!(code, ExitCode::from(1));
        assert!(stderr.is_empty());
        let ParseResult::Failure(fail) = serde_json::from_str(&stdout).unwrap() else {
            panic!("expected failure");
        };
        assert_eq!(fail.error.code, ParseErrorCode::InvalidProfile);
        assert_eq!(fail.error.line, Some(3));

        let no_remote = "client\ndev tun\n";
        let temp2 = TempFile::write_str("no-remote.ovpn", no_remote);
        let (code2, stdout2, _stderr2) = run_parse_cli(&temp2.path);

        assert_eq!(code2, ExitCode::from(1));
        let ParseResult::Failure(fail2) = serde_json::from_str(&stdout2).unwrap() else {
            panic!("expected failure");
        };
        assert_eq!(fail2.error.code, ParseErrorCode::InvalidProfile);
        assert_eq!(fail2.error.line, None);
    }

    #[test]
    fn rejects_unsupported_directives() {
        let tap_profile = "\
client
dev tap
remote 203.0.113.10 1194
";
        let temp1 = TempFile::write_str("tap.ovpn", tap_profile);
        let (code1, stdout1, _) = run_parse_cli(&temp1.path);
        assert_eq!(code1, ExitCode::from(1));
        let ParseResult::Failure(fail1) = serde_json::from_str(&stdout1).unwrap() else {
            panic!("expected failure");
        };
        assert_eq!(fail1.error.code, ParseErrorCode::UnsupportedDirective);
        assert_eq!(fail1.error.line, Some(2));

        let hook_profile = "\
client
dev tun
remote 203.0.113.10 1194
up /bin/sh
";
        let temp2 = TempFile::write_str("hook.ovpn", hook_profile);
        let (code2, stdout2, _) = run_parse_cli(&temp2.path);
        assert_eq!(code2, ExitCode::from(1));
        let ParseResult::Failure(fail2) = serde_json::from_str(&stdout2).unwrap() else {
            panic!("expected failure");
        };
        assert_eq!(fail2.error.code, ParseErrorCode::UnsupportedDirective);
        assert_eq!(fail2.error.line, Some(4));
    }

    #[test]
    fn rejects_bad_usage_with_exit_code_2() {
        let cases: Vec<Vec<OsString>> = vec![
            vec![OsString::from("protunel-ovpn-parse")],
            vec![
                OsString::from("protunel-ovpn-parse"),
                OsString::from("--parse"),
            ],
            vec![
                OsString::from("protunel-ovpn-parse"),
                OsString::from("--unknown"),
                OsString::from("profile.ovpn"),
            ],
            vec![
                OsString::from("protunel-ovpn-parse"),
                OsString::from("--parse"),
                OsString::from("a.ovpn"),
                OsString::from("b.ovpn"),
            ],
        ];

        for args in cases {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let code = run_cli(&args, &mut stdout, &mut stderr);
            assert_eq!(code, ExitCode::from(2));
            assert!(stdout.is_empty());
            assert!(String::from_utf8(stderr).unwrap().contains("usage:"));
        }
    }

    #[test]
    fn rejects_oversize_missing_and_non_utf8_files_as_file_unreadable() {
        let oversize = vec![b'a'; (MAX_PROFILE_BYTES as usize) + 1];
        let temp_big = TempFile::write_bytes("oversize.ovpn", &oversize);
        let (code_big, stdout_big, stderr_big) = run_parse_cli(&temp_big.path);
        assert_eq!(code_big, ExitCode::from(1));
        assert!(stderr_big.is_empty());
        let ParseResult::Failure(fail_big) = serde_json::from_str(&stdout_big).unwrap() else {
            panic!("expected failure");
        };
        assert_eq!(fail_big.error.code, ParseErrorCode::FileUnreadable);

        let missing = Path::new("/nonexistent/protunel-ovpn-parse/missing.ovpn");
        let (code_missing, stdout_missing, _) = run_parse_cli(missing);
        assert_eq!(code_missing, ExitCode::from(1));
        let ParseResult::Failure(fail_missing) = serde_json::from_str(&stdout_missing).unwrap()
        else {
            panic!("expected failure");
        };
        assert_eq!(fail_missing.error.code, ParseErrorCode::FileUnreadable);

        let temp_bin = TempFile::write_bytes("invalid-utf8.ovpn", &[0xff, 0xfe, 0x00, 0x80]);
        let (code_bin, stdout_bin, _) = run_parse_cli(&temp_bin.path);
        assert_eq!(code_bin, ExitCode::from(1));
        let ParseResult::Failure(fail_bin) = serde_json::from_str(&stdout_bin).unwrap() else {
            panic!("expected failure");
        };
        assert_eq!(fail_bin.error.code, ParseErrorCode::FileUnreadable);
    }
}
