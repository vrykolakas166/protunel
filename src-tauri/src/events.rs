use serde::Serialize;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelStatus {
    Disconnected,
    Connecting,
    Connected,
    /// Was up (or is retrying a failed attempt) and is working its way back —
    /// the tunnel task is still alive, the SSH session is not.
    Reconnecting,
    Error,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusEvent {
    pub tunnel_id: Uuid,
    pub status: TunnelStatus,
    pub message: Option<String>,
}

pub const STATUS_EVENT: &str = "tunnel-status";

/// A VPN connection's state (`vpn/`). Same phases as a tunnel.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnStatusEvent {
    pub vpn_id: Uuid,
    pub status: TunnelStatus,
    pub message: Option<String>,
    /// Interface addresses the server assigned, once connected.
    pub addresses: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_identity: Option<protunel_plugin::ServerIdentity>,
}

pub const VPN_STATUS_EVENT: &str = "vpn-status";
/// VPNs or installed plugins changed; reload the list.
/// Which networks belong to which connection changed, or a conversion report.
pub const NETWORKS_CHANGED_EVENT: &str = "networks-changed";
pub const VPNS_CHANGED_EVENT: &str = "vpns-changed";
pub const PLUGIN_INSTALL_EVENT: &str = "plugin-install";
pub const VPN_DISCONNECT_REQUESTED_EVENT: &str = "vpn-disconnect-requested";
/// A VPN plugin asks the person something (`vpn::VpnPrompt`).
pub const VPN_PROMPT_EVENT: &str = "vpn-prompt";
/// That question is gone (answered, cancelled, or the VPN stopped).
pub const VPN_PROMPT_CLOSED_EVENT: &str = "vpn-prompt-closed";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnPromptClosed {
    pub vpn_id: Uuid,
}

/// A file transfer queued, progressed or finished (`ssh::sftp::Transfer`).
pub const FILE_TRANSFER_EVENT: &str = "file-transfer";
/// A finished transfer row left the list (its retry replaced it); payload: the id.
pub const FILE_TRANSFER_REMOVED_EVENT: &str = "file-transfer-removed";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyPending {
    pub request_id: Uuid,
    pub tunnel_id: Uuid,
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
    pub algorithm: String,
}

pub const HOST_KEY_PENDING_EVENT: &str = "host-key-pending";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsEvent {
    pub tunnel_id: Uuid,
    pub bytes_up: u64,
    pub bytes_down: u64,
    pub uptime_secs: u64,
}

pub const STATS_EVENT: &str = "tunnel-stats";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RouterStatus {
    Stopped,
    Running,
    Error,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouterStatusEvent {
    pub status: RouterStatus,
    /// The port actually bound, once running.
    pub port: Option<u16>,
    /// A non-fatal complaint (e.g. the system proxy could not be set) or the
    /// reason the router stopped.
    pub message: Option<String>,
}

pub const ROUTER_STATUS_EVENT: &str = "router-status";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouterStatsEvent {
    pub bytes_up: u64,
    pub bytes_down: u64,
    pub active_connections: u64,
}

/// All apps changed state, or the networks it covers did; ask `tun_snapshot`.
pub const TUN_STATUS_EVENT: &str = "tun-status";

pub const ROUTER_STATS_EVENT: &str = "router-stats";

/// A host-key prompt was answered (in any window), so every other window
/// showing the same prompt can drop it.
pub const HOST_KEY_RESOLVED_EVENT: &str = "host-key-resolved";

/// The tunnel list in the database changed. The main and terminal windows both
/// show it, and either can edit it, so neither can rely on refreshing itself.
pub const TUNNELS_CHANGED_EVENT: &str = "tunnels-changed";

/// Settings were saved (or imported). Carries the new `Settings`, so the
/// terminal window can follow theme and language changes made in the main one.
pub const SETTINGS_CHANGED_EVENT: &str = "settings-changed";

/// A server offered a different host key than the trusted one; carries a
/// `known_hosts::HostKeyMismatch`. The connection was refused.
pub const HOST_KEY_MISMATCH_EVENT: &str = "host-key-mismatch";

/// The in-app updater changed state; carries an `updates::UpdateSnapshot`.
pub const UPDATE_STATUS_EVENT: &str = "update-status";

/// The tray's "Restart to update" was picked; the main window asks first
/// (open tunnels and terminals are about to close).
pub const UPDATE_RESTART_REQUESTED_EVENT: &str = "update-restart-requested";

/// Sent to the terminal window when its close button hides it: the window
/// drops every tab (its shells are closed) so reopening starts clean.
pub const TERMINAL_HIDDEN_EVENT: &str = "terminal-hidden";

/// The terminal window's close button was pressed while an editor holds
/// unsaved changes: the window stays open and the page asks first.
pub const TERMINAL_CLOSE_REQUESTED_EVENT: &str = "terminal-close-requested";

/// The main window's close button was pressed with "close to tray" off: the
/// page asks before quitting (`quit_app`).
pub const APP_CLOSE_REQUESTED_EVENT: &str = "app-close-requested";

/// "Forget remembered commands" ran; the terminal window drops its copy.
pub const TERMINAL_MEMORY_CLEARED_EVENT: &str = "terminal-memory-cleared";
