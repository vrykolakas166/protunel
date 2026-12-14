//! Serde data structures for all protocol v1 control messages, `--parse` output,
//! and `plugin.json` manifests.
//!
//! Field names and optionality match `docs/vpn-plugin-protocol.md` and
//! `docs/schemas/plugin-{messages,manifest}.schema.json`. Per Section 4.1 of the
//! protocol specification, runtime deserialization ignores unknown object fields
//! while rejecting unknown message `"type"` discriminators.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Type alias for arbitrary JSON configuration objects (`"type": "object"`).
pub type JsonObject = serde_json::Map<String, serde_json::Value>;

// ---------------------------------------------------------------------------
// Host -> Plugin (`stdin`) messages
// ---------------------------------------------------------------------------

/// Control messages sent from `protunel` (host) to the plugin over `stdin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostToPlugin {
    /// Initiates protocol version negotiation (`"type": "hello"`).
    Hello(HostHelloMessage),
    /// Supplies configuration, secrets, and optional RAM session token (`"type": "start"`).
    Start(StartMessage),
    /// Delivers user-entered responses to a pending `prompt` (`"type": "answer"`).
    Answer(AnswerMessage),
    /// Delivers completion artifacts from a pending `auth_webview` (`"type": "auth_result"`).
    AuthResult(AuthResultMessage),
    /// Requests immediate graceful teardown and exit (`"type": "stop"`).
    Stop,
}

/// Payload of a host-to-plugin `hello` message (Section 4.3.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostHelloMessage {
    pub min_protocol: u32,
    pub max_protocol: u32,
    /// Capability tokens the host supports (Section 4.2). A feature is active only when
    /// both sides advertise it.
    #[serde(default)]
    pub features: Vec<String>,
}

/// Payload of a host-to-plugin `start` message (Section 4.3.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartMessage {
    pub config: JsonObject,
    pub secrets: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_token: Option<String>,
}

/// Payload of a host-to-plugin `answer` message (Section 4.3.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerMessage {
    pub id: String,
    pub values: BTreeMap<String, String>,
}

/// Payload of a host-to-plugin `auth_result` message (Section 4.3.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthResultMessage {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookies: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
}

impl From<HostHelloMessage> for HostToPlugin {
    fn from(msg: HostHelloMessage) -> Self {
        Self::Hello(msg)
    }
}

impl From<StartMessage> for HostToPlugin {
    fn from(msg: StartMessage) -> Self {
        Self::Start(msg)
    }
}

impl From<AnswerMessage> for HostToPlugin {
    fn from(msg: AnswerMessage) -> Self {
        Self::Answer(msg)
    }
}

impl From<AuthResultMessage> for HostToPlugin {
    fn from(msg: AuthResultMessage) -> Self {
        Self::AuthResult(msg)
    }
}

// ---------------------------------------------------------------------------
// Plugin -> Host (`stdout`) messages
// ---------------------------------------------------------------------------

/// Control messages emitted by the plugin to `protunel` (host) over `stdout`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginToHost {
    /// Completes version negotiation and reports plugin identity (`"type": "hello"`).
    Hello(PluginHelloMessage),
    /// Reports connection lifecycle transitions and optional failure details (`"type": "state"`).
    State(StateMessage),
    /// Requests interactive user input fields (`"type": "prompt"`).
    Prompt(PromptMessage),
    /// Requests interactive SSO/SAML/OIDC login in an isolated webview (`"type": "auth_webview"`).
    AuthWebview(AuthWebviewMessage),
    /// Delivers or rotates a RAM-only session resumption token (`"type": "session"`).
    Session(SessionMessage),
    /// Reports Layer-3 addresses, routes, DNS configuration, and tunnel MTU (`"type": "network"`).
    Network(NetworkMessage),
    /// Reports cumulative outer transport byte counters (`"type": "stats"`).
    Stats(StatsMessage),
    /// Emits a structured diagnostic log entry (`"type": "log"`).
    Log(LogMessage),
}

/// Payload of a plugin-to-host `hello` message (Section 4.4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginHelloMessage {
    pub protocol: u32,
    pub id: String,
    pub version: String,
    pub features: Vec<String>,
}

/// Connection lifecycle phases reported in [`StateMessage`] (Section 4.4.2 & Section 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Connecting,
    Connected,
    Reconnecting,
    Disconnected,
}

/// Payload of a plugin-to-host `state` message (Section 4.4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateMessage {
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<StateError>,
}

/// Structured failure metadata attached to `state` (`disconnected` or `reconnecting`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub interactive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_identity: Option<ServerIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerIdentity {
    pub kind: String,
    pub value: String,
    pub subject: String,
    pub reason: String,
}

/// Payload of a plugin-to-host `prompt` message (Section 4.4.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptMessage {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub fields: Vec<PromptField>,
}

/// UI control kind for a [`PromptField`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptFieldKind {
    Password,
    Otp,
    Text,
    Choice,
}

/// Single user-input field inside a [`PromptMessage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptField {
    pub name: String,
    pub kind: PromptFieldKind,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ChoiceOption>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
}

impl PromptField {
    /// Returns whether non-empty input is required (defaults to `true` per Section 4.4.3).
    pub fn is_required(&self) -> bool {
        self.required.unwrap_or(true)
    }
}

/// Selectable `{ value, label }` option shared by `prompt` `choice` fields and
/// `plugin.json` `select` `configFields`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChoiceOption {
    pub value: String,
    pub label: String,
}

/// Payload of a plugin-to-host `auth_webview` message (Section 4.4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthWebviewMessage {
    pub id: String,
    pub url: String,
    pub finish: WebviewFinish,
}

/// Completion predicate object for [`AuthWebviewMessage`] (at least one condition required;
/// multiple conditions combine via logical OR).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebviewFinish {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
}

impl WebviewFinish {
    /// Returns `true` if no completion condition is set.
    pub fn is_empty(&self) -> bool {
        self.url_prefix.is_none()
            && self.cookie.is_none()
            && self.header.is_none()
            && self.scheme.is_none()
    }
}

/// Payload of a plugin-to-host `session` message (Section 4.4.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMessage {
    pub token: String,
}

/// Payload of a plugin-to-host `network` message (Section 4.4.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkMessage {
    pub addresses: Vec<String>,
    pub routes: Vec<String>,
    pub excluded_routes: Vec<String>,
    pub dns_servers: Vec<String>,
    pub dns_domains: Vec<String>,
    pub mtu: u16,
}

/// Payload of a plugin-to-host `stats` message (Section 4.4.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsMessage {
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// Diagnostic log severity level in [`LogMessage`] (Section 4.4.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// Payload of a plugin-to-host `log` message (Section 4.4.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogMessage {
    pub level: LogLevel,
    pub message: String,
}

impl From<PluginHelloMessage> for PluginToHost {
    fn from(msg: PluginHelloMessage) -> Self {
        Self::Hello(msg)
    }
}

impl From<StateMessage> for PluginToHost {
    fn from(msg: StateMessage) -> Self {
        Self::State(msg)
    }
}

impl From<PromptMessage> for PluginToHost {
    fn from(msg: PromptMessage) -> Self {
        Self::Prompt(msg)
    }
}

impl From<AuthWebviewMessage> for PluginToHost {
    fn from(msg: AuthWebviewMessage) -> Self {
        Self::AuthWebview(msg)
    }
}

impl From<SessionMessage> for PluginToHost {
    fn from(msg: SessionMessage) -> Self {
        Self::Session(msg)
    }
}

impl From<NetworkMessage> for PluginToHost {
    fn from(msg: NetworkMessage) -> Self {
        Self::Network(msg)
    }
}

impl From<StatsMessage> for PluginToHost {
    fn from(msg: StatsMessage) -> Self {
        Self::Stats(msg)
    }
}

impl From<LogMessage> for PluginToHost {
    fn from(msg: LogMessage) -> Self {
        Self::Log(msg)
    }
}

// ---------------------------------------------------------------------------
// Offline profile import (`<plugin> --parse <file>`, Section 8)
// ---------------------------------------------------------------------------

/// JSON output emitted on `stdout` by `<plugin> --parse <file>` (Section 8.2),
/// discriminated by boolean `"ok": true` or `"ok": false`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseResult {
    Success(ParseSuccess),
    Failure(ParseFailure),
}

impl ParseResult {
    /// Returns `true` if `self` is [`ParseResult::Success`].
    pub const fn is_ok(&self) -> bool {
        matches!(self, Self::Success(_))
    }

    /// Returns `true` if `self` is [`ParseResult::Failure`].
    pub const fn is_err(&self) -> bool {
        matches!(self, Self::Failure(_))
    }
}

/// Successful `--parse` output (`"ok": true`, exit code `0`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParseSuccess {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_name: Option<String>,
    pub config: JsonObject,
    pub secrets: BTreeMap<String, String>,
    pub secret_fields: Vec<SecretFieldDescriptor>,
    pub suggested_routes: Vec<String>,
    pub suggested_excluded_routes: Vec<String>,
    pub suggested_domains: Vec<String>,
    pub external_files: Vec<ExternalFileRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Vec<String>>,
}

/// Secret value representation kind in [`SecretFieldDescriptor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretFieldKind {
    Password,
    Pem,
    Base64,
    Text,
}

/// Metadata describing a secret key used or required by an imported profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretFieldDescriptor {
    pub name: String,
    pub kind: SecretFieldKind,
    pub label: String,
    pub required: bool,
    pub present: bool,
}

/// Destination map (`config` or `secrets`) shared by [`ExternalFileRef`] and [`ManifestConfigField`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldTarget {
    Secrets,
    Config,
}

/// Encoding applied by `protunel` when reading a user-confirmed [`ExternalFileRef`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalFileEncoding {
    Utf8,
    Base64,
}

/// External file path referenced by a profile (never opened or resolved by the plugin).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalFileRef {
    pub directive: String,
    pub path: String,
    pub target: FieldTarget,
    pub field: String,
    pub encoding: ExternalFileEncoding,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

/// Failed `--parse` output (`"ok": false`, exit code `1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParseFailure {
    pub error: ParseErrorDetail,
}

/// Machine-readable error codes for `--parse` failures (Section 10.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseErrorCode {
    FileUnreadable,
    InvalidProfile,
    UnsupportedDirective,
}

/// Error object inside [`ParseFailure`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParseErrorDetail {
    pub code: ParseErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

impl Serialize for ParseResult {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct WireSuccess<'a> {
            ok: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            suggested_name: Option<&'a str>,
            config: &'a JsonObject,
            secrets: &'a BTreeMap<String, String>,
            secret_fields: &'a [SecretFieldDescriptor],
            suggested_routes: &'a [String],
            suggested_excluded_routes: &'a [String],
            suggested_domains: &'a [String],
            external_files: &'a [ExternalFileRef],
            #[serde(skip_serializing_if = "Option::is_none")]
            warnings: Option<&'a [String]>,
        }

        #[derive(Serialize)]
        struct WireFailure<'a> {
            ok: bool,
            error: &'a ParseErrorDetail,
        }

        match self {
            Self::Success(s) => WireSuccess {
                ok: true,
                suggested_name: s.suggested_name.as_deref(),
                config: &s.config,
                secrets: &s.secrets,
                secret_fields: &s.secret_fields,
                suggested_routes: &s.suggested_routes,
                suggested_excluded_routes: &s.suggested_excluded_routes,
                suggested_domains: &s.suggested_domains,
                external_files: &s.external_files,
                warnings: s.warnings.as_deref(),
            }
            .serialize(serializer),
            Self::Failure(f) => WireFailure {
                ok: false,
                error: &f.error,
            }
            .serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ParseResult {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let obj = value
            .as_object()
            .ok_or_else(|| serde::de::Error::custom("expected JSON object for ParseResult"))?;
        let ok = obj
            .get("ok")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| serde::de::Error::custom("missing or non-boolean field `ok`"))?;

        if ok {
            let success = ParseSuccess::deserialize(value).map_err(serde::de::Error::custom)?;
            Ok(Self::Success(success))
        } else {
            let failure = ParseFailure::deserialize(value).map_err(serde::de::Error::custom)?;
            Ok(Self::Failure(failure))
        }
    }
}

// ---------------------------------------------------------------------------
// `plugin.json` Manifest (Section 9)
// ---------------------------------------------------------------------------

/// `plugin.json` manifest structure (Section 9 & `docs/schemas/plugin-manifest.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub manifest_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub license: String,
    /// What the plugin provides (spec 9.1). Absent means `"vpn"`, the only
    /// kind today; a host skips plugins of a kind it does not know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    pub protocol: ProtocolRange,
    pub executables: ManifestExecutables,
    /// Executables run for `--parse` (Section 8). Falls back to `executables`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parser: Option<ManifestExecutables>,
    pub features: Vec<Feature>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<ImportSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_fields: Option<Vec<ManifestConfigField>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing: Option<ManifestSigning>,
}

impl Manifest {
    /// The plugin's kind, `"vpn"` when the manifest does not say.
    pub fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or(KIND_VPN)
    }
}

/// [`Manifest::kind`] of a VPN plugin.
pub const KIND_VPN: &str = "vpn";

/// Inclusive protocol version range `{ min, max }` (`min >= 1`, `max >= min`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolRange {
    pub min: u32,
    pub max: u32,
}

impl ProtocolRange {
    /// Creates an inclusive `[min, max]` protocol version range.
    pub const fn new(min: u32, max: u32) -> Self {
        Self { min, max }
    }

    /// Returns the protocol v1 range (`1..=1`).
    pub const fn v1() -> Self {
        Self {
            min: crate::PROTOCOL_VERSION,
            max: crate::PROTOCOL_VERSION,
        }
    }

    /// Returns `true` if `min >= 1` and `min <= max`.
    pub const fn is_valid(self) -> bool {
        self.min >= 1 && self.min <= self.max
    }

    /// Returns `true` if `version` lies within `[min, max]` (for a valid range).
    pub const fn contains(self, version: u32) -> bool {
        self.is_valid() && version >= self.min && version <= self.max
    }
}

/// Relative forward-slash executable paths per target `<os>-<arch>` platform in `plugin.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestExecutables {
    #[serde(
        rename = "linux-x86_64",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub linux_x86_64: Option<String>,
    #[serde(
        rename = "windows-x86_64",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub windows_x86_64: Option<String>,
    #[serde(
        rename = "linux-aarch64",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub linux_aarch64: Option<String>,
    #[serde(
        rename = "windows-aarch64",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub windows_aarch64: Option<String>,
}

impl ManifestExecutables {
    /// Returns `true` if no known platform executable is configured.
    pub fn is_empty(&self) -> bool {
        self.linux_x86_64.is_none()
            && self.windows_x86_64.is_none()
            && self.linux_aarch64.is_none()
            && self.windows_aarch64.is_none()
    }

    /// Looks up the relative executable path by `<os>-<arch>` key.
    pub fn get(&self, platform: &str) -> Option<&str> {
        match platform {
            "linux-x86_64" => self.linux_x86_64.as_deref(),
            "windows-x86_64" => self.windows_x86_64.as_deref(),
            "linux-aarch64" => self.linux_aarch64.as_deref(),
            "windows-aarch64" => self.windows_aarch64.as_deref(),
            _ => None,
        }
    }
}

/// Known protocol capability tokens in `plugin.json` `features`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Feature {
    Ipv6,
    SessionToken,
    WebviewAuth,
    Parse,
    /// A token from a newer protocol revision. Kept so an older host still
    /// reads the manifest or `hello`; it is never active.
    #[serde(other)]
    Unknown,
}

impl Feature {
    /// Returns the wire capability token string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ipv6 => "ipv6",
            Self::SessionToken => "session-token",
            Self::WebviewAuth => "webview-auth",
            Self::Parse => "parse",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for Feature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Profile file-picker metadata required in `plugin.json` when `"parse"` is in `features`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSpec {
    pub extensions: Vec<String>,
    pub label: String,
}

/// UI control kind for a declarative [`ManifestConfigField`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFieldKind {
    Text,
    Number,
    Boolean,
    Select,
    Password,
    Pem,
    /// A control from a newer host; an older host leaves the field out of
    /// its form.
    #[serde(other)]
    Unknown,
}

/// Scalar default value permitted on non-secret [`ManifestConfigField`] entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConfigFieldDefault {
    String(String),
    Number(serde_json::Number),
    Bool(bool),
}

/// Declarative connection-form field descriptor in `plugin.json` `configFields`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestConfigField {
    pub name: String,
    pub target: FieldTarget,
    pub kind: ConfigFieldKind,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<ConfigFieldDefault>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ChoiceOption>>,
    /// Whether an administrator's config export carries the field. Defaults
    /// to personal; secrets are always personal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<FieldScope>,
}

/// Who a [`ManifestConfigField`] belongs to (spec 9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldScope {
    Shared,
    Personal,
}

impl ManifestConfigField {
    /// Whether a config export may carry this field: only shared, non-secret ones.
    pub fn is_shared(&self) -> bool {
        self.scope == Some(FieldScope::Shared) && self.target == FieldTarget::Config
    }

    /// Returns whether the field is required (defaults to `false` per Section 9.1).
    pub fn is_required(&self) -> bool {
        self.required.unwrap_or(false)
    }
}

/// Cryptographic signing metadata for `.ptplugin` third-party packages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestSigning {
    pub minisign_public_key: String,
}

#[cfg(test)]
mod tests {
    #[test]
    fn manifest_from_a_newer_plugin_still_reads() {
        let json = r#"{
            "manifestVersion": 1, "id": "x", "name": "X", "version": "1.0.0",
            "description": "d", "author": "a", "license": "MIT",
            "protocol": {"min": 1, "max": 1},
            "executables": {"linux-x86_64": "bin/x"},
            "features": ["parse", "teleport"],
            "configFields": [{"name": "f", "target": "config", "kind": "slider", "label": "F"}],
            "somethingNew": {"a": 1}
        }"#;
        let m: Manifest = serde_json::from_str(json).expect("newer manifest parses");
        assert_eq!(m.kind(), KIND_VPN);
        assert_eq!(m.features, vec![Feature::Parse, Feature::Unknown]);
        assert_eq!(m.config_fields.unwrap()[0].kind, ConfigFieldKind::Unknown);
    }

    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::path::Path;

    use serde::de::DeserializeOwned;
    use serde::Serialize;
    use serde_json::{json, Value};

    use super::*;

    // Verbatim JSON examples copied from `docs/vpn-plugin-protocol.md`:

    const EX_HOST_HELLO: &str = r#"{"type":"hello","minProtocol":1,"maxProtocol":1,"features":["ipv6","session-token"]}"#;

    const EX_START: &str = r#"{"type":"start","config":{"remotes":[{"host":"vpn.corp.example.com","port":1194,"proto":"udp"}],"cipher":"AES-256-GCM","username":"alice"},"secrets":{"ca":"-----BEGIN CERTIFICATE-----\nMIIBkTCB+wIJAKHHCgVZU6w9MA0GCSqGSIb3DQEBCwUAMBExDzANBgNVBAMMBnRlc3RjYQ==\n-----END CERTIFICATE-----\n","password":"correct-horse-battery-staple"},"sessionToken":"AT-9f8e7d6c5b4a3210fedcba9876543210"}"#;

    const EX_ANSWER: &str =
        r#"{"type":"answer","id":"prompt-1","values":{"otp":"482910","group":"engineering"}}"#;

    const EX_AUTH_RESULT: &str = r#"{"type":"auth_result","id":"saml-1","url":"https://vpn.corp.example.com/remote/saml/login","cookies":{"SVPNCOOKIE":"0123456789abcdef0123456789abcdef"}}"#;

    const EX_STOP: &str = r#"{"type":"stop"}"#;

    const EX_PLUGIN_HELLO: &str = r#"{"type":"hello","protocol":1,"id":"openvpn","version":"0.1.0","features":["ipv6","session-token","parse"]}"#;

    const EX_STATE_CONNECTING: &str = r#"{"type":"state","phase":"connecting"}"#;

    const EX_STATE_DISCONNECTED_ERR: &str = r#"{"type":"state","phase":"disconnected","error":{"code":"auth_failed","message":"AUTH_FAILED: OTP token expired","retryable":true,"interactive":true}}"#;

    #[test]
    fn state_error_accepts_unknown_codes_and_optional_identity() {
        let message: PluginToHost = serde_json::from_str(r#"{"type":"state","phase":"disconnected","error":{"code":"future_code","message":"certificate rejected","retryable":false,"interactive":true,"serverIdentity":{"kind":"pin-sha256","value":"pin-sha256:example","subject":"vpn.example.com","reason":"untrusted"}}}"#).unwrap();
        let PluginToHost::State(state) = message else { panic!("expected state"); };
        let error = state.error.unwrap();
        assert_eq!(error.code, "future_code");
        assert_eq!(error.server_identity.unwrap().value, "pin-sha256:example");
    }

    const EX_PROMPT: &str = r#"{"type":"prompt","id":"prompt-1","message":"Multi-factor authentication required","fields":[{"name":"group","kind":"choice","label":"Tunnel Group","options":[{"value":"engineering","label":"Engineering"},{"value":"ops","label":"Operations"}],"default":"engineering"},{"name":"otp","kind":"otp","label":"One-Time Code"}]}"#;

    const EX_AUTH_WEBVIEW: &str = r#"{"type":"auth_webview","id":"saml-1","url":"https://vpn.corp.example.com/remote/saml/start","finish":{"cookie":"SVPNCOOKIE"}}"#;

    const EX_SESSION: &str = r#"{"type":"session","token":"AT-9f8e7d6c5b4a3210fedcba9876543210"}"#;

    const EX_NETWORK: &str = r#"{"type":"network","addresses":["10.8.0.6/24"],"routes":["10.0.0.0/8","172.16.0.0/12"],"excludedRoutes":["10.0.254.0/24"],"dnsServers":["10.0.0.53","10.0.0.54"],"dnsDomains":["corp.internal","svc.corp.internal"],"mtu":1420}"#;

    const EX_STATS: &str = r#"{"type":"stats","bytesIn":10485760,"bytesOut":524288}"#;

    const EX_LOG: &str = r#"{"type":"log","level":"info","message":"TLSv1.3 control channel established with 203.0.113.10:1194"}"#;

    const EX_PARSE_OK: &str = r#"{
  "ok": true,
  "suggestedName": "corp-eu-west",
  "config": {
    "remotes": [{"host": "vpn-eu.corp.example.com", "port": 1194, "proto": "udp"}],
    "cipher": "AES-256-GCM",
    "auth": "SHA256",
    "verifyX509Name": {"name": "vpn-eu.corp.example.com", "mode": "name"},
    "authUserPass": true
  },
  "secrets": {
    "cert": "-----BEGIN CERTIFICATE-----\nMIIBkTCB+wIJAKHHCgVZU6w9MA0GCSqGSIb3DQEBCwUAMBExDzANBgNVBAMMBnRlc3RjYQ==\n-----END CERTIFICATE-----\n",
    "key": "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgfakeEncryptedKeyBytes0123456789abcdef\n-----END ENCRYPTED PRIVATE KEY-----\n"
  },
  "secretFields": [
    {"name": "ca", "kind": "pem", "label": "CA Certificate", "required": true, "present": false},
    {"name": "cert", "kind": "pem", "label": "Client Certificate", "required": true, "present": true},
    {"name": "key", "kind": "pem", "label": "Client Private Key", "required": true, "present": true},
    {"name": "keyPassphrase", "kind": "password", "label": "Private Key Passphrase", "required": true, "present": false},
    {"name": "tlsCrypt", "kind": "pem", "label": "TLS-Crypt Static Key", "required": true, "present": false},
    {"name": "password", "kind": "password", "label": "Account Password", "required": false, "present": false}
  ],
  "suggestedRoutes": ["10.20.0.0/16"],
  "suggestedExcludedRoutes": [],
  "suggestedDomains": ["eu.corp.internal"],
  "externalFiles": [
    {"directive": "ca", "path": "ca.crt", "target": "secrets", "field": "ca", "encoding": "utf8", "required": true, "line": 14},
    {"directive": "tls-crypt", "path": "ta.key", "target": "secrets", "field": "tlsCrypt", "encoding": "utf8", "required": true, "line": 18}
  ],
  "warnings": ["Ignored host-only directive: persist-tun"]
}"#;

    const EX_PARSE_FAIL: &str = r#"{"ok":false,"error":{"code":"unsupported_directive","message":"Shell script directive 'up' is forbidden","line":27}}"#;

    const EX_MANIFEST: &str = r#"{
  "manifestVersion": 1,
  "id": "openvpn",
  "name": "OpenVPN",
  "version": "0.1.0",
  "description": "Userspace OpenVPN 3 client plugin for protunel",
  "author": "protunel contributors",
  "license": "GPL-3.0-only",
  "homepage": "https://github.com/phucpham/protunel",
  "protocol": {
    "min": 1,
    "max": 1
  },
  "executables": {
    "linux-x86_64": "bin/protunel-vpn-openvpn",
    "windows-x86_64": "bin/protunel-vpn-openvpn.exe"
  },
  "features": ["ipv6", "session-token", "webview-auth", "parse"],
  "import": {
    "extensions": [".ovpn", ".conf"],
    "label": "OpenVPN profile (.ovpn, .conf)"
  },
  "configFields": [
    {
      "name": "username",
      "target": "config",
      "kind": "text",
      "label": "Username",
      "required": false,
      "placeholder": "alice"
    },
    {
      "name": "password",
      "target": "secrets",
      "kind": "password",
      "label": "Password",
      "required": false
    }
  ]
}"#;

    fn assert_matches_spec_example<T>(expected_value: &T, spec_json: &str, check_exact_str: bool)
    where
        T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let parsed_from_spec: T = serde_json::from_str(spec_json).unwrap();
        assert_eq!(&parsed_from_spec, expected_value);

        let serialized_str = serde_json::to_string(expected_value).unwrap();
        let serialized_val: Value = serde_json::from_str(&serialized_str).unwrap();
        let spec_val: Value = serde_json::from_str(spec_json).unwrap();
        assert_eq!(serialized_val, spec_val);

        if check_exact_str {
            assert_eq!(serialized_str, spec_json);
        }

        let round_trip: T = serde_json::from_str(&serialized_str).unwrap();
        assert_eq!(&round_trip, expected_value);
    }

    #[test]
    fn host_hello_without_features_still_parses() {
        // Receivers are lenient (Section 4.1): a host that predates `features` still parses.
        let msg: HostToPlugin =
            serde_json::from_str(r#"{"type":"hello","minProtocol":1,"maxProtocol":1}"#).unwrap();
        let HostToPlugin::Hello(hello) = msg else { panic!("expected hello") };
        assert!(hello.features.is_empty());
    }

    #[test]
    fn manifest_parser_is_optional() {
        let m: Manifest = serde_json::from_str(r#"{"manifestVersion":1,"id":"openvpn","name":"OpenVPN","version":"0.1.0","description":"d","author":"a","license":"MIT","protocol":{"min":1,"max":1},"executables":{"linux-x86_64":"bin/vpn"},"parser":{"linux-x86_64":"bin/parse"},"features":["parse"],"import":{"extensions":[".ovpn"],"label":"OpenVPN"}}"#).unwrap();
        assert_eq!(m.parser.as_ref().and_then(|p| p.get("linux-x86_64")), Some("bin/parse"));
    }

    #[test]
    fn host_to_plugin_spec_examples_round_trip() {
        let hello = HostToPlugin::Hello(HostHelloMessage {
            min_protocol: 1,
            max_protocol: 1,
            features: vec!["ipv6".to_string(), "session-token".to_string()],
        });
        assert_matches_spec_example(&hello, EX_HOST_HELLO, true);

        let config = json!({
            "remotes": [{"host": "vpn.corp.example.com", "port": 1194, "proto": "udp"}],
            "cipher": "AES-256-GCM",
            "username": "alice"
        })
        .as_object()
        .unwrap()
        .clone();
        let mut secrets = BTreeMap::new();
        secrets.insert(
            "ca".to_string(),
            "-----BEGIN CERTIFICATE-----\nMIIBkTCB+wIJAKHHCgVZU6w9MA0GCSqGSIb3DQEBCwUAMBExDzANBgNVBAMMBnRlc3RjYQ==\n-----END CERTIFICATE-----\n".to_string(),
        );
        secrets.insert(
            "password".to_string(),
            "correct-horse-battery-staple".to_string(),
        );
        let start = HostToPlugin::Start(StartMessage {
            config,
            secrets,
            session_token: Some("AT-9f8e7d6c5b4a3210fedcba9876543210".to_string()),
        });
        assert_matches_spec_example(&start, EX_START, false);

        let mut values = BTreeMap::new();
        values.insert("otp".to_string(), "482910".to_string());
        values.insert("group".to_string(), "engineering".to_string());
        let answer = HostToPlugin::Answer(AnswerMessage {
            id: "prompt-1".to_string(),
            values,
        });
        assert_matches_spec_example(&answer, EX_ANSWER, false);

        let mut cookies = BTreeMap::new();
        cookies.insert(
            "SVPNCOOKIE".to_string(),
            "0123456789abcdef0123456789abcdef".to_string(),
        );
        let auth_result = HostToPlugin::AuthResult(AuthResultMessage {
            id: "saml-1".to_string(),
            url: Some("https://vpn.corp.example.com/remote/saml/login".to_string()),
            cookies: Some(cookies),
            headers: None,
        });
        assert_matches_spec_example(&auth_result, EX_AUTH_RESULT, true);

        let stop = HostToPlugin::Stop;
        assert_matches_spec_example(&stop, EX_STOP, true);
    }

    #[test]
    fn plugin_to_host_spec_examples_round_trip() {
        let hello = PluginToHost::Hello(PluginHelloMessage {
            protocol: 1,
            id: "openvpn".to_string(),
            version: "0.1.0".to_string(),
            features: vec![
                "ipv6".to_string(),
                "session-token".to_string(),
                "parse".to_string(),
            ],
        });
        assert_matches_spec_example(&hello, EX_PLUGIN_HELLO, true);

        let state_connecting = PluginToHost::State(StateMessage {
            phase: Phase::Connecting,
            error: None,
        });
        assert_matches_spec_example(&state_connecting, EX_STATE_CONNECTING, true);

        let state_disconnected = PluginToHost::State(StateMessage {
            phase: Phase::Disconnected,
            error: Some(StateError {
                code: "auth_failed".to_string(),
                message: "AUTH_FAILED: OTP token expired".to_string(),
                retryable: true,
                interactive: true,
                server_identity: None,
            }),
        });
        assert_matches_spec_example(&state_disconnected, EX_STATE_DISCONNECTED_ERR, true);

        let prompt = PluginToHost::Prompt(PromptMessage {
            id: "prompt-1".to_string(),
            message: Some("Multi-factor authentication required".to_string()),
            fields: vec![
                PromptField {
                    name: "group".to_string(),
                    kind: PromptFieldKind::Choice,
                    label: "Tunnel Group".to_string(),
                    options: Some(vec![
                        ChoiceOption {
                            value: "engineering".to_string(),
                            label: "Engineering".to_string(),
                        },
                        ChoiceOption {
                            value: "ops".to_string(),
                            label: "Operations".to_string(),
                        },
                    ]),
                    default: Some("engineering".to_string()),
                    required: None,
                },
                PromptField {
                    name: "otp".to_string(),
                    kind: PromptFieldKind::Otp,
                    label: "One-Time Code".to_string(),
                    options: None,
                    default: None,
                    required: None,
                },
            ],
        });
        assert_matches_spec_example(&prompt, EX_PROMPT, true);

        let auth_webview = PluginToHost::AuthWebview(AuthWebviewMessage {
            id: "saml-1".to_string(),
            url: "https://vpn.corp.example.com/remote/saml/start".to_string(),
            finish: WebviewFinish {
                url_prefix: None,
                cookie: Some("SVPNCOOKIE".to_string()),
                header: None,
                scheme: None,
            },
        });
        assert_matches_spec_example(&auth_webview, EX_AUTH_WEBVIEW, true);

        let session = PluginToHost::Session(SessionMessage {
            token: "AT-9f8e7d6c5b4a3210fedcba9876543210".to_string(),
        });
        assert_matches_spec_example(&session, EX_SESSION, true);

        let network = PluginToHost::Network(NetworkMessage {
            addresses: vec!["10.8.0.6/24".to_string()],
            routes: vec!["10.0.0.0/8".to_string(), "172.16.0.0/12".to_string()],
            excluded_routes: vec!["10.0.254.0/24".to_string()],
            dns_servers: vec!["10.0.0.53".to_string(), "10.0.0.54".to_string()],
            dns_domains: vec![
                "corp.internal".to_string(),
                "svc.corp.internal".to_string(),
            ],
            mtu: 1420,
        });
        assert_matches_spec_example(&network, EX_NETWORK, true);

        let stats = PluginToHost::Stats(StatsMessage {
            bytes_in: 10_485_760,
            bytes_out: 524_288,
        });
        assert_matches_spec_example(&stats, EX_STATS, true);

        let log = PluginToHost::Log(LogMessage {
            level: LogLevel::Info,
            message: "TLSv1.3 control channel established with 203.0.113.10:1194".to_string(),
        });
        assert_matches_spec_example(&log, EX_LOG, true);
    }

    #[test]
    fn parse_result_and_manifest_spec_examples_round_trip() {
        let parse_config = json!({
            "remotes": [{"host": "vpn-eu.corp.example.com", "port": 1194, "proto": "udp"}],
            "cipher": "AES-256-GCM",
            "auth": "SHA256",
            "verifyX509Name": {"name": "vpn-eu.corp.example.com", "mode": "name"},
            "authUserPass": true
        })
        .as_object()
        .unwrap()
        .clone();
        let mut parse_secrets = BTreeMap::new();
        parse_secrets.insert(
            "cert".to_string(),
            "-----BEGIN CERTIFICATE-----\nMIIBkTCB+wIJAKHHCgVZU6w9MA0GCSqGSIb3DQEBCwUAMBExDzANBgNVBAMMBnRlc3RjYQ==\n-----END CERTIFICATE-----\n".to_string(),
        );
        parse_secrets.insert(
            "key".to_string(),
            "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgfakeEncryptedKeyBytes0123456789abcdef\n-----END ENCRYPTED PRIVATE KEY-----\n".to_string(),
        );
        let parse_ok = ParseResult::Success(ParseSuccess {
            suggested_name: Some("corp-eu-west".to_string()),
            config: parse_config,
            secrets: parse_secrets,
            secret_fields: vec![
                SecretFieldDescriptor {
                    name: "ca".to_string(),
                    kind: SecretFieldKind::Pem,
                    label: "CA Certificate".to_string(),
                    required: true,
                    present: false,
                },
                SecretFieldDescriptor {
                    name: "cert".to_string(),
                    kind: SecretFieldKind::Pem,
                    label: "Client Certificate".to_string(),
                    required: true,
                    present: true,
                },
                SecretFieldDescriptor {
                    name: "key".to_string(),
                    kind: SecretFieldKind::Pem,
                    label: "Client Private Key".to_string(),
                    required: true,
                    present: true,
                },
                SecretFieldDescriptor {
                    name: "keyPassphrase".to_string(),
                    kind: SecretFieldKind::Password,
                    label: "Private Key Passphrase".to_string(),
                    required: true,
                    present: false,
                },
                SecretFieldDescriptor {
                    name: "tlsCrypt".to_string(),
                    kind: SecretFieldKind::Pem,
                    label: "TLS-Crypt Static Key".to_string(),
                    required: true,
                    present: false,
                },
                SecretFieldDescriptor {
                    name: "password".to_string(),
                    kind: SecretFieldKind::Password,
                    label: "Account Password".to_string(),
                    required: false,
                    present: false,
                },
            ],
            suggested_routes: vec!["10.20.0.0/16".to_string()],
            suggested_excluded_routes: Vec::new(),
            suggested_domains: vec!["eu.corp.internal".to_string()],
            external_files: vec![
                ExternalFileRef {
                    directive: "ca".to_string(),
                    path: "ca.crt".to_string(),
                    target: FieldTarget::Secrets,
                    field: "ca".to_string(),
                    encoding: ExternalFileEncoding::Utf8,
                    required: true,
                    line: Some(14),
                },
                ExternalFileRef {
                    directive: "tls-crypt".to_string(),
                    path: "ta.key".to_string(),
                    target: FieldTarget::Secrets,
                    field: "tlsCrypt".to_string(),
                    encoding: ExternalFileEncoding::Utf8,
                    required: true,
                    line: Some(18),
                },
            ],
            warnings: Some(vec!["Ignored host-only directive: persist-tun".to_string()]),
        });
        assert!(parse_ok.is_ok());
        assert_matches_spec_example(&parse_ok, EX_PARSE_OK, false);

        let parse_fail = ParseResult::Failure(ParseFailure {
            error: ParseErrorDetail {
                code: ParseErrorCode::UnsupportedDirective,
                message: "Shell script directive 'up' is forbidden".to_string(),
                line: Some(27),
            },
        });
        assert!(parse_fail.is_err());
        assert_matches_spec_example(&parse_fail, EX_PARSE_FAIL, true);

        let manifest = Manifest {
            parser: None,
            manifest_version: 1,
            id: "openvpn".to_string(),
            name: "OpenVPN".to_string(),
            version: "0.1.0".to_string(),
            description: "Userspace OpenVPN 3 client plugin for protunel".to_string(),
            author: "protunel contributors".to_string(),
            license: "GPL-3.0-only".to_string(),
            kind: None,
            homepage: Some("https://github.com/phucpham/protunel".to_string()),
            protocol: ProtocolRange { min: 1, max: 1 },
            executables: ManifestExecutables {
                linux_x86_64: Some("bin/protunel-vpn-openvpn".to_string()),
                windows_x86_64: Some("bin/protunel-vpn-openvpn.exe".to_string()),
                linux_aarch64: None,
                windows_aarch64: None,
            },
            features: vec![
                Feature::Ipv6,
                Feature::SessionToken,
                Feature::WebviewAuth,
                Feature::Parse,
            ],
            import: Some(ImportSpec {
                extensions: vec![".ovpn".to_string(), ".conf".to_string()],
                label: "OpenVPN profile (.ovpn, .conf)".to_string(),
            }),
            config_fields: Some(vec![
                ManifestConfigField {
                    name: "username".to_string(),
                    target: FieldTarget::Config,
                    kind: ConfigFieldKind::Text,
                    label: "Username".to_string(),
                    required: Some(false),
                    placeholder: Some("alice".to_string()),
                    help: None,
                    default: None,
                    options: None,
                    scope: None,
                },
                ManifestConfigField {
                    name: "password".to_string(),
                    target: FieldTarget::Secrets,
                    kind: ConfigFieldKind::Password,
                    label: "Password".to_string(),
                    required: Some(false),
                    placeholder: None,
                    help: None,
                    default: None,
                    options: None,
                    scope: None,
                },
            ]),
            signing: None,
        };
        assert_matches_spec_example(&manifest, EX_MANIFEST, false);
    }

    #[test]
    fn ignores_unknown_fields_on_input_and_rejects_unknown_message_types() {
        let stop_extra: HostToPlugin =
            serde_json::from_str(r#"{"type":"stop","futureFlag":true,"nested":{"a":1}}"#).unwrap();
        assert_eq!(stop_extra, HostToPlugin::Stop);

        let hello_extra: HostToPlugin = serde_json::from_str(
            r#"{"type":"hello","minProtocol":1,"maxProtocol":1,"extraField":"ignored"}"#,
        )
        .unwrap();
        assert_eq!(
            hello_extra,
            HostToPlugin::Hello(HostHelloMessage {
                min_protocol: 1,
                max_protocol: 1,
                features: vec![],
            })
        );

        let state_extra: PluginToHost = serde_json::from_str(
            r#"{"type":"state","phase":"disconnected","unknownTop":123,"error":{"code":"auth_failed","message":"bad otp","retryable":true,"interactive":true,"unknownNested":"ok"}}"#,
        )
        .unwrap();
        assert!(matches!(state_extra, PluginToHost::State(_)));

        let manifest_extra: Manifest = serde_json::from_str(
            r#"{
                "manifestVersion": 1,
                "id": "demo",
                "name": "Demo",
                "version": "0.1.0",
                "description": "Demo plugin",
                "author": "Test",
                "license": "MIT",
                "protocol": {"min": 1, "max": 1, "future": 2},
                "executables": {"linux-x86_64": "bin/demo", "macos-aarch64": "bin/demo-mac"},
                "features": [],
                "futureTopLevel": "ignored"
            }"#,
        )
        .unwrap();
        assert_eq!(
            manifest_extra.executables.get("linux-x86_64"),
            Some("bin/demo")
        );

        // Unknown message `type` values in protocol v1 must fail deserialization.
        assert!(serde_json::from_str::<HostToPlugin>(r#"{"type":"ping"}"#).is_err());
        assert!(serde_json::from_str::<PluginToHost>(r#"{"type":"pong"}"#).is_err());
    }

    #[test]
    fn optional_fields_are_omitted_when_none() {
        let start = HostToPlugin::Start(StartMessage {
            config: JsonObject::new(),
            secrets: BTreeMap::new(),
            session_token: None,
        });
        let start_val = serde_json::to_value(&start).unwrap();
        assert!(!start_val.as_object().unwrap().contains_key("sessionToken"));

        let auth_result = HostToPlugin::AuthResult(AuthResultMessage {
            id: "w1".to_string(),
            url: None,
            cookies: None,
            headers: None,
        });
        assert_eq!(
            serde_json::to_string(&auth_result).unwrap(),
            r#"{"type":"auth_result","id":"w1"}"#
        );
    }

    #[test]
    fn serialized_examples_contain_all_required_fields_from_messages_schema() {
        let schema_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/schemas/plugin-messages.schema.json");
        let schema_str =
            fs::read_to_string(&schema_path).expect("failed to read plugin-messages.schema.json");
        let schema: Value =
            serde_json::from_str(&schema_str).expect("plugin-messages.schema.json must be valid JSON");

        let defs = schema
            .get("$defs")
            .and_then(Value::as_object)
            .expect("schema must contain $defs object");

        // Round-trip each spec example through our Rust types and serialize back to `Value`.
        let host_hello =
            serde_json::to_value(serde_json::from_str::<HostToPlugin>(EX_HOST_HELLO).unwrap())
                .unwrap();
        let start =
            serde_json::to_value(serde_json::from_str::<HostToPlugin>(EX_START).unwrap()).unwrap();
        let answer =
            serde_json::to_value(serde_json::from_str::<HostToPlugin>(EX_ANSWER).unwrap()).unwrap();
        let auth_result =
            serde_json::to_value(serde_json::from_str::<HostToPlugin>(EX_AUTH_RESULT).unwrap())
                .unwrap();
        let stop =
            serde_json::to_value(serde_json::from_str::<HostToPlugin>(EX_STOP).unwrap()).unwrap();

        let plugin_hello =
            serde_json::to_value(serde_json::from_str::<PluginToHost>(EX_PLUGIN_HELLO).unwrap())
                .unwrap();
        let state_conn = serde_json::to_value(
            serde_json::from_str::<PluginToHost>(EX_STATE_CONNECTING).unwrap(),
        )
        .unwrap();
        let state_err = serde_json::to_value(
            serde_json::from_str::<PluginToHost>(EX_STATE_DISCONNECTED_ERR).unwrap(),
        )
        .unwrap();
        let prompt =
            serde_json::to_value(serde_json::from_str::<PluginToHost>(EX_PROMPT).unwrap()).unwrap();
        let auth_webview =
            serde_json::to_value(serde_json::from_str::<PluginToHost>(EX_AUTH_WEBVIEW).unwrap())
                .unwrap();
        let session =
            serde_json::to_value(serde_json::from_str::<PluginToHost>(EX_SESSION).unwrap())
                .unwrap();
        let network =
            serde_json::to_value(serde_json::from_str::<PluginToHost>(EX_NETWORK).unwrap())
                .unwrap();
        let stats =
            serde_json::to_value(serde_json::from_str::<PluginToHost>(EX_STATS).unwrap()).unwrap();
        let log =
            serde_json::to_value(serde_json::from_str::<PluginToHost>(EX_LOG).unwrap()).unwrap();

        let parse_ok =
            serde_json::to_value(serde_json::from_str::<ParseResult>(EX_PARSE_OK).unwrap())
                .unwrap();
        let parse_fail =
            serde_json::to_value(serde_json::from_str::<ParseResult>(EX_PARSE_FAIL).unwrap())
                .unwrap();

        let cases: Vec<(&str, Value)> = vec![
            ("HostHelloMessage", host_hello),
            ("StartMessage", start),
            ("AnswerMessage", answer),
            ("AuthResultMessage", auth_result),
            ("StopMessage", stop),
            ("PluginHelloMessage", plugin_hello),
            ("StateMessage", state_conn),
            ("StateMessage", state_err.clone()),
            ("StateError", state_err["error"].clone()),
            ("ServerIdentity", serde_json::to_value(ServerIdentity {
                kind: "pin-sha256".into(), value: "pin-sha256:example".into(),
                subject: "vpn.example.com".into(), reason: "untrusted".into(),
            }).unwrap()),
            ("PromptMessage", prompt.clone()),
            ("PromptField", prompt["fields"][0].clone()),
            ("PromptField", prompt["fields"][1].clone()),
            ("ChoiceOption", prompt["fields"][0]["options"][0].clone()),
            ("AuthWebviewMessage", auth_webview),
            ("SessionMessage", session),
            ("NetworkMessage", network),
            ("StatsMessage", stats),
            ("LogMessage", log),
            ("ParseSuccess", parse_ok.clone()),
            ("SecretFieldDescriptor", parse_ok["secretFields"][0].clone()),
            ("ExternalFileRef", parse_ok["externalFiles"][0].clone()),
            ("ParseFailure", parse_fail),
        ];

        let mut checked_defs = BTreeSet::new();
        for (def_name, instance) in &cases {
            checked_defs.insert(*def_name);
            let def = defs
                .get(*def_name)
                .unwrap_or_else(|| panic!("missing $defs.{def_name} in schema"));
            let required = def
                .get("required")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("$defs.{def_name} missing required array"));
            let obj = instance
                .as_object()
                .unwrap_or_else(|| panic!("{def_name} serialized value is not an object"));

            for req in required {
                let field_name = req.as_str().expect("required entry must be string");
                assert!(
                    obj.contains_key(field_name),
                    "serialized {def_name} missing schema-required field `{field_name}`: {instance}"
                );
            }
        }

        // Ensure every `$defs` entry in `plugin-messages.schema.json` that declares a
        // top-level `"required"` array was covered by our serialized test instances.
        for (def_name, def_val) in defs {
            if def_val.get("required").is_some() {
                assert!(
                    checked_defs.contains(def_name.as_str()),
                    "untested schema $def with `required`: {def_name}"
                );
            }
        }
    }
}
