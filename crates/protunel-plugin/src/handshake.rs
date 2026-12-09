//! Protocol version negotiation (`hello` handshake) helpers for both `protunel` (host)
//! and VPN plugins.
//!
//! See Section 4.2 of `docs/vpn-plugin-protocol.md`:
//! 1. Host sends `{"type":"hello","minProtocol":...,"maxProtocol":...}` as the first line on `stdin`.
//! 2. Plugin checks whether `[host.minProtocol, host.maxProtocol]` overlaps its supported range
//!    `[plugin.min, plugin.max]`:
//!    - On overlap: selects `min(host.maxProtocol, plugin.max)` (the highest common version)
//!      and emits `{"type":"hello","protocol":...,"id":...,"version":...,"features":[...]}`.
//!    - On no overlap: emits `state` with `phase: "disconnected"` and `error.code ==
//!      "unsupported_protocol"` (`retryable: false`, `interactive: false`) and exits with code `1`.
//! 3. Host verifies `plugin.hello.protocol` lies within `[minProtocol, maxProtocol]` and that
//!    `plugin.hello.id` matches the expected `plugin.json` `id`.

use std::io::{BufRead, Write};

use thiserror::Error;

use crate::control::{read_message, write_message, ControlError};
use crate::messages::{
    HostHelloMessage, HostToPlugin, Phase, PluginHelloMessage, PluginToHost, ProtocolRange,
    StateError, StateMessage,
};

/// Standard `state.error.code` emitted when `hello` version negotiation fails.
pub const ERROR_CODE_UNSUPPORTED_PROTOCOL: &str = "unsupported_protocol";

/// Errors returned during `hello` version negotiation.
#[derive(Debug, Error)]
pub enum HandshakeError {
    #[error("invalid protocol version range {min}..={max} (expected 1 <= min <= max)")]
    InvalidRange { min: u32, max: u32 },

    #[error(
        "no common protocol version between host ({host_min}..={host_max}) and plugin ({plugin_min}..={plugin_max})"
    )]
    NoCommonVersion {
        host_min: u32,
        host_max: u32,
        plugin_min: u32,
        plugin_max: u32,
    },

    #[error("plugin rejected protocol version negotiation: {message}")]
    PluginRejectedProtocol { message: String },

    #[error(
        "plugin selected protocol version {selected}, outside host range {host_min}..={host_max}"
    )]
    SelectedVersionOutOfRange {
        selected: u32,
        host_min: u32,
        host_max: u32,
    },

    #[error("plugin hello id `{actual}` does not match expected manifest id `{expected}`")]
    PluginIdMismatch { expected: String, actual: String },

    #[error("unexpected control message during handshake: expected {expected}")]
    UnexpectedMessage { expected: &'static str },

    #[error("unexpected EOF on control channel before handshake completed")]
    UnexpectedEof,

    #[error(transparent)]
    Control(#[from] ControlError),
}

/// Result of the plugin-side handshake: the `hello` the plugin sent and the features
/// active for this session (advertised by both sides, Section 4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiated {
    pub hello: PluginHelloMessage,
    pub active_features: Vec<String>,
}

impl Negotiated {
    /// Whether `feature` is active for this session.
    pub fn has(&self, feature: &str) -> bool {
        self.active_features.iter().any(|f| f == feature)
    }
}

/// Features advertised by both the host and the plugin, in the plugin's order.
pub fn active_features(host: &[String], plugin: &[String]) -> Vec<String> {
    plugin.iter().filter(|f| host.contains(f)).cloned().collect()
}

/// Plugin identity and supported protocol range supplied to plugin-side handshake helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginHandshakeConfig {
    pub id: String,
    pub version: String,
    pub features: Vec<String>,
    pub supported_protocols: ProtocolRange,
}

impl PluginHandshakeConfig {
    /// Creates a plugin handshake configuration supporting protocol v1 (`1..=1`).
    pub fn new(
        id: impl Into<String>,
        version: impl Into<String>,
        features: Vec<String>,
    ) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
            features,
            supported_protocols: ProtocolRange::v1(),
        }
    }

    /// Overrides the supported protocol version range.
    pub const fn with_supported_protocols(mut self, range: ProtocolRange) -> Self {
        self.supported_protocols = range;
        self
    }
}

const fn check_range(range: ProtocolRange) -> Result<(), HandshakeError> {
    if !range.is_valid() {
        Err(HandshakeError::InvalidRange {
            min: range.min,
            max: range.max,
        })
    } else {
        Ok(())
    }
}

/// Selects the highest protocol version supported by both `host` and `plugin`,
/// or returns [`HandshakeError::NoCommonVersion`] if the ranges do not overlap.
pub fn negotiate_version(
    host: ProtocolRange,
    plugin: ProtocolRange,
) -> Result<u32, HandshakeError> {
    if let Err(err) = check_range(host) {
        return Err(err);
    }
    if let Err(err) = check_range(plugin) {
        return Err(err);
    }

    let low = if host.min > plugin.min {
        host.min
    } else {
        plugin.min
    };
    let high = if host.max < plugin.max {
        host.max
    } else {
        plugin.max
    };

    if low <= high {
        Ok(high)
    } else {
        Err(HandshakeError::NoCommonVersion {
            host_min: host.min,
            host_max: host.max,
            plugin_min: plugin.min,
            plugin_max: plugin.max,
        })
    }
}

/// Constructs the spec-mandated `state: disconnected` message with
/// `code: "unsupported_protocol"`, `retryable: false`, and `interactive: false`
/// (Section 4.2, step 2).
pub fn unsupported_protocol_state(host: ProtocolRange, plugin: ProtocolRange) -> PluginToHost {
    PluginToHost::State(StateMessage {
        phase: Phase::Disconnected,
        error: Some(StateError {
            code: ERROR_CODE_UNSUPPORTED_PROTOCOL.to_string(),
            message: format!(
                "Host protocol range {}..={} does not overlap plugin supported range {}..={}",
                host.min, host.max, plugin.min, plugin.max
            ),
            retryable: false,
            interactive: false,
        }),
    })
}

/// Evaluates the first host control message on the plugin side and produces the plugin's
/// [`PluginHelloMessage`] response on version overlap.
pub fn plugin_respond_hello(
    host_msg: &HostToPlugin,
    plugin: &PluginHandshakeConfig,
) -> Result<PluginHelloMessage, HandshakeError> {
    let HostToPlugin::Hello(HostHelloMessage {
        min_protocol,
        max_protocol,
        ..
    }) = host_msg
    else {
        return Err(HandshakeError::UnexpectedMessage {
            expected: "host `hello`",
        });
    };

    let host_range = ProtocolRange::new(*min_protocol, *max_protocol);
    let selected = negotiate_version(host_range, plugin.supported_protocols)?;

    Ok(PluginHelloMessage {
        protocol: selected,
        id: plugin.id.clone(),
        version: plugin.version.clone(),
        features: plugin.features.clone(),
    })
}

/// Validates the plugin's first message received by the host during `hello` negotiation.
pub fn host_validate_hello(
    plugin_msg: PluginToHost,
    host_range: ProtocolRange,
    expected_plugin_id: Option<&str>,
) -> Result<PluginHelloMessage, HandshakeError> {
    check_range(host_range)?;

    match plugin_msg {
        PluginToHost::Hello(hello) => {
            if !host_range.contains(hello.protocol) {
                return Err(HandshakeError::SelectedVersionOutOfRange {
                    selected: hello.protocol,
                    host_min: host_range.min,
                    host_max: host_range.max,
                });
            }
            if let Some(expected_id) = expected_plugin_id {
                if hello.id != expected_id {
                    return Err(HandshakeError::PluginIdMismatch {
                        expected: expected_id.to_string(),
                        actual: hello.id,
                    });
                }
            }
            Ok(hello)
        }
        PluginToHost::State(StateMessage {
            phase: Phase::Disconnected,
            error: Some(err),
        }) if err.code == ERROR_CODE_UNSUPPORTED_PROTOCOL => {
            Err(HandshakeError::PluginRejectedProtocol {
                message: err.message,
            })
        }
        _ => Err(HandshakeError::UnexpectedMessage {
            expected: "plugin `hello` (or `state: disconnected` with `unsupported_protocol`)",
        }),
    }
}

/// Runs the plugin side of the synchronous `hello` handshake over `reader` (`stdin`)
/// and `writer` (`stdout`).
///
/// If version ranges do not overlap, emits the required `state: disconnected` message
/// with `code: "unsupported_protocol"` before returning [`HandshakeError::NoCommonVersion`].
pub fn plugin_handshake<R, W>(
    reader: &mut R,
    writer: &mut W,
    plugin: &PluginHandshakeConfig,
) -> Result<Negotiated, HandshakeError>
where
    R: BufRead + ?Sized,
    W: Write + ?Sized,
{
    check_range(plugin.supported_protocols)?;

    let host_msg: HostToPlugin =
        read_message(reader)?.ok_or(HandshakeError::UnexpectedEof)?;

    let host_features = match &host_msg {
        HostToPlugin::Hello(h) => h.features.clone(),
        _ => Vec::new(),
    };
    match plugin_respond_hello(&host_msg, plugin) {
        Ok(reply) => {
            write_message(writer, &PluginToHost::Hello(reply.clone()))?;
            let active_features = active_features(&host_features, &reply.features);
            Ok(Negotiated { hello: reply, active_features })
        }
        Err(
            err @ HandshakeError::NoCommonVersion {
                host_min,
                host_max,
                plugin_min,
                plugin_max,
            },
        ) => {
            let state_msg = unsupported_protocol_state(
                ProtocolRange::new(host_min, host_max),
                ProtocolRange::new(plugin_min, plugin_max),
            );
            write_message(writer, &state_msg)?;
            Err(err)
        }
        Err(err) => Err(err),
    }
}

/// Runs the host side of the synchronous `hello` handshake over `writer` (child `stdin`)
/// and `reader` (child `stdout`).
pub fn host_handshake<R, W>(
    reader: &mut R,
    writer: &mut W,
    host_range: ProtocolRange,
    host_features: &[String],
    expected_plugin_id: Option<&str>,
) -> Result<PluginHelloMessage, HandshakeError>
where
    R: BufRead + ?Sized,
    W: Write + ?Sized,
{
    check_range(host_range)?;

    let hello = HostToPlugin::Hello(HostHelloMessage {
        min_protocol: host_range.min,
        max_protocol: host_range.max,
        features: host_features.to_vec(),
    });
    write_message(writer, &hello)?;

    let reply: PluginToHost =
        read_message(reader)?.ok_or(HandshakeError::UnexpectedEof)?;
    host_validate_hello(reply, host_range, expected_plugin_id)
}

#[cfg(feature = "tokio")]
mod async_handshake {
    use tokio::io::{AsyncBufRead, AsyncWrite};

    use crate::control::{read_message_async, write_message_async};
    use crate::messages::{HostHelloMessage, HostToPlugin, PluginHelloMessage, PluginToHost, ProtocolRange};

    use super::{active_features, Negotiated,
        check_range, host_validate_hello, plugin_respond_hello, unsupported_protocol_state,
        HandshakeError, PluginHandshakeConfig,
    };

    /// Runs the plugin side of the async `hello` handshake.
    ///
    /// Emits `state: disconnected` (`code: "unsupported_protocol"`) on version mismatch
    /// before returning [`HandshakeError::NoCommonVersion`].
    pub async fn plugin_handshake_async<R, W>(
        reader: &mut R,
        writer: &mut W,
        plugin: &PluginHandshakeConfig,
    ) -> Result<Negotiated, HandshakeError>
    where
        R: AsyncBufRead + Unpin + ?Sized,
        W: AsyncWrite + Unpin + ?Sized,
    {
        check_range(plugin.supported_protocols)?;

        let host_msg: HostToPlugin = read_message_async(reader)
            .await?
            .ok_or(HandshakeError::UnexpectedEof)?;

        let host_features = match &host_msg {
            HostToPlugin::Hello(h) => h.features.clone(),
            _ => Vec::new(),
        };
        match plugin_respond_hello(&host_msg, plugin) {
            Ok(reply) => {
                write_message_async(writer, &PluginToHost::Hello(reply.clone())).await?;
                let active_features = active_features(&host_features, &reply.features);
            Ok(Negotiated { hello: reply, active_features })
            }
            Err(
                err @ HandshakeError::NoCommonVersion {
                    host_min,
                    host_max,
                    plugin_min,
                    plugin_max,
                },
            ) => {
                let state_msg = unsupported_protocol_state(
                    ProtocolRange::new(host_min, host_max),
                    ProtocolRange::new(plugin_min, plugin_max),
                );
                write_message_async(writer, &state_msg).await?;
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    /// Runs the host side of the async `hello` handshake.
    pub async fn host_handshake_async<R, W>(
        reader: &mut R,
        writer: &mut W,
        host_range: ProtocolRange,
        host_features: &[String],
        expected_plugin_id: Option<&str>,
    ) -> Result<PluginHelloMessage, HandshakeError>
    where
        R: AsyncBufRead + Unpin + ?Sized,
        W: AsyncWrite + Unpin + ?Sized,
    {
        check_range(host_range)?;

        let hello = HostToPlugin::Hello(HostHelloMessage {
            min_protocol: host_range.min,
            max_protocol: host_range.max,
            features: host_features.to_vec(),
        });
        write_message_async(writer, &hello).await?;

        let reply: PluginToHost = read_message_async(reader)
            .await?
            .ok_or(HandshakeError::UnexpectedEof)?;
        host_validate_hello(reply, host_range, expected_plugin_id)
    }
}

#[cfg(feature = "tokio")]
pub use self::async_handshake::{host_handshake_async, plugin_handshake_async};

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn picks_highest_common_protocol_version() {
        assert_eq!(
            negotiate_version(ProtocolRange::new(1, 1), ProtocolRange::new(1, 1)).unwrap(),
            1
        );
        assert_eq!(
            negotiate_version(ProtocolRange::new(1, 3), ProtocolRange::new(2, 4)).unwrap(),
            3
        );
        assert_eq!(
            negotiate_version(ProtocolRange::new(2, 5), ProtocolRange::new(1, 2)).unwrap(),
            2
        );
    }

    #[test]
    fn rejects_disjoint_and_invalid_ranges() {
        assert!(matches!(
            negotiate_version(ProtocolRange::new(1, 1), ProtocolRange::new(2, 3)),
            Err(HandshakeError::NoCommonVersion {
                host_min: 1,
                host_max: 1,
                plugin_min: 2,
                plugin_max: 3,
            })
        ));
        assert!(matches!(
            negotiate_version(ProtocolRange::new(99, 99), ProtocolRange::new(1, 1)),
            Err(HandshakeError::NoCommonVersion {
                host_min: 99,
                host_max: 99,
                plugin_min: 1,
                plugin_max: 1,
            })
        ));
        assert!(matches!(
            negotiate_version(ProtocolRange::new(0, 1), ProtocolRange::new(1, 1)),
            Err(HandshakeError::InvalidRange { min: 0, max: 1 })
        ));
        assert!(matches!(
            negotiate_version(ProtocolRange::new(3, 2), ProtocolRange::new(1, 4)),
            Err(HandshakeError::InvalidRange { min: 3, max: 2 })
        ));
    }

    #[test]
    fn sync_handshake_round_trip_success_and_id_validation() {
        let plugin_cfg = PluginHandshakeConfig::new(
            "openvpn",
            "0.1.0",
            vec!["ipv6".to_string(), "parse".to_string()],
        )
        .with_supported_protocols(ProtocolRange::new(1, 2));

        // Step 1: Host writes `hello` (1..=3).
        let mut host_to_plugin = Vec::new();
        write_message(
            &mut host_to_plugin,
            &HostToPlugin::Hello(HostHelloMessage {
                min_protocol: 1,
                max_protocol: 3,
                features: vec![],
            }),
        )
        .unwrap();

        // Step 2: Plugin reads `hello`, picks highest common version (2), writes plugin `hello`.
        let mut plugin_in = Cursor::new(host_to_plugin);
        let mut plugin_to_host = Vec::new();
        let plugin_reply =
            plugin_handshake(&mut plugin_in, &mut plugin_to_host, &plugin_cfg).unwrap();
        assert_eq!(plugin_reply.hello.protocol, 2);

        // Step 3: Host validates plugin `hello` against range 1..=3 and expected id `"openvpn"`.
        let mut host_in = Cursor::new(plugin_to_host.clone());
        let mut host_dummy_out = Vec::new();
        let validated = host_handshake(
            &mut host_in,
            &mut host_dummy_out,
            ProtocolRange::new(1, 3),
            &[],
            Some("openvpn"),
        )
        .unwrap();
        assert_eq!(validated, plugin_reply.hello);

        // Mismatched expected id must fail on the host side.
        let mut host_in_mismatch = Cursor::new(plugin_to_host);
        let err = host_handshake(
            &mut host_in_mismatch,
            &mut Vec::new(),
            ProtocolRange::new(1, 3),
            &[],
            Some("openconnect"),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            HandshakeError::PluginIdMismatch {
                ref expected,
                ref actual,
            } if expected == "openconnect" && actual == "openvpn"
        ));
    }

    #[test]
    fn sync_handshake_failure_emits_unsupported_protocol_state() {
        // Matches Section 12 conformance check 2: sending minProtocol 99, maxProtocol 99
        // yields `state` `disconnected` with `code: "unsupported_protocol"`,
        // `retryable: false`, `interactive: false`.
        let plugin_cfg = PluginHandshakeConfig::new("openvpn", "0.1.0", Vec::new());

        let mut host_wire = Vec::new();
        write_message(
            &mut host_wire,
            &HostToPlugin::Hello(HostHelloMessage {
                min_protocol: 99,
                max_protocol: 99,
                features: vec![],
            }),
        )
        .unwrap();

        let mut plugin_in = Cursor::new(host_wire);
        let mut plugin_out = Vec::new();
        let plugin_err = plugin_handshake(&mut plugin_in, &mut plugin_out, &plugin_cfg).unwrap_err();
        assert!(matches!(plugin_err, HandshakeError::NoCommonVersion { .. }));

        // Inspect what the plugin emitted on stdout.
        let mut inspect_cursor = Cursor::new(plugin_out.clone());
        let emitted: PluginToHost = read_message(&mut inspect_cursor).unwrap().unwrap();
        match emitted {
            PluginToHost::State(StateMessage {
                phase: Phase::Disconnected,
                error: Some(err),
            }) => {
                assert_eq!(err.code, "unsupported_protocol");
                assert!(!err.retryable);
                assert!(!err.interactive);
            }
            other => panic!("expected disconnected state error, got {other:?}"),
        }

        // Host reading that response surfaces `PluginRejectedProtocol`.
        let mut host_in = Cursor::new(plugin_out);
        let host_err = host_handshake(
            &mut host_in,
            &mut Vec::new(),
            ProtocolRange::new(99, 99),
            &[],
            Some("openvpn"),
        )
        .unwrap_err();
        assert!(matches!(
            host_err,
            HandshakeError::PluginRejectedProtocol { .. }
        ));
    }

    #[cfg(feature = "tokio")]
    #[test]
    fn async_handshake_end_to_end_success_and_failure() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();

        rt.block_on(async {
            // 1. Overlapping ranges (host 1..=2, plugin 1..=1 -> version 1).
            let (host_io, plugin_io) = tokio::io::duplex(4096);
            let (host_rd, mut host_wr) = tokio::io::split(host_io);
            let (plugin_rd, mut plugin_wr) = tokio::io::split(plugin_io);
            let mut host_buf_rd = tokio::io::BufReader::new(host_rd);
            let mut plugin_buf_rd = tokio::io::BufReader::new(plugin_rd);

            let host_features = vec!["session-token".to_string(), "webview-auth".to_string()];
            let cfg = PluginHandshakeConfig::new(
                "openvpn",
                "0.1.0",
                vec!["session-token".to_string()],
            );

            let (host_res, plugin_res) = tokio::join!(
                host_handshake_async(
                    &mut host_buf_rd,
                    &mut host_wr,
                    ProtocolRange::new(1, 2),
                    &host_features,
                    Some("openvpn"),
                ),
                plugin_handshake_async(&mut plugin_buf_rd, &mut plugin_wr, &cfg),
            );
            assert_eq!(host_res.unwrap().protocol, 1);
            let negotiated = plugin_res.unwrap();
            assert_eq!(negotiated.hello.protocol, 1);
            // Only features advertised by both sides are active.
            assert_eq!(negotiated.active_features, vec!["session-token".to_string()]);
            assert!(!negotiated.has("webview-auth"));

            // 2. Non-overlapping ranges (host 2..=3, plugin 1..=1 -> unsupported_protocol).
            let (host_io2, plugin_io2) = tokio::io::duplex(4096);
            let (host_rd2, mut host_wr2) = tokio::io::split(host_io2);
            let (plugin_rd2, mut plugin_wr2) = tokio::io::split(plugin_io2);
            let mut host_buf_rd2 = tokio::io::BufReader::new(host_rd2);
            let mut plugin_buf_rd2 = tokio::io::BufReader::new(plugin_rd2);

            let (host_err, plugin_err) = tokio::join!(
                host_handshake_async(
                    &mut host_buf_rd2,
                    &mut host_wr2,
                    ProtocolRange::new(2, 3),
                    &[],
                    Some("openvpn"),
                ),
                plugin_handshake_async(&mut plugin_buf_rd2, &mut plugin_wr2, &cfg),
            );
            assert!(matches!(
                host_err,
                Err(HandshakeError::PluginRejectedProtocol { .. })
            ));
            assert!(matches!(
                plugin_err,
                Err(HandshakeError::NoCommonVersion { .. })
            ));
        });
    }
}
