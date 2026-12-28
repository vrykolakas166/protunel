use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use uuid::Uuid;

use crate::router::rules::RuleAction;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub theme: String,
    pub autostart_enabled: bool,
    pub port_range_min: u16,
    pub port_range_max: u16,
    #[serde(default = "default_notifications_enabled")]
    pub notifications_enabled: bool,
    /// Whether a tunnel that loses its SSH session (dead VPN, laptop sleep,
    /// server reboot) retries on its own instead of just going red.
    #[serde(default = "default_auto_reconnect_enabled")]
    pub auto_reconnect_enabled: bool,
    /// How long an idle session may go silent before we ping the server. Three
    /// unanswered pings tear the session down, which is what makes a dead peer
    /// detectable at all. `0` disables keepalives.
    #[serde(default = "default_keepalive_interval_secs")]
    pub keepalive_interval_secs: u16,
    /// Give up after this many consecutive failed attempts. `0` means never
    /// give up.
    #[serde(default)]
    pub reconnect_max_attempts: u32,
    /// Whether the guided tour has been finished or skipped. Drives the
    /// once-only auto-run on a fresh install.
    #[serde(default)]
    pub tour_completed: bool,
    /// UI language: "en" or "vi".
    #[serde(default = "default_language")]
    pub language: String,
    /// Themes used while `theme` is "system": one for a light Windows, one
    /// for a dark one. `theme` itself is either "system" or a theme id.
    #[serde(default = "default_theme_light")]
    pub theme_light: String,
    #[serde(default = "default_theme_dark")]
    pub theme_dark: String,
    /// Whether programs on the server (tmux, vim, htop…) may take over the
    /// mouse in the terminal. Off: a plain drag always selects and copies.
    #[serde(default)]
    pub terminal_app_mouse: bool,
    /// When launched by the OS at sign-in, stay in the tray instead of
    /// opening the window. Launching by hand always shows it.
    #[serde(default)]
    pub start_minimized: bool,
    /// Closing the main window hides it to the tray (default); off quits
    /// protunel, closing every tunnel and shell.
    #[serde(default = "default_close_to_tray")]
    pub close_to_tray: bool,
    /// GPU (WebGL) rendering in the terminal. Off falls back to xterm's DOM
    /// renderer: native text rendering, sharper on standard-DPI screens.
    #[serde(default = "default_true")]
    pub terminal_webgl: bool,
    /// Download updates in the background as soon as they are found.
    #[serde(default = "default_true")]
    pub auto_update: bool,
    /// "simple" (one "internal network" switch, read-only tunnel list, for
    /// people who only browse through tunnels an administrator set up) or "full".
    /// `None` until the user picks: the first launch, including the first
    /// launch after updating from a version without modes, asks.
    #[serde(default, deserialize_with = "deserialize_ui_mode")]
    pub ui_mode: Option<String>,
    /// Terminal suggestions: remember the commands typed per host (locally,
    /// never exported) to offer the usual opening sequence and fixes after
    /// common errors. Off also stops recording.
    #[serde(default = "default_true")]
    pub terminal_suggestions: bool,
    /// A command that ran at least this long, finishing while its pane is out
    /// of sight, raises a desktop notification. 0 turns it off.
    #[serde(default = "default_long_command_secs")]
    pub terminal_long_command_secs: u32,
    /// The folder last picked by the file panel's "Download to folder…".
    #[serde(default)]
    pub files_download_dir: Option<String>,
    /// Tunnels most recently connected, newest first: the tray's "Recent".
    #[serde(default)]
    pub tray_recent: Vec<uuid::Uuid>,
    /// In a tab with several panes, the ones without focus are dimmed a
    /// little. Off by default: it makes watched panes harder to read.
    #[serde(default)]
    pub terminal_dim_inactive: bool,
    /// Focus enlarge: in a tab with several panes (broadcast off), the focused
    /// one grows by `terminal_focus_enlarge_percent` along each axis it shares.
    #[serde(default)]
    pub terminal_focus_enlarge: bool,
    /// How much the focused pane grows, 10–100 (%).
    #[serde(default = "default_focus_enlarge_percent")]
    pub terminal_focus_enlarge_percent: u32,
}

fn default_focus_enlarge_percent() -> u32 {
    50
}

fn default_long_command_secs() -> u32 {
    15
}

fn default_true() -> bool {
    true
}

fn default_theme_light() -> String {
    "protunel_light".to_string()
}

fn default_theme_dark() -> String {
    "protunel_dark".to_string()
}

fn default_language() -> String {
    "en".to_string()
}

fn default_notifications_enabled() -> bool {
    true
}

fn default_close_to_tray() -> bool {
    true
}

fn default_auto_reconnect_enabled() -> bool {
    true
}

fn default_keepalive_interval_secs() -> u16 {
    15
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            autostart_enabled: false,
            port_range_min: 1080,
            port_range_max: 1179,
            notifications_enabled: true,
            auto_reconnect_enabled: true,
            keepalive_interval_secs: 15,
            reconnect_max_attempts: 0,
            tour_completed: false,
            language: default_language(),
            theme_light: default_theme_light(),
            theme_dark: default_theme_dark(),
            terminal_app_mouse: false,
            start_minimized: false,
            close_to_tray: true,
            terminal_webgl: true,
            auto_update: true,
            ui_mode: None,
            terminal_suggestions: true,
            terminal_long_command_secs: default_long_command_secs(),
            files_download_dir: None,
            tray_recent: Vec::new(),
            terminal_dim_inactive: false,
            terminal_focus_enlarge: false,
            terminal_focus_enlarge_percent: default_focus_enlarge_percent(),
        }
    }
}

/// Router configuration. Kept in its own file rather than folded into
/// [`Settings`] so the settings panel writing back a whole `Settings` object
/// can't clobber router state edited from the other panel.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouterConfig {
    /// Simple mode: whether the router runs. Full mode always runs it, and
    /// keeps this only for a switch to Simple mode (or an older version).
    pub enabled: bool,
    /// Simple mode's Internal network switch. False keeps the router available
    /// to VPNs but skips tunnel routes and never starts SSH tunnels for them.
    #[serde(default = "default_true")]
    pub tunnels_allowed: bool,
    /// Local SOCKS5 port the router listens on. Always bound to 127.0.0.1.
    pub port: u16,
    /// Applied when no rule matches.
    pub default_action: RuleAction,
    pub default_tunnel_id: Option<Uuid>,
    /// Point the Windows system proxy at the router while it runs.
    pub set_system_proxy: bool,
    /// Full mode on Windows: All apps, the network card that takes the rules'
    /// networks (`tun`).
    #[serde(default)]
    pub tun: bool,
    /// Windows `ProxyOverride` list used alongside the system proxy.
    pub bypass_list: String,
    /// Resolve hostnames locally so IP/CIDR rules can be tested against them.
    /// Off means CIDR rules only ever match literal-IP destinations.
    pub resolve_for_ip_rules: bool,
    /// Bring up the VPNs that rules use when protunel starts, for people who
    /// pointed a browser at the port by hand. The system proxy does so anyway.
    #[serde(default)]
    pub connect_vpns_on_start: bool,
    /// This config was made for a router that always runs (Full mode). False
    /// in files from before that, and in Simple mode; see `for_mode`.
    #[serde(default)]
    pub always_on: bool,
    /// The router runs on networks that belong to connections (`networks`), not
    /// on the ordered rules from before 1.0. Set once Full mode converted them.
    #[serde(default)]
    pub networks: bool,
}

impl RouterConfig {
    /// Full mode's one switch: internal networks are open to programs.
    pub fn switched_on(&self) -> bool {
        self.tun || self.set_system_proxy
    }

    /// Sets the one switch on Windows. With the network service every program
    /// goes through the card; without it, those that follow the system proxy.
    /// Never both.
    pub fn with_switch(self, on: bool, service: bool) -> Self {
        Self { tun: on && service, set_system_proxy: on && !service, enabled: on, ..self }
    }

    /// After the rules became networks: what no list says goes direct, and the
    /// bypass list became "always direct". Names are always looked up to test them
    /// against ranges: the option to turn that off went with the Router panel.
    pub fn on_networks(self) -> Self {
        Self {
            networks: true,
            default_action: RuleAction::Direct,
            default_tunnel_id: None,
            bypass_list: Self::default().bypass_list,
            resolve_for_ip_rules: true,
            ..self
        }
    }

    /// For a file that another machine reads: the switch as every version and
    /// mode knows it. The card is this machine's own.
    pub fn portable(self) -> Self {
        let on = self.switched_on();
        Self { set_system_proxy: on, tun: false, ..self }
    }

    /// Fits the config to the mode it is about to be used in.
    ///
    /// Before the router always ran, `enabled` was the one switch over both
    /// the router and the system proxy, and Simple mode still works that way.
    /// So on the way into Full mode an off router becomes an off system proxy
    /// (otherwise it would switch itself on), and a running one with no system
    /// proxy keeps connecting its VPNs at launch.
    pub fn for_mode(mut self, simple: bool, has_system_proxy: bool) -> Self {
        if simple {
            // Simple mode opens the networks through the system proxy only.
            if self.always_on && self.tun {
                self.enabled = true;
                self.set_system_proxy = true;
            }
            self.always_on = false;
        } else if !self.always_on {
            self.always_on = true;
            if !self.enabled {
                self.set_system_proxy = false;
                self.tun = false;
            } else if !(self.tun || has_system_proxy && self.set_system_proxy) {
                self.connect_vpns_on_start = true;
            }
        }
        self
    }

    /// Full mode: whether the VPNs that rules use come up without waiting for
    /// traffic.
    pub fn wants_routed_vpns(&self, windows: bool) -> bool {
        self.connect_vpns_on_start || (windows && (self.set_system_proxy || self.tun))
    }
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            tunnels_allowed: true,
            port: 1090,
            default_action: RuleAction::Direct,
            default_tunnel_id: None,
            set_system_proxy: false,
            tun: false,
            bypass_list: "<local>".to_string(),
            resolve_for_ip_rules: true,
            connect_vpns_on_start: false,
            always_on: true,
            networks: false,
        }
    }
}

/// A single JSON document on disk, read once at startup and rewritten on every
/// update. Shared by settings and router config — both are small, low-churn, and
/// want the same "missing or corrupt file falls back to defaults" behavior.
pub struct JsonStore<T> {
    path: PathBuf,
    current: Mutex<T>,
}

impl<T: Clone + Serialize + DeserializeOwned + Default> JsonStore<T> {
    pub fn load(path: PathBuf) -> Self {
        let current = load_json(&path).unwrap_or_default();
        Self {
            path,
            current: Mutex::new(current),
        }
    }

    pub fn get(&self) -> T {
        self.current.lock().unwrap().clone()
    }

    /// Replaces the value and writes it out. The in-memory value changes even
    /// when the write fails, so the app keeps working; the error says it
    /// won't survive a restart.
    pub fn update(&self, value: T) -> Result<(), String> {
        let mut current = self.current.lock().unwrap();
        *current = value;
        self.save(&current)
    }

    /// Mutates and persists the current value under one lock, with the same
    /// write-failure behavior as `update`.
    pub fn modify(&self, f: impl FnOnce(&mut T)) -> Result<T, String> {
        let mut current = self.current.lock().unwrap();
        f(&mut current);
        self.save(&current)?;
        Ok(current.clone())
    }

    /// Logs a write failure and still returns the value installed in memory.
    pub fn modify_or_log(&self, f: impl FnOnce(&mut T)) -> T {
        let mut current = self.current.lock().unwrap();
        f(&mut current);
        if let Err(e) = self.save(&current) {
            eprintln!("protunel: {e}");
        }
        current.clone()
    }

    /// Replaces the value only if the callback succeeds. Once accepted, the
    /// replacement has the same write-failure behavior as `update`.
    pub fn try_modify(&self, f: impl FnOnce(&T) -> Result<T, String>) -> Result<T, String> {
        let mut current = self.current.lock().unwrap();
        *current = f(&current)?;
        self.save(&current)?;
        Ok(current.clone())
    }

    fn save(&self, value: &T) -> Result<(), String> {
        let data = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
        write_atomic(&self.path, data.as_bytes())
            .map_err(|e| format!("cannot save {}: {e}", self.path.display()))
    }

    /// `update` for background bookkeeping nobody waits on: a failed write
    /// is logged, not returned.
    pub fn update_or_log(&self, value: T) {
        if let Err(e) = self.update(value) {
            eprintln!("protunel: {e}");
        }
    }
}

/// Reads a JSON file. Missing is `None` (first run). Present but unreadable
/// is also `None`, after moving the file aside to `<name>.corrupt`: falling
/// back to defaults is better than refusing to start, but the next write must
/// not destroy what might still be recovered by hand.
pub fn load_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            eprintln!("protunel: cannot read {}: {e}", path.display());
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(e) => {
            let aside = path.with_extension("json.corrupt");
            eprintln!(
                "protunel: {} is unreadable ({e}); moved to {} and starting from defaults",
                path.display(),
                aside.display()
            );
            let _ = std::fs::rename(path, &aside);
            None
        }
    }
}

/// Writes through a temporary file renamed over the target, so a crash or
/// power cut mid-write leaves the old file intact instead of a truncated one
/// (which the next start would read as corrupt). The data is flushed to disk
/// before the rename.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    // A temp of its own next to the target, created fresh: an existing file
    // (or a link) under that name is never truncated or written through,
    // and two writers never share one.
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

pub type SettingsStore = JsonStore<Settings>;
pub type RouterStore = JsonStore<RouterConfig>;

impl JsonStore<Settings> {
    pub fn apply_patch(
        &self,
        patch: Map<String, Value>,
        before_save: impl FnOnce(&Settings) -> Result<(), String>,
    ) -> Result<Settings, String> {
        self.try_modify(|current| {
            let mut merged = serde_json::to_value(current).map_err(|e| e.to_string())?;
            merged
                .as_object_mut()
                .expect("Settings serializes as an object")
                .extend(patch);
            let settings = serde_json::from_value(merged).map_err(|e| e.to_string())?;
            before_save(&settings)?;
            Ok(settings)
        })
    }
}

/// What the terminal window learns from use, in `terminal_memory.json`: the
/// commands typed per host and the saved workspaces. Local only — commands can
/// hold secrets, so this file is never part of a config export. The terminal
/// window owns the logic; Rust only persists the document.
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TerminalMemory {
    /// Keyed by tunnel id.
    #[serde(default)]
    pub hosts: std::collections::HashMap<String, HostMemory>,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HostMemory {
    /// The opening commands of recent shells, oldest first.
    #[serde(default)]
    pub sessions: Vec<Vec<String>>,
    /// Command → times run, for "did you mean" after `command not found`.
    #[serde(default)]
    pub commands: std::collections::HashMap<String, u32>,
    /// Suggested sequences the user dismissed (key → times in a row).
    #[serde(default)]
    pub dismissed: std::collections::HashMap<String, u32>,
}

/// A named set of terminal tabs; `tabs` holds the window's layout trees as-is.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub tabs: Vec<serde_json::Value>,
}

pub type TerminalMemoryStore = JsonStore<TerminalMemory>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("protunel-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn update_writes_and_leaves_no_temp_file() {
        let dir = scratch("write");
        let path = dir.join("settings.json");
        let store = JsonStore::<RouterConfig>::load(path.clone());
        let config = RouterConfig { port: 4321, ..RouterConfig::default() };
        store.update(config).unwrap();
        assert_eq!(JsonStore::<RouterConfig>::load(path.clone()).get().port, 4321);
        // Only the file itself is left: no temp beside it.
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("settings.json")]);
    }

    #[test]
    fn write_atomic_never_truncates_a_file_named_like_its_temp() {
        let dir = scratch("tmpname");
        let other = dir.join("config.json.tmp");
        std::fs::write(&other, b"keep").unwrap();
        write_atomic(&dir.join("config.txt"), b"draft").unwrap();
        assert_eq!(std::fs::read(&other).unwrap(), b"keep");
        assert_eq!(std::fs::read(dir.join("config.txt")).unwrap(), b"draft");
    }

    #[test]
    fn settings_patch_preserves_other_fields_and_ignores_unknown_keys() {
        let path = scratch("patch-preserve").join("settings.json");
        let store = SettingsStore::load(path.clone());
        let original = store.modify(|settings| settings.theme = "custom".into()).unwrap();
        let saved = store
            .apply_patch(
                Map::from_iter([
                    ("language".into(), Value::from("vi")),
                    ("futureSetting".into(), Value::from(true)),
                ]),
                |_| Ok(()),
            )
            .unwrap();

        let mut expected = serde_json::to_value(original).unwrap();
        expected["language"] = Value::from("vi");
        assert_eq!(serde_json::to_value(saved).unwrap(), expected);
        assert_eq!(serde_json::to_value(SettingsStore::load(path).get()).unwrap(), expected);
    }

    #[test]
    fn settings_patch_bad_type_changes_nothing() {
        let path = scratch("patch-invalid").join("settings.json");
        let store = SettingsStore::load(path.clone());
        let original = store.modify(|settings| settings.language = "vi".into()).unwrap();
        let bytes = std::fs::read(&path).unwrap();

        let result = store.apply_patch(
            Map::from_iter([
                ("theme".into(), Value::from("custom")),
                ("portRangeMin".into(), Value::from("invalid")),
            ]),
            |_| panic!("invalid settings must not reach the pre-save callback"),
        );

        assert!(result.is_err());
        assert_eq!(serde_json::to_value(store.get()).unwrap(), serde_json::to_value(original).unwrap());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn settings_patch_normalizes_unknown_ui_mode() {
        let store = SettingsStore::load(scratch("patch-mode").join("settings.json"));
        store.modify(|settings| settings.ui_mode = Some("full".into())).unwrap();
        let saved = store
            .apply_patch(Map::from_iter([("uiMode".into(), Value::from("future"))]), |_| Ok(()))
            .unwrap();

        assert_eq!(saved.ui_mode, None);
        assert_eq!(store.get().ui_mode, None);
    }

    #[test]
    fn settings_patches_to_different_fields_both_survive() {
        let path = scratch("patch-sequential").join("settings.json");
        let store = SettingsStore::load(path.clone());
        store
            .apply_patch(Map::from_iter([("language".into(), Value::from("vi"))]), |_| Ok(()))
            .unwrap();
        let saved = store
            .apply_patch(Map::from_iter([("terminalAppMouse".into(), Value::from(true))]), |_| Ok(()))
            .unwrap();

        assert_eq!(saved.language, "vi");
        assert!(saved.terminal_app_mouse);
        let persisted = SettingsStore::load(path).get();
        assert_eq!(persisted.language, "vi");
        assert!(persisted.terminal_app_mouse);
    }

    #[test]
    fn settings_patch_aborts_if_autostart_sync_fails() {
        let path = scratch("patch-autostart").join("settings.json");
        let store = SettingsStore::load(path.clone());
        let result = store.apply_patch(
            Map::from_iter([("autostartEnabled".into(), Value::from(true))]),
            |settings| {
                assert!(settings.autostart_enabled);
                Err("autostart unavailable".into())
            },
        );

        assert_eq!(result.err().as_deref(), Some("autostart unavailable"));
        assert!(!store.get().autostart_enabled);
        assert!(!path.exists());
    }

    #[test]
    fn corrupt_file_is_set_aside_not_overwritten() {
        let dir = scratch("corrupt");
        let path = dir.join("known_hosts.json");
        std::fs::write(&path, "{ truncated").unwrap();
        let loaded: Option<HashMap<String, String>> = load_json(&path);
        assert!(loaded.is_none());
        assert!(!path.exists());
        assert_eq!(std::fs::read_to_string(path.with_extension("json.corrupt")).unwrap(), "{ truncated");
    }

    #[test]
    fn missing_file_is_a_first_run() {
        let dir = scratch("missing");
        let loaded: Option<RouterConfig> = load_json(&dir.join("router.json"));
        assert!(loaded.is_none());
        assert!(!dir.join("router.json.corrupt").exists());
    }
}

/// Only "simple" and "full" are modes; anything else (a hand-edited file, a
/// newer version's value) reads as "not chosen" so the chooser asks again.
pub fn normalize_ui_mode(mode: Option<String>) -> Option<String> {
    mode.filter(|m| m == "simple" || m == "full")
}

fn deserialize_ui_mode<'de, D>(d: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    // Tolerate any JSON type, not just strings.
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(match v {
        Some(serde_json::Value::String(s)) => normalize_ui_mode(Some(s)),
        _ => None,
    })
}

#[cfg(test)]
mod ui_mode_tests {
    use super::*;

    fn parse(json: &str) -> Settings {
        let mut v = serde_json::to_value(Settings::default()).unwrap();
        let patch: serde_json::Value = serde_json::from_str(json).unwrap();
        match patch.get("uiMode") {
            Some(m) => v["uiMode"] = m.clone(),
            None => {
                v.as_object_mut().unwrap().remove("uiMode");
            }
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn ui_mode_normalizes_unknown_values() {
        assert_eq!(parse(r#"{"uiMode":"simple"}"#).ui_mode.as_deref(), Some("simple"));
        assert_eq!(parse(r#"{"uiMode":"full"}"#).ui_mode.as_deref(), Some("full"));
        assert_eq!(parse(r#"{"uiMode":"expert"}"#).ui_mode, None);
        assert_eq!(parse(r#"{"uiMode":""}"#).ui_mode, None);
        assert_eq!(parse(r#"{"uiMode":5}"#).ui_mode, None);
        assert_eq!(parse(r#"{"uiMode":null}"#).ui_mode, None);
        assert_eq!(parse("{}").ui_mode, None);
    }

    #[test]
    fn normalize_helper() {
        assert_eq!(normalize_ui_mode(Some("Simple".into())), None);
        assert_eq!(normalize_ui_mode(Some("full".into())).as_deref(), Some("full"));
        assert_eq!(normalize_ui_mode(None), None);
    }
}

#[cfg(test)]
mod router_mode_tests {
    use super::*;

    /// A router.json written before the router always ran.
    fn old(enabled: bool, set_system_proxy: bool) -> RouterConfig {
        serde_json::from_value(serde_json::json!({
            "enabled": enabled, "tunnelsAllowed": true, "port": 1090,
            "defaultAction": "direct", "defaultTunnelId": null,
            "setSystemProxy": set_system_proxy, "bypassList": "<local>", "resolveForIpRules": true
        }))
        .unwrap()
    }

    #[test]
    fn full_mode_migration() {
        // (enabled, proxy, windows) -> (proxy, connect VPNs at start)
        for ((enabled, proxy, windows), expected) in [
            // The old default: never used, but the file says "system proxy".
            ((false, true, true), (false, false)),
            ((false, false, true), (false, false)),
            ((true, true, true), (true, false)),
            ((true, false, true), (false, true)),
            ((false, true, false), (false, false)),
            ((true, true, false), (true, true)),
            ((true, false, false), (false, true)),
        ] {
            let c = old(enabled, proxy).for_mode(false, windows);
            assert_eq!((c.set_system_proxy, c.connect_vpns_on_start), expected, "{enabled} {proxy} {windows}");
            assert!(c.always_on);
            assert_eq!(c.enabled, enabled, "kept for Simple mode");
            assert!(c.wants_routed_vpns(windows) == enabled, "same VPNs at launch as before");
            assert!(c.clone().for_mode(false, windows) == c, "migrates once");
        }
    }

    #[test]
    fn simple_mode_keeps_its_config() {
        for (enabled, proxy) in [(false, false), (false, true), (true, true)] {
            let before = old(enabled, proxy);
            assert!(before.clone().for_mode(true, true) == before);
        }
    }

    #[test]
    fn leaving_simple_mode_does_not_turn_the_proxy_on() {
        // Internal network was used, then switched off: the proxy choice stays saved.
        let simple = old(false, true).for_mode(true, true);
        assert!(!simple.for_mode(false, true).set_system_proxy);
        // Full, then Simple with the network on, then Full again.
        let mut c = RouterConfig::default().for_mode(true, true);
        c.enabled = true;
        c.set_system_proxy = true;
        assert!(c.for_mode(false, true).set_system_proxy);
    }

    #[test]
    fn one_switch_never_uses_both_ways() {
        for (on, service) in [(false, false), (false, true), (true, false), (true, true)] {
            for before in [RouterConfig::default(), RouterConfig { tun: true, set_system_proxy: true, ..RouterConfig::default() }] {
                let c = before.with_switch(on, service);
                assert_eq!((c.switched_on(), c.enabled, c.tun, c.set_system_proxy), (on, on, on && service, on && !service));
            }
        }
    }

    #[test]
    fn the_switch_follows_into_simple_mode_and_back() {
        let on = RouterConfig::default().with_switch(true, true);
        let mut c = on.clone().for_mode(true, true);
        // Simple mode reads these two.
        assert!(c.enabled && c.set_system_proxy);
        assert!(c.clone().for_mode(false, true).switched_on());
        c.enabled = false;
        assert!(!c.for_mode(false, true).switched_on());
        let file = on.portable();
        assert!(file.set_system_proxy && file.enabled && !file.tun);
    }

    #[test]
    fn fresh_install_changes_nothing_on_the_machine() {
        let c = RouterConfig::default();
        assert!(c.clone().for_mode(false, true) == c);
        assert!(!c.set_system_proxy && !c.tun && !c.wants_routed_vpns(true));
        let c = RouterConfig { tun: true, ..c };
        assert!(c.wants_routed_vpns(true) && !c.wants_routed_vpns(false));
    }
}
