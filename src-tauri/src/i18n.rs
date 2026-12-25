//! Text Rust shows by itself — the tray menu and desktop notifications — in
//! the language the user picked (`settings.language`). Everything the window
//! draws stays in `src/locales`; only strings that never pass through the
//! webview live here. A new UI language means a new arm in `lookup`.

use tauri::{AppHandle, Manager};

use crate::tunnel::AppState;

#[derive(Clone, Copy, Debug)]
pub enum Text {
    ShowHide,
    InternalNetwork,
    Vpn,
    /// `{name}`: importing a VPN profile whose name is taken.
    VpnReplaceQuestion,
    VpnKeepBothQuestion,
    VpnReplace,
    VpnKeepBoth,
    Cancel,
    /// `{version}`
    RestartToUpdate,
    Exit,
    Connected,
    Disconnected,
    ConnectionError,
    /// `{version}`
    UpdateReadyTitle,
    UpdateReadyBody,
    /// `{reason}`
    ConnectionLost,
    /// A plain session close: no reason to quote.
    ConnectionLostPlain,
    /// File dialog filter for `.exe` files.
    FilterExecutables,
    /// File dialog filter for protunel config files.
    FilterConfig,
    OpenTerminal,
    Recent,
    AllTunnels,
    Ungrouped,
    /// Windows only: the tray item for it.
    #[cfg_attr(not(windows), allow(dead_code))]
    SystemProxy,
    /// The same.
    #[cfg_attr(not(windows), allow(dead_code))]
    AllApps,
    DisconnectAll,
    /// `{count}`: connected tunnels not listed at the top of the tray menu.
    MoreConnected,
    /// Suffix for a tunnel that is (re)connecting.
    Connecting,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lang {
    En,
    Vi,
}

fn lang(app: &AppHandle) -> Lang {
    let language = app
        .try_state::<AppState>()
        .map(|s| s.settings.get().language)
        .unwrap_or_default();
    if language.starts_with("vi") {
        Lang::Vi
    } else {
        Lang::En
    }
}

fn lookup(lang: Lang, text: Text) -> &'static str {
    use Text::*;
    match (lang, text) {
        (Lang::En, ShowHide) => "Show/Hide",
        (Lang::Vi, ShowHide) => "Hiện/Ẩn",
        (Lang::En, InternalNetwork) => "Internal network",
        (Lang::Vi, InternalNetwork) => "Mạng nội bộ",
        (Lang::En, Vpn) | (Lang::Vi, Vpn) => "VPN",
        (Lang::En, RestartToUpdate) => "Restart to update to {version}",
        (Lang::Vi, RestartToUpdate) => "Khởi động lại để cập nhật lên {version}",
        (Lang::En, VpnReplaceQuestion) => "A VPN named \"{name}\" already exists. Replace its profile or keep both VPNs?",
        (Lang::Vi, VpnReplaceQuestion) => "Đã có VPN tên \"{name}\". Bạn muốn thay profile của VPN đó hay giữ cả hai VPN?",
        (Lang::En, VpnKeepBothQuestion) => "A VPN named \"{name}\" already exists. Keep both VPNs with different names?",
        (Lang::Vi, VpnKeepBothQuestion) => "Đã có VPN tên \"{name}\". Bạn muốn giữ cả hai VPN với tên khác nhau không?",
        (Lang::En, VpnReplace) => "Replace",
        (Lang::Vi, VpnReplace) => "Thay thế",
        (Lang::En, VpnKeepBoth) => "Keep both",
        (Lang::Vi, VpnKeepBoth) => "Giữ cả hai",
        (Lang::En, Cancel) => "Cancel",
        (Lang::Vi, Cancel) => "Hủy",
        (Lang::En, Exit) => "Exit",
        (Lang::Vi, Exit) => "Thoát",
        (Lang::En, Connected) => "Connected",
        (Lang::Vi, Connected) => "Đã kết nối",
        (Lang::En, Disconnected) => "Disconnected",
        (Lang::Vi, Disconnected) => "Đã ngắt kết nối",
        (Lang::En, ConnectionError) => "Connection error",
        (Lang::Vi, ConnectionError) => "Lỗi kết nối",
        (Lang::En, UpdateReadyTitle) => "protunel {version} is ready",
        (Lang::Vi, UpdateReadyTitle) => "protunel {version} đã sẵn sàng",
        (Lang::En, UpdateReadyBody) => "Restart protunel to finish updating.",
        (Lang::Vi, UpdateReadyBody) => "Khởi động lại protunel để hoàn tất cập nhật.",
        (Lang::En, ConnectionLost) => "Connection lost ({reason}) — reconnecting…",
        (Lang::Vi, ConnectionLost) => "Mất kết nối ({reason}) — đang kết nối lại…",
        (Lang::En, ConnectionLostPlain) => "Connection lost — reconnecting…",
        (Lang::Vi, ConnectionLostPlain) => "Mất kết nối — đang kết nối lại…",
        (Lang::En, FilterExecutables) => "Executables",
        (Lang::Vi, FilterExecutables) => "Tệp thực thi",
        (Lang::En, FilterConfig) => "protunel config",
        (Lang::Vi, FilterConfig) => "Tệp cấu hình protunel",
        (Lang::En, OpenTerminal) => "Open terminal",
        (Lang::Vi, OpenTerminal) => "Mở terminal",
        (Lang::En, Recent) => "Recent",
        (Lang::Vi, Recent) => "Gần đây",
        (Lang::En, AllTunnels) => "All tunnels",
        (Lang::Vi, AllTunnels) => "Tất cả tunnel",
        (Lang::En, Ungrouped) => "No group",
        (Lang::Vi, Ungrouped) => "Không nhóm",
        (Lang::En, SystemProxy) => "System proxy",
        (Lang::Vi, SystemProxy) => "Proxy hệ thống",
        (Lang::En, AllApps) => "All apps",
        (Lang::Vi, AllApps) => "Tất cả ứng dụng",
        (Lang::En, DisconnectAll) => "Disconnect all",
        (Lang::Vi, DisconnectAll) => "Ngắt tất cả",
        (Lang::En, MoreConnected) => "…and {count} more connected",
        (Lang::Vi, MoreConnected) => "…và {count} tunnel khác đang kết nối",
        (Lang::En, Connecting) => "connecting…",
        (Lang::Vi, Connecting) => "đang kết nối…",
    }
}

/// The text in the user's language.
pub fn t(app: &AppHandle, text: Text) -> String {
    lookup(lang(app), text).to_string()
}

/// The text with its `{version}` filled in.
pub fn t_version(app: &AppHandle, text: Text, version: &str) -> String {
    lookup(lang(app), text).replace("{version}", version)
}

/// The text with its `{count}` filled in.
pub fn t_count(app: &AppHandle, text: Text, count: usize) -> String {
    lookup(lang(app), text).replace("{count}", &count.to_string())
}

/// The text with its `{reason}` (a server or library message, untranslated) filled in.
pub fn t_reason(app: &AppHandle, text: Text, reason: &str) -> String {
    lookup(lang(app), text).replace("{reason}", reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_placeholder_survives_translation() {
        for lang in [Lang::En, Lang::Vi] {
            assert!(lookup(lang, Text::ConnectionLost).contains("{reason}"), "{lang:?}");
        }
    }

    #[test]
    fn plain_connection_lost_has_no_placeholder() {
        for lang in [Lang::En, Lang::Vi] {
            let s = lookup(lang, Text::ConnectionLostPlain);
            assert!(!s.contains('{'), "{lang:?}");
            assert!(!s.contains("connection lost") && !s.contains("("), "{lang:?}");
        }
    }

    #[test]
    fn placeholders_survive_translation() {
        for text in [Text::RestartToUpdate, Text::UpdateReadyTitle] {
            for lang in [Lang::En, Lang::Vi] {
                assert!(lookup(lang, text).contains("{version}"), "{lang:?} {text:?}");
            }
        }
    }
}
