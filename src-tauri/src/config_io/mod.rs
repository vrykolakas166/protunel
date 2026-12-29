//! Export and import of the whole app configuration as one JSON file.
//!
//! Everything except the secrets travels in the clear — hosts, ports,
//! usernames, forwards, router rules, settings. SSH passwords and key
//! passphrases live in the Windows Credential Manager and are only included
//! when the user supplies a passphrase, sealed in their own block so the rest of
//! the file stays readable and diffable.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::db::{AuthMethod, Db, PortForward, Tunnel};
use crate::router::rules::{RouterRule, RuleAction};
use crate::secrets;
use crate::settings::{RouterConfig, Settings};
use crate::ssh::known_hosts::TrustedKey;
use crate::AppState;

mod plan;
mod seal;
pub use seal::{open, seal, SealedSecrets};
use plan::{remap_rules, tunnel_choice, remap_jump};

const FORMAT: &str = "protunel-config";
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigBundle {
    pub format: String,
    pub version: u32,
    pub exported_at: u64,
    pub app_version: String,
    pub tunnels: Vec<Tunnel>,
    pub router_config: RouterConfig,
    pub router_rules: Vec<RouterRule>,
    pub settings: Settings,
    pub known_hosts: Vec<(String, TrustedKey)>,
    /// Absent entirely when the export was made without a passphrase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<SealedSecrets>,
    /// "simple" when the exporter asked the file to open protunel in Simple
    /// mode (an administrator setting up a tester's machine). Independent of the
    /// settings section, so it doesn't drag the exporter's theme along.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_mode: Option<String>,
    /// VPN plugins the config uses, installed from the library on import.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugins: Vec<PluginExport>,
    /// Which of the parts that replace the importer's own were exported: left out,
    /// they are still written, as defaults. Absent in files from before 0.15.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub included: Option<Included>,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct Included {
    pub router: bool,
    pub settings: bool,
}

impl ConfigBundle {
    /// What an import may replace. An older file does not say: there, a part that
    /// holds nothing but defaults was left out, and must not wipe anyone's own.
    fn included(&self) -> Included {
        self.included.unwrap_or_else(|| Included {
            router: !self.router_rules.is_empty() || self.router_config != RouterConfig::default(),
            settings: serde_json::to_value(&self.settings).ok() != serde_json::to_value(Settings::default()).ok(),
        })
    }
}

/// A plugin in a config file, and the VPNs exported with it as skeletons.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginExport {
    pub id: String,
    #[serde(default)]
    pub vpns: Vec<VpnSkeleton>,
}

/// What everyone at a site shares about one VPN: its name and the plugin's
/// `scope: "shared"` fields. Never a secret, a personal field or a profile;
/// each person adds their own part after import.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct VpnSkeleton {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub shared: serde_json::Map<String, serde_json::Value>,
}

/// One installed plugin on the export screen.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginExportChoice {
    pub id: String,
    /// Also its VPNs (shared fields only) and the router rules to them.
    pub include_vpns: bool,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Which parts of the config to write. Mirrors `ImportSections` so the export
/// and import screens offer the same granularity.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSections {
    pub tunnels: bool,
    /// Ids to include when `tunnels` is true. Empty means none, not "all" —
    /// the frontend always sends the checked set explicitly.
    pub tunnel_ids: Vec<Uuid>,
    pub router: bool,
    pub settings: bool,
    pub known_hosts: bool,
    /// Ask the importing machine to switch to Simple mode.
    #[serde(default)]
    pub simple_mode: bool,
    #[serde(default)]
    pub plugins: Vec<PluginExportChoice>,
}

/// The plugins section of an export. Shared fields come from the exporter's
/// installed manifest; a VPN whose plugin is missing goes with its name only.
fn export_plugins(state: &AppState, choices: &[PluginExportChoice]) -> Result<Vec<PluginExport>, String> {
    let installed = crate::vpn::plugins::installed(&state.plugins_dir);
    let vpns = state.db.list_vpns().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for choice in choices {
        let mut export = PluginExport { id: choice.id.clone(), vpns: Vec::new() };
        if choice.include_vpns {
            let shared_fields: Vec<String> = installed
                .get(&choice.id)
                .and_then(|p| p.manifest.config_fields.clone())
                .unwrap_or_default()
                .into_iter()
                .filter(|f| f.is_shared())
                .filter(|f| f.name != "profileRoutes")
                .map(|f| f.name)
                .collect();
            for v in vpns.iter().filter(|v| v.plugin_id == choice.id) {
                let shared = shared_fields
                    .iter()
                    .filter_map(|name| Some((name.clone(), v.config.get(name)?.clone())))
                    .collect();
                export.vpns.push(VpnSkeleton {
                    id: v.id,
                    name: v.name.clone(),
                    group: v.group.clone(),
                    shared,
                });
            }
        }
        out.push(export);
    }
    Ok(out)
}

/// Rules to VPNs travel only with their VPN's skeleton: on another machine
/// any other VPN id points at nothing.
fn exportable_rules(rules: Vec<RouterRule>, plugins: &[PluginExport]) -> Vec<RouterRule> {
    let exported: std::collections::HashSet<Uuid> =
        plugins.iter().flat_map(|p| p.vpns.iter().map(|v| v.id)).collect();
    rules
        .into_iter()
        .filter(|r| r.action != RuleAction::Vpn || r.target_vpn_id.is_some_and(|id| exported.contains(&id)))
        .collect()
}

fn build_bundle(
    app: &AppHandle,
    state: &AppState,
    passphrase: Option<&str>,
    sections: &ExportSections,
) -> Result<ConfigBundle, String> {
    let tunnels: Vec<Tunnel> = if sections.tunnels {
        let ids: std::collections::HashSet<Uuid> = sections.tunnel_ids.iter().copied().collect();
        state
            .db
            .list()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|t| ids.contains(&t.id))
            .collect()
    } else {
        Vec::new()
    };

    // Scoped to the tunnels actually being exported, so narrowing the tunnel
    // selection also narrows which secrets leave the machine.
    let secrets = match passphrase {
        None => None,
        Some(passphrase) => {
            let mut map: HashMap<String, String> = HashMap::new();
            for tunnel in &tunnels {
                if let Ok(Some(secret)) = secrets::get_secret(tunnel.id) {
                    map.insert(tunnel.id.to_string(), secret);
                }
            }
            let mut json = serde_json::to_vec(&map).map_err(|e| e.to_string())?;
            let sealed = seal(&json, passphrase)?;
            json.zeroize();
            Some(sealed)
        }
    };

    let plugins = export_plugins(state, &sections.plugins)?;

    Ok(ConfigBundle {
        format: FORMAT.to_string(),
        version: VERSION,
        exported_at: now_secs(),
        app_version: app.package_info().version.to_string(),
        tunnels,
        router_config: if sections.router {
            state.router.config().portable()
        } else {
            RouterConfig::default()
        },
        router_rules: if sections.router {
            exportable_rules(crate::networks::rules_in_use(&state.db, &state.router.config()).map_err(|e| e.to_string())?, &plugins)
        } else {
            Vec::new()
        },
        settings: if sections.settings {
            state.settings.get()
        } else {
            Settings::default()
        },
        known_hosts: if sections.known_hosts {
            state.known_hosts.list()
        } else {
            Vec::new()
        },
        secrets,
        ui_mode: sections.simple_mode.then(|| "simple".to_string()),
        plugins,
        included: Some(Included { router: sections.router, settings: sections.settings }),
    })
}

fn read_bundle(path: &str) -> Result<ConfigBundle, String> {
    let data = std::fs::read_to_string(path).map_err(|e| format!("cannot read file: {e}"))?;
    parse_bundle(&data)
}

fn parse_bundle(data: &str) -> Result<ConfigBundle, String> {
    let bundle: ConfigBundle =
        serde_json::from_str(data).map_err(|e| format!("not a valid config file: {e}"))?;
    if bundle.format != FORMAT {
        return Err("not-a-config".to_string());
    }
    if bundle.version > VERSION {
        return Err(format!(
            "file was written by a newer version (format v{}, this build understands v{VERSION})",
            bundle.version
        ));
    }
    Ok(bundle)
}

/// Writes the config to a user-chosen file. `passphrase` of `None` omits the
/// secrets block entirely rather than writing it unprotected.
#[tauri::command]
pub async fn export_config(
    app: AppHandle,
    state: State<'_, AppState>,
    passphrase: Option<String>,
    sections: ExportSections,
) -> Result<Option<String>, String> {
    let passphrase = passphrase.filter(|p| !p.is_empty());
    let bundle = build_bundle(&app, &state, passphrase.as_deref(), &sections)?;
    let json = serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())?;

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter(crate::i18n::t(&app, crate::i18n::Text::FilterConfig), &["json"])
        .set_file_name("protunel-config.json")
        .save_file(move |path| {
            let _ = tx.send(path);
        });

    let Some(path) = rx.await.map_err(|_| "file dialog closed".to_string())? else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| format!("unusable path: {e}"))?;
    std::fs::write(&path, json).map_err(|e| format!("cannot write file: {e}"))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

#[tauri::command]
pub async fn pick_import_file(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter(crate::i18n::t(&app, crate::i18n::Text::FilterConfig), &["json"])
        .pick_file(move |path| {
            let _ = tx.send(path);
        });

    let Some(path) = rx.await.map_err(|_| "file dialog closed".to_string())? else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| format!("unusable path: {e}"))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

/// What importing `id` would do to the current config.
#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TunnelDisposition {
    New,
    /// Same id as an existing tunnel — the same tunnel, updated in place.
    Overwrite,
    /// Different id but the same name, so the user has to say which they meant.
    NameConflict,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelPreview {
    pub id: Uuid,
    pub name: String,
    pub host: String,
    pub disposition: TunnelDisposition,
    /// The tunnel's private-key path, when that file does not exist on this
    /// machine. Only the path is exported, never the key, so a bundle moved
    /// between machines (or from Windows to Linux) can't connect until the
    /// user copies the key over and fixes the path.
    pub missing_key_path: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub app_version: String,
    pub exported_at: u64,
    pub tunnels: Vec<TunnelPreview>,
    pub router_rule_count: usize,
    pub current_router_rule_count: usize,
    pub known_host_count: usize,
    pub has_secrets: bool,
    /// True once a passphrase has actually decrypted the block.
    pub secrets_unlocked: bool,
    pub secret_count: usize,
    /// The UI mode the file asks for, if any (see `ConfigBundle::ui_mode`).
    pub ui_mode: Option<String>,
    pub plugins: Vec<PluginPreview>,
    /// The parts that replace the importer's own, when the file has them.
    pub included: Included,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPreview {
    pub id: String,
    pub vpn_names: Vec<String>,
    /// Already on this machine; otherwise import installs it from the library.
    pub installed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSections {
    pub tunnels: bool,
    pub router: bool,
    pub settings: bool,
    pub known_hosts: bool,
    pub secrets: bool,
    /// Apply the file's `ui_mode`.
    #[serde(default)]
    pub ui_mode: bool,
    /// On a same-name/different-id collision: replace the existing tunnel, or
    /// bring the imported one in alongside it under a new id.
    pub overwrite_name_conflicts: bool,
    /// Install the file's plugins and create its VPN skeletons.
    #[serde(default)]
    pub plugins: bool,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub tunnels_added: usize,
    pub tunnels_updated: usize,
    pub rules_replaced: usize,
    pub secrets_restored: usize,
    pub known_hosts_added: usize,
    pub plugins_installed: Vec<String>,
    /// Plugins that could not be installed, with why.
    pub plugin_errors: Vec<String>,
    pub vpns_added: usize,
}

fn decrypt_secrets(
    bundle: &ConfigBundle,
    passphrase: Option<&str>,
) -> Result<Option<HashMap<String, String>>, String> {
    let (Some(sealed), Some(passphrase)) = (&bundle.secrets, passphrase) else {
        return Ok(None);
    };
    if passphrase.is_empty() {
        return Ok(None);
    }
    let mut plaintext = open(sealed, passphrase)?;
    let map: HashMap<String, String> =
        serde_json::from_slice(&plaintext).map_err(|_| "corrupt secrets block".to_string())?;
    plaintext.zeroize();
    Ok(Some(map))
}

#[tauri::command]
pub async fn preview_import(
    state: State<'_, AppState>,
    path: String,
    passphrase: Option<String>,
) -> Result<ImportPreview, String> {
    let bundle = read_bundle(&path)?;
    let existing = state.db.list().map_err(|e| e.to_string())?;

    let tunnels = bundle
        .tunnels
        .iter()
        .map(|t| TunnelPreview {
            id: t.id,
            name: t.name.clone(),
            host: t.host.clone(),
            disposition: if existing.iter().any(|e| e.id == t.id) {
                TunnelDisposition::Overwrite
            } else if existing.iter().any(|e| e.name == t.name) {
                TunnelDisposition::NameConflict
            } else {
                TunnelDisposition::New
            },
            missing_key_path: match &t.auth {
                AuthMethod::PrivateKey { path } if !std::path::Path::new(path).is_file() => {
                    Some(path.clone())
                }
                _ => None,
            },
        })
        .collect();

    // A wrong passphrase must not fail the whole preview — the user should still
    // see what else is in the file while they retype it.
    let secrets = decrypt_secrets(&bundle, passphrase.as_deref()).ok().flatten();

    let included = bundle.included();
    Ok(ImportPreview {
        included,
        app_version: bundle.app_version,
        exported_at: bundle.exported_at,
        tunnels,
        router_rule_count: bundle.router_rules.len(),
        current_router_rule_count: crate::networks::rules_in_use(&state.db, &state.router.config())
            .map(|r| r.len())
            .unwrap_or(0),
        known_host_count: bundle.known_hosts.len(),
        has_secrets: bundle.secrets.is_some(),
        secrets_unlocked: secrets.is_some(),
        secret_count: secrets.map(|s| s.len()).unwrap_or(0),
        ui_mode: bundle.ui_mode,
        plugins: {
            let installed = crate::vpn::plugins::installed(&state.plugins_dir);
            bundle
                .plugins
                .iter()
                .map(|p| PluginPreview {
                    id: p.id.clone(),
                    vpn_names: p.vpns.iter().map(|v| v.name.clone()).collect(),
                    installed: installed.contains_key(&p.id),
                })
                .collect()
        },
    })
}

/// The tunnel half of `apply_import`, split out so it can be tested against a
/// plain `Db`. Returns the file-id to final-id map.
fn import_tunnels(
    db: &Db,
    tunnels: &[Tunnel],
    overwrite_name_conflicts: bool,
    result: &mut ImportResult,
) -> Result<HashMap<Uuid, Uuid>, String> {
    let mut id_map: HashMap<Uuid, Uuid> = HashMap::new();
    let existing = db.list().map_err(|e| e.to_string())?;
    for imported in tunnels {
        let same_id = existing.iter().find(|e| e.id == imported.id);
        let same_name = existing.iter().find(|e| e.name == imported.name);

        let choice = tunnel_choice(imported, same_id, same_name, overwrite_name_conflicts);
        let target_id = choice.id.unwrap_or_else(Uuid::new_v4);
        let is_update = choice.is_update;
        let mut tunnel = imported.clone();
        tunnel.id = target_id;
        tunnel.name = choice.name;
        tunnel.forwards = Vec::new();

        if is_update {
            db.update(&tunnel).map_err(|e| e.to_string())?;
            db.set_bookmarks(tunnel.id, &tunnel.bookmarks).map_err(|e| e.to_string())?;
            result.tunnels_updated += 1;
        } else {
            db.insert(&tunnel).map_err(|e| e.to_string())?;
            result.tunnels_added += 1;
        }

        // Forwards always get fresh ids: importing a copy would otherwise
        // collide with the original's rows on the primary key.
        let forwards: Vec<PortForward> = imported
            .forwards
            .iter()
            .map(|f| PortForward {
                id: Uuid::new_v4(),
                tunnel_id: target_id,
                remote_host: f.remote_host.clone(),
                remote_port: f.remote_port,
                local_port: f.local_port,
            })
            .collect();
        db.replace_forwards(target_id, &forwards)
            .map_err(|e| e.to_string())?;

        id_map.insert(imported.id, target_id);
    }

    // Second pass, once every row has its final id: a jump host imported
    // under a new id (a name conflict made it a copy) must take its
    // children with it, or they keep pointing at the original.
    for imported in tunnels {
        let Some((target_id, jump_target)) = remap_jump(imported, &id_map) else { continue };
        if let Some(mut tunnel) = db.get(target_id).map_err(|e| e.to_string())? {
            tunnel.jump_tunnel_id = Some(jump_target);
            db.update(&tunnel).map_err(|e| e.to_string())?;
        }
    }
    Ok(id_map)
}

/// Installs missing plugins and creates each VPN skeleton, marked as needing
/// the person's own details. A skeleton whose name a VPN of the same plugin
/// already has maps onto that VPN instead of a duplicate. VPN ids go through
/// `id_map` like tunnel ids, so the file's rules follow.
async fn import_plugins(
    app: &AppHandle,
    state: &AppState,
    plugins: &[PluginExport],
    id_map: &mut HashMap<Uuid, Uuid>,
    result: &mut ImportResult,
) {
    let existing = state.db.list_vpns().unwrap_or_default();
    for p in plugins {
        let installed = crate::vpn::plugins::installed(&state.plugins_dir);
        if !installed.contains_key(&p.id) {
            match crate::vpn::plugins::run_install_job(app.clone(), p.id.clone()).await {
                Ok(_) => result.plugins_installed.push(p.id.clone()),
                Err(e) => result.plugin_errors.push(format!("{}: {e}", p.id)),
            }
        }
        for skel in &p.vpns {
            if let Some(same) = existing.iter().find(|v| v.plugin_id == p.id && v.name == skel.name) {
                id_map.insert(skel.id, same.id);
                continue;
            }
            let vpn = crate::db::VpnConnection {
                id: Uuid::new_v4(),
                name: skel.name.clone(),
                plugin_id: p.id.clone(),
                config: serde_json::Value::Object(skel.shared.clone()),
                group: skel.group.clone(),
                ready: false,
                dns_servers: Vec::new(),
                networks: Vec::new(),
                manual_on: false,
            };
            if state.db.insert_vpn(&vpn).is_ok() {
                id_map.insert(skel.id, vpn.id);
                result.vpns_added += 1;
            }
        }
    }
}

#[tauri::command]
pub async fn apply_import(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    passphrase: Option<String>,
    sections: ImportSections,
) -> Result<ImportResult, String> {
    let bundle = read_bundle(&path)?;
    let mut result = ImportResult::default();

    // Decrypt before writing anything: a wrong passphrase should abort the whole
    // import, not leave tunnels imported with no credentials.
    // Asking for secrets without a passphrase used to skip them silently, which
    // left imported tunnels unable to connect with no hint why. Skipping has to
    // be explicit (`sections.secrets = false`).
    let secret_map = if sections.secrets {
        if bundle.secrets.is_some() && passphrase.as_deref().unwrap_or("").is_empty() {
            return Err("passphrase required to restore secrets".to_string());
        }
        decrypt_secrets(&bundle, passphrase.as_deref())?
    } else {
        None
    };

    // Maps each id in the file to the id it ended up under, so router rules
    // never point at a tunnel that does not exist.
    let mut id_map: HashMap<Uuid, Uuid> = HashMap::new();

    if sections.tunnels {
        id_map = import_tunnels(
            &state.db,
            &bundle.tunnels,
            sections.overwrite_name_conflicts,
            &mut result,
        )?;
    }

    if let Some(map) = secret_map {
        for (id, secret) in map {
            let Ok(original) = Uuid::parse_str(&id) else {
                continue;
            };
            // Only restore secrets for tunnels this import actually brought in.
            let target = id_map.get(&original).copied().unwrap_or(original);
            if secrets::set_secret(target, &secret).is_ok() {
                result.secrets_restored += 1;
            }
        }
    }

    if sections.plugins {
        import_plugins(&app, &state, &bundle.plugins, &mut id_map, &mut result).await;
        if result.vpns_added > 0 || !result.plugins_installed.is_empty() {
            let _ = app.emit(crate::events::VPNS_CHANGED_EVENT, ());
        }
    }

    let included = bundle.included();
    if sections.router && included.router {
        let rules = remap_rules(&bundle.router_rules, &id_map);
        result.rules_replaced = rules.len();
        let current = state.router.config();
        // Not the exporter's flag: it says what this machine's lists hold. `tun`
        // likewise, and `fit_router_config` settles how the switch works here.
        let mut config = crate::settings::RouterConfig {
            networks: current.networks,
            tun: current.tun,
            ..bundle.router_config.clone()
        };
        if current.networks {
            let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
            crate::networks::take_over(&dir, &state.db, rules, &bundle.router_config, false)?;
            config = config.on_networks();
        } else {
            state.db.replace_router_rules(&rules).map_err(|e| e.to_string())?;
        }
        state.router.store.update(config)?;
        crate::networks::changed(&app);
        crate::access::fit_router_config(&app);
        // A busy port is the router's status to show, not a failed import: the
        // rest of the file still has to go in.
        if let Err(e) = crate::router::apply_change(&app, true).await {
            log::warn!("router after import: {e}");
        }
    }

    if sections.settings && included.settings {
        // The mode belongs to the person, not the file: only `ui_mode` below
        // (an explicit choice by the exporter) changes it.
        let settings = state.settings.try_modify(|current| {
            let settings = Settings {
                ui_mode: current.ui_mode.clone(),
                ..bundle.settings.clone()
            };
            crate::commands::sync_autostart(&app, settings.autostart_enabled)?;
            Ok(settings)
        })?;
        let _ = app.emit(crate::events::SETTINGS_CHANGED_EVENT, &settings);
    }

    if sections.known_hosts {
        result.known_hosts_added = state.known_hosts.merge(bundle.known_hosts.clone());
    }

    // After the settings section, which would otherwise put the exporter's mode back.
    if let (true, Some(mode)) = (
        sections.ui_mode,
        &crate::settings::normalize_ui_mode(bundle.ui_mode.clone()),
    ) {
        let was_simple = crate::access::is_simple(&app);
        let settings = state.settings.modify(|settings| settings.ui_mode = Some(mode.clone()))?;
        let _ = app.emit(crate::events::SETTINGS_CHANGED_EVENT, &settings);
        if was_simple != crate::access::is_simple(&app) {
            crate::access::mode_changed(&app).await;
        }
        crate::tray::rebuild_menu(&app);
    }

    crate::commands::tunnels_changed(&app);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_without_a_passphrase_serializes_no_secrets_key() {
        let bundle = ConfigBundle {
            format: FORMAT.to_string(),
            version: VERSION,
            exported_at: 0,
            app_version: "0.0.0".to_string(),
            tunnels: Vec::new(),
            router_config: RouterConfig::default(),
            router_rules: Vec::new(),
            settings: Settings::default(),
            known_hosts: Vec::new(),
            secrets: None,
            ui_mode: None,
            plugins: Vec::new(),
            included: None,
        };
        let json = serde_json::to_string(&bundle).unwrap();
        assert!(!json.contains("secrets"), "{json}");
    }
}

/// The pure parts of `apply_import` against a real in-memory `Db`. Not covered
/// (needs an `AppHandle`): the secret vault write, router restart, settings
/// sync, autostart and tray rebuild.
#[cfg(test)]
mod import_tests {
    use super::*;
    use crate::router::rules::{RuleAction, RuleKind};
    use crate::ssh::known_hosts::KnownHosts;
    use std::path::Path;

    fn mem_db() -> Db {
        Db::open(Path::new(":memory:")).unwrap()
    }

    fn tunnel(name: &str, jump: Option<Uuid>) -> Tunnel {
        let id = Uuid::new_v4();
        Tunnel {
            id,
            name: name.to_string(),
            host: format!("{name}.example.com"),
            port: 22,
            username: "root".to_string(),
            auth: AuthMethod::Agent,
            local_socks_port: 1080,
            auto_connect: false,
            forwards: vec![PortForward {
                id: Uuid::new_v4(),
                tunnel_id: id,
                remote_host: "127.0.0.1".to_string(),
                remote_port: 5432,
                local_port: 15432,
            }],
            jump_tunnel_id: jump,
            socks_enabled: true,
            group: None,
            bookmarks: Vec::new(),
        }
    }

    /// bastion <- app <- inner
    fn chain() -> Vec<Tunnel> {
        let bastion = tunnel("bastion", None);
        let app = tunnel("app", Some(bastion.id));
        let inner = tunnel("inner", Some(app.id));
        vec![bastion, app, inner]
    }

    fn by_name(db: &Db, name: &str) -> Tunnel {
        db.list()
            .unwrap()
            .into_iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("no tunnel {name}"))
    }

    fn import(db: &Db, tunnels: &[Tunnel], overwrite: bool) -> (HashMap<Uuid, Uuid>, ImportResult) {
        let mut result = ImportResult::default();
        let map = import_tunnels(db, tunnels, overwrite, &mut result).unwrap();
        (map, result)
    }

    fn rule(target: Option<Uuid>) -> RouterRule {
        RouterRule {
            id: Uuid::new_v4(),
            position: 0,
            enabled: true,
            kind: RuleKind::HostWildcard,
            pattern: "*.corp".to_string(),
            port: None,
            action: RuleAction::Tunnel,
            target_tunnel_id: target,
            target_vpn_id: None,
        }
    }

    fn bundle_json(format: &str, version: u32) -> String {
        serde_json::to_string(&ConfigBundle {
            format: format.to_string(),
            version,
            exported_at: 0,
            app_version: "test".to_string(),
            tunnels: Vec::new(),
            router_config: RouterConfig::default(),
            router_rules: Vec::new(),
            settings: Settings::default(),
            known_hosts: Vec::new(),
            secrets: None,
            ui_mode: None,
            plugins: Vec::new(),
            included: None,
        })
        .unwrap()
    }

    #[test]
    fn pure_plan_copies_name_conflicts_and_remaps_jump_children() {
        let imported = chain();
        let existing = tunnel("bastion", None);
        let choice = tunnel_choice(&imported[0], None, Some(&existing), false);
        assert_eq!(choice.id, None);
        assert_eq!(choice.name, "bastion (imported)");
        assert!(!choice.is_update);
        let copy_id = Uuid::new_v4();
        let map = HashMap::from([
            (imported[0].id, copy_id),
            (imported[1].id, imported[1].id),
        ]);
        assert_eq!(remap_jump(&imported[1], &map), Some((imported[1].id, copy_id)));
        assert_eq!(remap_jump(&imported[2], &map), None);
        let rules = remap_rules(&[rule(Some(imported[0].id))], &map);
        assert_eq!(rules[0].target_tunnel_id, Some(copy_id));
    }

    #[test]
    fn a_part_left_out_of_a_file_replaces_nothing() {
        let mut bundle = parse_bundle(&bundle_json(FORMAT, VERSION)).unwrap();
        // An older file does not say what it holds.
        assert!(!bundle.included().router && !bundle.included().settings);
        bundle.router_rules = vec![rule(None)];
        bundle.settings.tour_completed = !bundle.settings.tour_completed;
        assert!(bundle.included().router && bundle.included().settings);
        // An empty list chosen on purpose still counts.
        bundle.router_rules.clear();
        bundle.included = Some(Included { router: true, settings: false });
        assert!(bundle.included().router && !bundle.included().settings);
    }

    #[test]
    fn parse_bundle_accepts_current_and_refuses_newer_or_foreign() {
        assert!(parse_bundle(&bundle_json(FORMAT, VERSION)).is_ok());
        let newer = parse_bundle(&bundle_json(FORMAT, VERSION + 1)).err().unwrap();
        assert!(newer.contains("newer version"), "{newer}");
        let foreign = parse_bundle(&bundle_json("something-else", VERSION)).err().unwrap();
        assert!(foreign == "not-a-config", "{foreign}");
        let junk = parse_bundle("{}").err().unwrap();
        assert!(junk.contains("not a valid config file"), "{junk}");
    }

    #[test]
    fn import_into_empty_db_keeps_ids_chain_and_gives_forwards_fresh_ids() {
        let tunnels = chain();
        let db = mem_db();
        let (map, result) = import(&db, &tunnels, false);
        assert_eq!((result.tunnels_added, result.tunnels_updated), (3, 0));
        for t in &tunnels {
            assert_eq!(map[&t.id], t.id, "no conflict: ids unchanged");
        }
        let bastion = by_name(&db, "bastion");
        let app = by_name(&db, "app");
        assert_eq!(app.jump_tunnel_id, Some(bastion.id));
        assert_eq!(by_name(&db, "inner").jump_tunnel_id, Some(app.id));

        assert_eq!(app.forwards.len(), 1);
        let f = &app.forwards[0];
        assert_ne!(f.id, tunnels[1].forwards[0].id, "forward id must be fresh");
        assert_eq!(f.tunnel_id, app.id);
        assert_eq!((f.remote_port, f.local_port), (5432, 15432));
    }

    #[test]
    fn name_conflict_import_makes_a_copy_and_moves_children() {
        let tunnels = chain();
        let db = mem_db();
        let mut existing = tunnel("bastion", None);
        existing.forwards.clear();
        db.insert(&existing).unwrap();

        let (map, result) = import(&db, &tunnels, false);
        assert_eq!((result.tunnels_added, result.tunnels_updated), (3, 0));
        let copy_id = map[&tunnels[0].id];
        assert_ne!(copy_id, tunnels[0].id);
        assert_ne!(copy_id, existing.id);
        assert_eq!(db.get(copy_id).unwrap().unwrap().name, "bastion (imported)");
        assert_eq!(db.get(existing.id).unwrap().unwrap().name, "bastion");

        let app = by_name(&db, "app");
        assert_eq!(app.jump_tunnel_id, Some(copy_id), "child follows the copy");
        assert_eq!(by_name(&db, "inner").jump_tunnel_id, Some(app.id));
    }

    #[test]
    fn overwrite_name_conflicts_updates_in_place() {
        let tunnels = chain();
        let db = mem_db();
        let mut existing = tunnel("bastion", None);
        existing.host = "stale.example.com".into();
        existing.forwards.clear();
        db.insert(&existing).unwrap();

        let (map, result) = import(&db, &tunnels, true);
        assert_eq!((result.tunnels_added, result.tunnels_updated), (2, 1));
        assert_eq!(map[&tunnels[0].id], existing.id, "mapped onto the existing row");
        assert_eq!(db.list().unwrap().len(), 3);
        assert_eq!(db.get(existing.id).unwrap().unwrap().host, "bastion.example.com");
        assert_eq!(by_name(&db, "app").jump_tunnel_id, Some(existing.id));
    }

    #[test]
    fn reimporting_updates_and_does_not_duplicate_forwards() {
        let tunnels = chain();
        let db = mem_db();
        import(&db, &tunnels, false);
        let (map, result) = import(&db, &tunnels, false);
        assert_eq!((result.tunnels_added, result.tunnels_updated), (0, 3));
        for t in &tunnels {
            assert_eq!(map[&t.id], t.id);
        }
        assert_eq!(db.list().unwrap().len(), 3);
        assert_eq!(by_name(&db, "app").forwards.len(), 1, "forwards replaced, not appended");
        assert_eq!(by_name(&db, "app").jump_tunnel_id, Some(tunnels[0].id));
    }

    #[test]
    fn remap_rules_follows_the_id_map_and_leaves_unknown_targets() {
        let old = Uuid::new_v4();
        let new = Uuid::new_v4();
        let stranger = Uuid::new_v4();
        let rules = vec![rule(Some(old)), rule(Some(stranger)), rule(None)];
        let map = HashMap::from([(old, new)]);
        let out = remap_rules(&rules, &map);
        assert_eq!(out[0].target_tunnel_id, Some(new));
        assert_eq!(out[1].target_tunnel_id, Some(stranger));
        assert_eq!(out[2].target_tunnel_id, None);
    }

    #[test]
    fn vpn_rules_follow_their_skeleton_or_come_in_off() {
        let (kept, other, made) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let vpn_rule = |id: Uuid| RouterRule {
            action: RuleAction::Vpn,
            target_tunnel_id: None,
            target_vpn_id: Some(id),
            ..rule(None)
        };
        let plugins = vec![PluginExport {
            id: "demo".into(),
            vpns: vec![VpnSkeleton { id: kept, name: "site".into(), group: None, shared: Default::default() }],
        }];
        let out = exportable_rules(vec![vpn_rule(kept), vpn_rule(other), rule(None)], &plugins);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].target_vpn_id, Some(kept));

        let map = HashMap::from([(kept, made)]);
        let imported = remap_rules(&[vpn_rule(kept), vpn_rule(other)], &map);
        assert_eq!(imported[0].target_vpn_id, Some(made));
        assert!(imported[0].enabled);
        assert_eq!(imported[1].target_vpn_id, None);
        assert!(!imported[1].enabled);
    }

    struct TempFile(std::path::PathBuf);
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn key(k: &str) -> TrustedKey {
        TrustedKey {
            openssh_key: k.to_string(),
            fingerprint: "SHA256:x".to_string(),
            algorithm: "ssh-ed25519".to_string(),
            trusted_at: 0,
        }
    }

    #[test]
    fn known_hosts_merge_keeps_the_existing_key() {
        let path = std::env::temp_dir().join(format!("protunel-known-{}.json", Uuid::new_v4()));
        let _guard = TempFile(path.clone());
        let known = KnownHosts::load(path);
        known.trust("a:22", "ssh-ed25519 LOCAL", "SHA256:local", "ssh-ed25519");

        let incoming = vec![
            ("a:22".to_string(), key("ssh-ed25519 OTHER")),
            ("b:22".to_string(), key("ssh-ed25519 NEW")),
        ];
        assert_eq!(known.merge(incoming.clone()), 1, "only the unknown host is added");
        assert_eq!(known.openssh_key("a:22").as_deref(), Some("ssh-ed25519 LOCAL"));
        assert_eq!(known.openssh_key("b:22").as_deref(), Some("ssh-ed25519 NEW"));
        assert_eq!(known.merge(incoming), 0);
    }
}
