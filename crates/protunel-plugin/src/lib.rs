//! Shared protocol v1 wire codecs, bounded packet queues, JSON Lines control
//! channel helpers, handshake negotiation, and message/manifest types for
//! `protunel` and `protunel` VPN plugins.

#![forbid(unsafe_code)]

pub mod control;
pub mod frame;
pub mod handshake;
pub mod messages;
pub mod queue;

/// Current `protunel` VPN plugin protocol version implemented by this crate.
pub const PROTOCOL_VERSION: u32 = 1;

/// Lowest protocol version supported by this crate.
pub const MIN_PROTOCOL_VERSION: u32 = 1;

/// Highest protocol version supported by this crate.
pub const MAX_PROTOCOL_VERSION: u32 = 1;

/// Current `plugin.json` manifest format revision (`manifestVersion`).
pub const MANIFEST_VERSION: u32 = 1;

pub use crate::control::{
    read_message, write_message, ControlError, ControlReader, ControlWriter, MAX_CONTROL_LINE_LEN,
};
#[cfg(feature = "tokio")]
pub use crate::control::{
    read_message_async, write_message_async, AsyncControlReader, AsyncControlWriter,
};
pub use crate::frame::{
    encode_frame, encode_frame_into, max_payload_len, FrameDecoder, FrameError,
    DEFAULT_EFFECTIVE_MTU, FRAME_HEADER_LEN, MAX_FRAME_PAYLOAD_LEN, MAX_MTU, MIN_MTU,
    MTU_ALLOWANCE,
};
pub use crate::handshake::{
    host_handshake, host_validate_hello, negotiate_version, plugin_handshake, plugin_respond_hello,
    unsupported_protocol_state, active_features, HandshakeError, Negotiated, PluginHandshakeConfig,
    ERROR_CODE_UNSUPPORTED_PROTOCOL,
};
#[cfg(feature = "tokio")]
pub use crate::handshake::{host_handshake_async, plugin_handshake_async};
pub use crate::messages::{
    AnswerMessage, AuthResultMessage, AuthWebviewMessage, ChoiceOption, ConfigFieldDefault,
    ConfigFieldKind, ExternalFileEncoding, FieldScope, ExternalFileRef, Feature, FieldTarget, KIND_VPN,
    HostHelloMessage, HostToPlugin, ImportSpec, JsonObject, LogLevel, LogMessage, Manifest,
    ManifestConfigField, ManifestExecutables, ManifestSigning, NetworkMessage, ParseErrorCode,
    ParseErrorDetail, ParseFailure, ParseResult, ParseSuccess, Phase, PluginHelloMessage,
    PluginToHost, PromptField, PromptFieldKind, PromptMessage, ProtocolRange,
    SecretFieldDescriptor, SecretFieldKind, SessionMessage, StartMessage, StateError, ServerIdentity, StateMessage,
    StatsMessage, WebviewFinish,
};
pub use crate::queue::{
    PacketQueue, PushOutcome, QueueStats, DEFAULT_MAX_BYTES, DEFAULT_MAX_PACKETS,
};
#[cfg(feature = "tokio")]
pub use crate::queue::{
    packet_channel, packet_channel_with_capacity, PacketReceiver, PacketSender,
};
