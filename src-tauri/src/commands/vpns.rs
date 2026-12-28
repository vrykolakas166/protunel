//! VPN connections and the plugins that run them (`vpn/`).

use std::path::PathBuf;

use std::collections::{BTreeMap, HashSet};

use protunel_plugin::{FieldTarget, ManifestConfigField, ParseResult, ParseSuccess, PromptFieldKind};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

use crate::db::{Db, Tunnel, VpnConnection};
use crate::events::{VpnStatusEvent, VPNS_CHANGED_EVENT};
use crate::router::rules::{RuleAction, RuleKind, RouterRule};
use crate::networks::{Entry, Network, Route};
use crate::vpn::{self, plugins};
use crate::vpn_secrets::{self, KeyStore, OsVault, VpnSecrets};
use crate::AppState;

fn store_replacement(db: &Db, vault: &dyn KeyStore, vpn: &VpnConnection,
    remove: &[Uuid], add: &[RouterRule], secrets: &VpnSecrets) -> Result<Vec<RouterRule>, String> {
    let previous = vpn_secrets::get(db, vault, vpn.id).map_err(|e| e.to_string())?;
    vpn_secrets::put(db, vault, vpn.id, secrets).map_err(|e| e.to_string())?;
    match db.replace_vpn_profile(vpn, remove, add) {
        Ok(rules) => Ok(rules),
        Err(error) => {
            let restore = match previous {
                Some(ref old) => vpn_secrets::put(db, vault, vpn.id, old),
                None => vpn_secrets::delete(db, vault, vpn.id),
            };
            match restore {
                Ok(()) => Err(error.to_string()),
                Err(restore_error) => Err(format!("{error}; restoring VPN secrets failed: {restore_error}")),
            }
        }
    }
}

fn vpns_changed(app: &AppHandle) {
    let _ = app.emit(VPNS_CHANGED_EVENT, ());
}

#[tauri::command]
pub fn list_vpns(state: State<'_, AppState>) -> Result<Vec<VpnConnection>, String> {
    state.db.list_vpns().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_vpn_statuses(state: State<'_, AppState>) -> Vec<VpnStatusEvent> {
    state.vpns.statuses()
}

fn validate_form(fields: &[ManifestConfigField], config: &BTreeMap<String, serde_json::Value>, secrets: &BTreeMap<String, String>) -> Result<(), String> {
    if config.keys().any(|key| !fields.iter().any(|f| f.target == FieldTarget::Config && f.name == *key))
        || secrets.keys().any(|key| !fields.iter().any(|f| f.target == FieldTarget::Secrets && f.name == *key)) {
        return Err("form contains an unknown field".into());
    }
    for field in fields {
        if field.required != Some(true) { continue; }
        let filled = match field.target {
            FieldTarget::Config => config.get(&field.name).is_some_and(|v| match v {
                serde_json::Value::String(s) => !s.trim().is_empty(),
                serde_json::Value::Null => false,
                _ => true,
            }),
            FieldTarget::Secrets => secrets.get(&field.name).is_some_and(|s| !s.trim().is_empty()),
        };
        if !filled { return Err(format!("{} is required", field.label)); }
    }
    Ok(())
}

#[tauri::command]
pub async fn create_vpn(app: AppHandle, state: State<'_, AppState>, plugin_id: String, name: String,
    config: BTreeMap<String, serde_json::Value>, secrets: BTreeMap<String, String>) -> Result<Option<VpnConnection>, String> {
    let plugin = plugins::installed(&state.plugins_dir).remove(&plugin_id)
        .ok_or_else(|| format!("plugin \"{plugin_id}\" is not installed"))?;
    if plugin.manifest.kind() != protunel_plugin::KIND_VPN || plugin.manifest.import.is_some() {
        return Err("this plugin cannot create a VPN from a form".into());
    }
    let fields = plugin.manifest.config_fields.unwrap_or_default();
    if fields.is_empty() { return Err("this plugin has no connection form".into()); }
    validate_form(&fields, &config, &secrets)?;
    let mut name = name.trim().to_string();
    if name.is_empty() { return Err("name cannot be empty".into()); }
    let existing_vpns = state.db.list_vpns().map_err(|e| e.to_string())?;
    let existing = existing_vpns.iter().find(|v| v.name.eq_ignore_ascii_case(&name));
    if let Some(existing) = existing {
        match ask_name_clash(&app, &existing.name, existing.plugin_id == plugin_id).await {
            NameClashChoice::Cancel => return Ok(None),
            NameClashChoice::KeepBoth => name = next_vpn_name(&name, existing_vpns.iter().map(|v| v.name.as_str())),
            NameClashChoice::Replace => {
                let mut vpn = existing.clone();
                vpn.config = serde_json::to_value(config).map_err(|e| e.to_string())?;
                vpn.ready = true;
                let was_running = state.vpns.is_running(vpn.id);
                if was_running { state.vpns.stop_and_wait(vpn.id).await?; }
                if let Err(error) = store_replacement(&state.db, &OsVault, &vpn, &[], &[], &VpnSecrets::new(secrets)) {
                    if was_running { vpn::connect(&app, &state.vpns, vpn.id); }
                    return Err(error);
                }
                vpn::clear_error(&app, &state.vpns, vpn.id);
                if was_running || (vpn.manual_on && crate::access::is_simple(&app)) {
                    vpn::connect(&app, &state.vpns, vpn.id);
                }
                vpns_changed(&app);
                return Ok(Some(vpn));
            }
        }
    }
    let vpn = VpnConnection { id: Uuid::new_v4(), name, plugin_id,
        config: serde_json::to_value(config).map_err(|e| e.to_string())?,
        group: None, ready: true, dns_servers: Vec::new(), networks: Vec::new(), manual_on: false };
    vpn_secrets::put(&state.db, &OsVault, vpn.id, &VpnSecrets::new(secrets)).map_err(|e| e.to_string())?;
    if let Err(e) = state.db.insert_vpn(&vpn) {
        let _ = vpn_secrets::delete(&state.db, &OsVault, vpn.id);
        return Err(e.to_string());
    }
    vpns_changed(&app);
    Ok(Some(vpn))
}

fn checked_identity_action(vpn: &mut VpnConnection, status: &VpnStatusEvent, trust: bool) -> Result<(), String> {
    if status.status != crate::events::TunnelStatus::Error { return Err("certificate warning is no longer current".into()); }
    let expected = if trust { "untrusted_server" } else { "server_identity_changed" };
    if status.error_code.as_deref() != Some(expected) { return Err("certificate warning is no longer current".into()); }
    let pin = status.server_identity.as_ref().filter(|i| i.kind == "pin-sha256" && i.value.starts_with("pin-sha256:"))
        .ok_or_else(|| "certificate pin is missing".to_string())?;
    let config = vpn.config.as_object_mut().ok_or_else(|| "VPN settings are invalid".to_string())?;
    if trust {
        if config.get("serverCert").and_then(|v| v.as_str()).is_some_and(|v| !v.is_empty()) { return Err("a server certificate pin is already saved".into()); }
        config.insert("serverCert".into(), serde_json::json!(pin.value));
    } else if config.remove("serverCert").is_none() {
        return Err("no saved server certificate pin".into());
    }
    Ok(())
}

#[tauri::command]
pub fn resolve_vpn_identity(app: AppHandle, state: State<'_, AppState>, id: Uuid, trust: bool) -> Result<(), String> {
    let status = state.vpns.statuses().into_iter().find(|s| s.vpn_id == id)
        .ok_or_else(|| "certificate warning is no longer current".to_string())?;
    let mut vpn = state.db.get_vpn(id).map_err(|e| e.to_string())?
        .ok_or_else(|| "this VPN no longer exists".to_string())?;
    checked_identity_action(&mut vpn, &status, trust)?;
    state.db.update_vpn(&vpn).map_err(|e| e.to_string())?;
    state.vpns.forget_status(id);
    vpns_changed(&app);
    if trust { vpn::connect(&app, &state.vpns, id); }
    Ok(())
}

#[tauri::command]
pub async fn set_simple_vpn(app: AppHandle, id: Uuid, on: bool) -> Result<(), String> {
    if !crate::access::is_simple(&app) {
        return Err("available in Simple mode only".into());
    }
    crate::access::set_vpn(&app, id, on).await
}

#[tauri::command]
pub fn connect_vpn(app: AppHandle, state: State<'_, AppState>, id: Uuid) -> Result<(), String> {
    if state.db.get_vpn(id).map_err(|e| e.to_string())?.is_none() {
        return Err("this VPN no longer exists".into());
    }
    vpn::connect(&app, &state.vpns, id);
    Ok(())
}

/// Starts over at once, instead of waiting out a try or the pause before the next.
#[tauri::command]
pub async fn reconnect_vpn(app: AppHandle, state: State<'_, AppState>, id: Uuid) -> Result<(), String> {
    if state.db.get_vpn(id).map_err(|e| e.to_string())?.is_none() {
        return Err("this VPN no longer exists".into());
    }
    state.vpns.stop_and_wait(id).await?;
    vpn::connect(&app, &state.vpns, id);
    Ok(())
}

#[tauri::command]
pub fn disconnect_vpn(state: State<'_, AppState>, id: Uuid) {
    state.vpns.stop(id);
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnDependent {
    id: Uuid,
    name: String,
}

fn depends_on_vpn(tunnel: &Tunnel, running: bool, transport: Option<Uuid>, vpn_id: Uuid) -> bool {
    running && tunnel.jump_tunnel_id.is_none() && transport == Some(vpn_id)
}

fn select_dependents(candidates: Vec<(Tunnel, bool, Option<Uuid>)>, vpn_id: Uuid) -> Vec<VpnDependent> {
    let mut dependent_ids: HashSet<Uuid> = candidates.iter()
        .filter(|(tunnel, running, transport)| depends_on_vpn(tunnel, *running, *transport, vpn_id))
        .map(|(tunnel, _, _)| tunnel.id)
        .collect();
    // A live child using a jump session also loses its path when the parent
    // stops. Include the entire running jump chain in the confirmation.
    loop {
        let before = dependent_ids.len();
        for (tunnel, running, _) in &candidates {
            if *running && tunnel.jump_tunnel_id.is_some_and(|id| dependent_ids.contains(&id)) {
                dependent_ids.insert(tunnel.id);
            }
        }
        if dependent_ids.len() == before { break; }
    }
    candidates.into_iter().filter_map(|(tunnel, _, _)| {
        dependent_ids.contains(&tunnel.id).then_some(VpnDependent { id: tunnel.id, name: tunnel.name })
    }).collect()
}

/// Uses the same VPN selection as the SSH dial, then includes running tunnels
/// whose jump chain relies on a selected tunnel.
async fn vpn_dependents(app: &AppHandle, vpn_id: Uuid) -> Result<Vec<VpnDependent>, String> {
    let state = app.state::<AppState>();
    let mut candidates = Vec::new();
    for tunnel in state.db.list().map_err(|e| e.to_string())? {
        let running = state.is_connected(tunnel.id);
        let transport = if running && tunnel.jump_tunnel_id.is_none() {
            vpn::vpn_for(app, &tunnel.host, tunnel.port).await
        } else { None };
        candidates.push((tunnel, running, transport));
    }
    Ok(select_dependents(candidates, vpn_id))
}

#[tauri::command]
pub async fn list_vpn_dependents(app: AppHandle, id: Uuid) -> Result<Vec<VpnDependent>, String> {
    vpn_dependents(&app, id).await
}

/// Called only after the webview has confirmed the displayed dependents.
/// Recheck before stopping, since a tunnel can start while the dialog is open.
#[tauri::command]
pub async fn disconnect_vpn_and_dependents(app: AppHandle, id: Uuid, simple: bool) -> Result<(), String> {
    let dependents = vpn_dependents(&app, id).await?;
    let state = app.state::<AppState>();
    for dependent in dependents { state.stop(dependent.id); }
    if simple { crate::access::set_vpn(&app, id, false).await }
    else { state.vpns.stop(id); Ok(()) }
}

#[cfg(test)]
mod dependent_tests {
    use super::*;
    use crate::db::AuthMethod;

    #[test]
    fn dependency_requires_a_running_direct_vpn_transport() {
        let vpn_id = Uuid::new_v4();
        let tunnel = Tunnel {
            id: Uuid::new_v4(), name: "example".into(), host: "192.0.2.1".into(),
            port: 22, username: "example".into(), auth: AuthMethod::Password,
            local_socks_port: 0, auto_connect: false, forwards: vec![],
            jump_tunnel_id: None, socks_enabled: false, group: None, bookmarks: vec![],
        };
        let mut jumped = tunnel.clone();
        jumped.id = Uuid::new_v4();
        jumped.name = "jumped".into();
        jumped.jump_tunnel_id = Some(tunnel.id);
        let mut unrelated = tunnel.clone();
        unrelated.id = Uuid::new_v4();
        unrelated.name = "unrelated".into();
        let listed = select_dependents(vec![
            (tunnel.clone(), true, Some(vpn_id)),
            (unrelated.clone(), false, Some(vpn_id)),
            (unrelated, true, Some(Uuid::new_v4())),
            (jumped.clone(), true, None),
        ], vpn_id);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, tunnel.id);
        assert_eq!(listed[0].name, "example");
        assert_eq!(listed[1].id, jumped.id);
    }
}

#[tauri::command]
pub fn rename_vpn(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Uuid,
    name: String,
    group: Option<String>,
) -> Result<VpnConnection, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("name cannot be empty".into());
    }
    let mut v = state
        .db
        .get_vpn(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "this VPN no longer exists".to_string())?;
    if state.db.list_vpns().map_err(|e| e.to_string())?.iter().any(|other| {
        other.id != id && other.name.to_lowercase() == name.to_lowercase()
    }) {
        return Err(format!("a VPN named \"{name}\" already exists"));
    }
    v.name = name;
    v.group = group;
    state.db.update_vpn(&v).map_err(|e| e.to_string())?;
    vpns_changed(&app);
    Ok(v)
}

#[tauri::command]
pub async fn delete_vpn(app: AppHandle, state: State<'_, AppState>, id: Uuid) -> Result<(), String> {
    state.vpns.stop(id);
    state.db.delete_vpn(id).map_err(|e| e.to_string())?;
    vpn_secrets::delete(&state.db, &OsVault, id).map_err(|e| e.to_string())?;
    state.vpns.forget(id);
    // Rules that routed to it were disabled with it.
    crate::router::apply_change(&app, false).await?;
    crate::access::vpn_removed(&app).await?;
    vpns_changed(&app);
    Ok(())
}

#[cfg(test)]
mod name_tests {
    use super::next_vpn_name;

    #[test]
    fn picks_first_free_suffix_case_insensitively() {
        let names = ["Work", "work (2)", "WORK (3)", "work (5)"];
        assert_eq!(next_vpn_name("Work", names), "Work (4)");
    }

    #[test]
    fn starts_at_two_and_uses_the_original_spelling() {
        assert_eq!(next_vpn_name("My VPN", ["my vpn"]), "My VPN (2)");
        assert_eq!(next_vpn_name("My VPN", ["other"]), "My VPN (2)");
    }
}

#[cfg(test)]
mod form_identity_tests {
    use super::*;

    #[test]
    fn form_requires_declared_nonempty_fields() {
        let fields: Vec<ManifestConfigField> = serde_json::from_value(serde_json::json!([
            {"name":"gateway","target":"config","kind":"text","label":"Gateway","required":true},
            {"name":"username","target":"config","kind":"text","label":"Username","required":true},
            {"name":"password","target":"secrets","kind":"password","label":"Password"}
        ])).unwrap();
        let mut config = BTreeMap::new();
        let secrets = BTreeMap::new();
        assert!(validate_form(&fields, &config, &secrets).is_err());
        config.insert("gateway".into(), serde_json::json!("vpn.example.com"));
        config.insert("username".into(), serde_json::json!(" "));
        assert!(validate_form(&fields, &config, &secrets).is_err());
        config.insert("username".into(), serde_json::json!("example-user"));
        assert!(validate_form(&fields, &config, &secrets).is_ok());
    }

    #[test]
    fn changed_pin_can_only_be_forgotten() {
        let mut vpn = VpnConnection { id: Uuid::new_v4(), name: "Example".into(), plugin_id: "fortinet".into(),
            config: serde_json::json!({"gateway":"vpn.example.com","serverCert":"pin-sha256:old"}),
            group: None, ready: true, dns_servers: vec![], networks: vec![], manual_on: false };
        let status = VpnStatusEvent { vpn_id: vpn.id, status: crate::events::TunnelStatus::Error,
            message: None, addresses: vec![], error_code: Some("server_identity_changed".into()),
            server_identity: Some(protunel_plugin::ServerIdentity { kind: "pin-sha256".into(),
                value: "pin-sha256:new".into(), subject: "vpn.example.com".into(), reason: "mismatch".into() }) };
        assert!(checked_identity_action(&mut vpn, &status, true).is_err());
        assert_eq!(vpn.config["serverCert"], "pin-sha256:old");
        checked_identity_action(&mut vpn, &status, false).unwrap();
        assert!(vpn.config.get("serverCert").is_none());
    }

    #[test]
    fn untrusted_pin_can_be_saved_once() {
        let mut vpn = VpnConnection { id: Uuid::new_v4(), name: "Example".into(), plugin_id: "fortinet".into(),
            config: serde_json::json!({"gateway":"vpn.example.com"}), group: None, ready: true,
            dns_servers: vec![], networks: vec![], manual_on: false };
        let status = VpnStatusEvent { vpn_id: vpn.id, status: crate::events::TunnelStatus::Error,
            message: None, addresses: vec![], error_code: Some("untrusted_server".into()),
            server_identity: Some(protunel_plugin::ServerIdentity { kind: "pin-sha256".into(),
                value: "pin-sha256:new".into(), subject: "vpn.example.com".into(), reason: "untrusted".into() }) };
        checked_identity_action(&mut vpn, &status, true).unwrap();
        assert_eq!(vpn.config["serverCert"], "pin-sha256:new");
        assert!(checked_identity_action(&mut vpn, &status, true).is_err());
    }
}

/// What an import created, so the page can say what happened.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnImported {
    pub vpn: VpnConnection,
    /// Router rules added for the profile's routes.
    pub rules_added: usize,
    pub warnings: Vec<String>,
}

/// Rejects a profile that needs files protunel would have to read for it.
/// Profiles with everything inline (the usual export) import directly.
fn check_external(parsed: &ParseSuccess) -> Result<(), String> {
    let missing: Vec<&str> = parsed
        .external_files
        .iter()
        .filter(|f| f.required)
        .map(|f| f.path.as_str())
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "this profile refers to separate files ({}); use a profile with them embedded",
            missing.join(", ")
        ))
    }
}

/// Asks for a profile file of `plugin_id`'s kind and has the plugin read it.
/// `None` when the person cancelled the dialog.
async fn pick_and_parse(
    app: &AppHandle,
    state: &AppState,
    plugin_id: &str,
    dropped: Option<PathBuf>,
) -> Result<Option<(plugins::Installed, PathBuf, ParseSuccess)>, String> {
    let plugin = plugins::installed(&state.plugins_dir)
        .remove(plugin_id)
        .ok_or_else(|| format!("plugin \"{plugin_id}\" is not installed"))?;
    let extensions: Vec<String> = plugin
        .manifest
        .import
        .as_ref()
        .map(|i| i.extensions.iter().map(|e| e.trim_start_matches('.').to_string()).collect())
        .unwrap_or_default();
    let label = plugin
        .manifest
        .import
        .as_ref()
        .map(|i| i.label.clone())
        .unwrap_or_else(|| plugin.manifest.name.clone());

    let path = match dropped {
        // A file dropped on the window: only one of the types this plugin
        // declares reaches its parser.
        Some(path) => {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !extensions.iter().any(|e| e.eq_ignore_ascii_case(&ext)) {
                return Err(format!("{} does not open this kind of file", plugin.manifest.name));
            }
            if !path.is_file() {
                return Err("the dropped file cannot be read".into());
            }
            path
        }
        None => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let mut dialog = app.dialog().file();
            if !extensions.is_empty() {
                let refs: Vec<&str> = extensions.iter().map(String::as_str).collect();
                dialog = dialog.add_filter(label, &refs);
            }
            dialog.pick_file(move |path| {
                let _ = tx.send(path);
            });
            let Some(path) = rx.await.map_err(|_| "file dialog closed".to_string())? else {
                return Ok(None);
            };
            path.into_path().map_err(|e| format!("unusable path: {e}"))?
        }
    };
    let parsed = match plugins::parse_profile(&plugin, &path, &state.plugin_book).await? {
        ParseResult::Success(ok) => ok,
        ParseResult::Failure(fail) => return Err(fail.error.message),
    };
    check_external(&parsed)?;
    Ok(Some((plugin, path, parsed)))
}

/// Asks for a profile file (or takes one dropped on the window), has the
/// plugin read it, and stores the VPN: its config in SQLite, its secrets in
/// the encrypted store. With `add_rules`, each route the profile names
/// becomes a router rule to this VPN.
#[tauri::command]
pub async fn import_vpn(
    app: AppHandle,
    state: State<'_, AppState>,
    plugin_id: String,
    add_rules: bool,
    path: Option<PathBuf>,
) -> Result<Option<VpnImported>, String> {
    let Some((plugin, path, parsed)) = pick_and_parse(&app, &state, &plugin_id, path).await? else {
        return Ok(None);
    };
    // Start with the profile file's name; offer a choice if it is taken.
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().trim().to_string())
        .filter(|n| !n.is_empty())
        .or_else(|| parsed.suggested_name.clone().filter(|n| !n.trim().is_empty()))
        .unwrap_or_else(|| plugin.manifest.name.clone());
    let existing_vpns = state.db.list_vpns().map_err(|e| e.to_string())?;
    let existing = existing_vpns.iter().find(|v| v.name.to_lowercase() == name.to_lowercase());
    let mut name = name;
    if let Some(existing) = existing {
        match ask_name_clash(&app, &existing.name, existing.plugin_id == plugin_id).await {
            NameClashChoice::Cancel => return Ok(None),
            NameClashChoice::Replace => {
                let (vpn, rules_added) = replace_profile(&app, &state, existing.clone(), &parsed, add_rules).await?;
                vpns_changed(&app);
                return Ok(Some(VpnImported {
                    vpn,
                    rules_added,
                    warnings: parsed.warnings.clone().unwrap_or_default(),
                }));
            }
            NameClashChoice::KeepBoth => {
                name = next_vpn_name(&name, existing_vpns.iter().map(|v| v.name.as_str()));
            }
        }
    }
    let mut vpn = VpnConnection {
        id: Uuid::new_v4(),
        name,
        plugin_id: plugin_id.clone(),
        config: serde_json::Value::Object(parsed.config.clone()),
        group: None,
        ready: true,
        dns_servers: Vec::new(),
        networks: Vec::new(),
        manual_on: false,
    };
    // Secrets first: a VPN row without its secrets would fail on connect.
    vpn_secrets::put(&state.db, &OsVault, vpn.id, &VpnSecrets::new(parsed.secrets.clone()))
        .map_err(|e| e.to_string())?;
    if let Err(e) = state.db.insert_vpn(&vpn) {
        let _ = vpn_secrets::delete(&state.db, &OsVault, vpn.id);
        return Err(e.to_string());
    }

    let added_routes = if add_rules { add_route_rules(&state, vpn.id, &parsed.suggested_routes)? } else { Vec::new() };
    set_profile_routes(&mut vpn.config, &added_routes);
    state.db.update_vpn(&vpn).map_err(|e| e.to_string())?;
    if !added_routes.is_empty() {
        crate::router::apply_change(&app, false).await?;
    }
    let rules_added = added_routes.len();
    if rules_added > 0 && crate::access::wants_routed_vpns(&app) {
        // Ready before the first page load, not started by it.
        vpn::connect(&app, &state.vpns, vpn.id);
    }
    vpns_changed(&app);
    Ok(Some(VpnImported {
        vpn,
        rules_added,
        warnings: parsed.warnings.clone().unwrap_or_default(),
    }))
}

/// First free numbered copy, checking every VPN regardless of plugin.
fn next_vpn_name<'a>(name: &str, existing: impl IntoIterator<Item = &'a str>) -> String {
    let taken: std::collections::HashSet<String> = existing.into_iter().map(str::to_lowercase).collect();
    for number in 2.. {
        let candidate = format!("{name} ({number})");
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    unreachable!()
}

enum NameClashChoice {
    Replace,
    KeepBoth,
    Cancel,
}

/// Asks how to handle a name already in use. A different plugin cannot be replaced.
async fn ask_name_clash(app: &AppHandle, name: &str, can_replace: bool) -> NameClashChoice {
    use tauri_plugin_dialog::{MessageDialogButtons, MessageDialogKind, MessageDialogResult};
    let question_text = if can_replace {
        crate::i18n::Text::VpnReplaceQuestion
    } else {
        crate::i18n::Text::VpnKeepBothQuestion
    };
    let question = crate::i18n::t(app, question_text).replace("{name}", name);
    let replace = crate::i18n::t(app, crate::i18n::Text::VpnReplace);
    let keep_both = crate::i18n::t(app, crate::i18n::Text::VpnKeepBoth);
    let cancel = crate::i18n::t(app, crate::i18n::Text::Cancel);
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .message(question)
        .title("protunel")
        .kind(MessageDialogKind::Warning)
        .buttons(if can_replace {
            MessageDialogButtons::YesNoCancelCustom(replace.clone(), keep_both.clone(), cancel)
        } else {
            MessageDialogButtons::OkCancelCustom(keep_both.clone(), cancel)
        })
        .show_with_result(move |result| {
            let choice = match result {
                MessageDialogResult::Yes if can_replace => NameClashChoice::Replace,
                MessageDialogResult::No if can_replace => NameClashChoice::KeepBoth,
                MessageDialogResult::Ok if !can_replace => NameClashChoice::KeepBoth,
                MessageDialogResult::Custom(label) if can_replace && label == replace => NameClashChoice::Replace,
                MessageDialogResult::Custom(label) if label == keep_both => NameClashChoice::KeepBoth,
                _ => NameClashChoice::Cancel,
            };
            let _ = tx.send(choice);
        });
    rx.await.unwrap_or(NameClashChoice::Cancel)
}

/// Puts a newly read profile into an existing VPN, reconciles imported
/// routes, and restarts it when it was running.
async fn replace_profile(
    app: &AppHandle,
    state: &AppState,
    mut vpn: VpnConnection,
    parsed: &ParseSuccess,
    add_rules: bool,
) -> Result<(VpnConnection, usize), String> {
    let id = vpn.id;
    let fields = plugins::installed(&state.plugins_dir)
        .remove(&vpn.plugin_id)
        .ok_or_else(|| format!("plugin \"{}\" is not installed", vpn.plugin_id))?
        .manifest.config_fields.unwrap_or_default();
    let on_networks = state.router.config().networks;
    let previous_networks = state.db.list_networks().map_err(|e| e.to_string())?;
    // With networks, the plan is made on them and the rules table stays as it is.
    let rules = crate::networks::rules_in_use(&state.db, &state.router.config()).map_err(|e| e.to_string())?;
    let previous_vpn = vpn.clone();
    let previous_secrets = vpn_secrets::get(&state.db, &OsVault, id).map_err(|e| e.to_string())?;
    let old_routes = profile_routes(&vpn.config);
    let mut plan = reconcile_routes(id, &rules, &old_routes, &parsed.suggested_routes, add_rules);
    let removed_rules: Vec<RouterRule> = rules.into_iter().filter(|rule| plan.remove.contains(&rule.id)).collect();
    let mut networks = previous_networks.clone();
    if on_networks {
        networks.retain(|e| e.route != Route::Vpn(id) || !removed_rules.iter().any(|r| r.pattern == e.network.to_string()));
        plan.add = add_free(&mut networks, id, &plan.add);
    }
    let mut config = merge_profile_config(&vpn.config, &parsed.config, &fields);
    let mut tracked = plan.keep.clone();
    tracked.extend(plan.add.iter().cloned());
    set_profile_routes(&mut config, &tracked);
    vpn.config = config;
    vpn.ready = true;
    let new_rules: Vec<RouterRule> = plan.add.iter().filter(|_| !on_networks).map(|route| RouterRule {
        id: Uuid::new_v4(), position: 0, enabled: true, kind: RuleKind::IpCidr,
        pattern: route.clone(), port: None, action: RuleAction::Vpn,
        target_tunnel_id: None, target_vpn_id: Some(id),
    }).collect();
    let was_running = state.vpns.is_running(id);
    if was_running {
        state.vpns.stop_and_wait(id).await?;
    }
    let removed_ids: &[Uuid] = if on_networks { &[] } else { &plan.remove };
    let added_routes = match store_replacement(&state.db, &OsVault, &vpn, removed_ids,
        &new_rules, &VpnSecrets::new(parsed.secrets.clone())) {
        Ok(rules) => rules,
        Err(error) => {
            if was_running { vpn::connect(app, &state.vpns, id); }
            return Err(error);
        }
    };
    if !plan.remove.is_empty() || !plan.add.is_empty() {
        let applied = match state.db.replace_networks(&networks) {
            Ok(()) => crate::router::apply_change(app, false).await,
            Err(e) => Err(e.to_string()),
        };
        if let Err(error) = applied {
            let _ = state.db.replace_networks(&previous_networks);
            let removed_rules: &[RouterRule] = if on_networks { &[] } else { &removed_rules };
            let added_ids: Vec<Uuid> = added_routes.iter().map(|rule| rule.id).collect();
            let rollback = state.db.restore_vpn_profile(&previous_vpn, &added_ids, removed_rules)
                .map_err(|e| e.to_string()).and_then(|()| match previous_secrets {
                    Some(ref old) => vpn_secrets::put(&state.db, &OsVault, id, old),
                    None => vpn_secrets::delete(&state.db, &OsVault, id),
                }.map_err(|e| e.to_string()));
            let _ = crate::router::apply_change(app, false).await;
            if was_running { vpn::connect(app, &state.vpns, id); }
            return match rollback {
                Ok(()) => Err(error),
                Err(rollback_error) => Err(format!("{error}; restoring the previous VPN profile failed: {rollback_error}")),
            };
        }
    }
    vpn::clear_error(app, &state.vpns, id);
    if was_running || (vpn.manual_on && crate::access::is_simple(app)) {
        vpn::connect(app, &state.vpns, id);
    }
    Ok((vpn, plan.add.len()))
}

const PROFILE_ROUTES: &str = "profileRoutes";

fn profile_routes(config: &serde_json::Value) -> Vec<String> {
    config.get(PROFILE_ROUTES).and_then(serde_json::Value::as_array)
        .into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect()
}

fn set_profile_routes(config: &mut serde_json::Value, routes: &[String]) {
    if let Some(map) = config.as_object_mut() {
        map.insert(PROFILE_ROUTES.into(), serde_json::json!(routes));
    }
}

fn merge_profile_config(
    old: &serde_json::Value,
    parsed: &serde_json::Map<String, serde_json::Value>,
    fields: &[ManifestConfigField],
) -> serde_json::Value {
    let mut config = parsed.clone();
    for field in fields.iter().filter(|f| f.target == FieldTarget::Config && f.name != PROFILE_ROUTES) {
        if !config.contains_key(&field.name) {
            if let Some(value) = old.get(&field.name) {
                config.insert(field.name.clone(), value.clone());
            }
        }
    }
    config.remove(PROFILE_ROUTES);
    serde_json::Value::Object(config)
}

struct RoutePlan {
    remove: Vec<Uuid>,
    add: Vec<String>,
    keep: Vec<String>,
}

fn reconcile_routes(id: Uuid, rules: &[RouterRule], old: &[String], new: &[String], add_rules: bool) -> RoutePlan {
    // Rules written from networks spell "10.1.2.3/8" as "10.0.0.0/8".
    let same = |rule: &RouterRule, route: &str| {
        rule.pattern == route || matches!((rule.pattern.parse::<Network>(), route.parse::<Network>()), (Ok(a), Ok(b)) if a == b)
    };
    // One spelling on both sides, or a route would not be found in its own profile.
    let plain = |route: &String| route.parse::<ipnet::IpNet>().ok().map(|net| net.trunc().to_string());
    let old: Vec<String> = old.iter().filter_map(plain).collect();
    let new: Vec<String> = new.iter().filter_map(plain).collect();
    let new_set: HashSet<&str> = new.iter().map(String::as_str).collect();
    let mut remove = Vec::new();
    let mut keep = Vec::new();
    for route in &old {
        if let Some(rule) = rules.iter().find(|r| r.target_vpn_id == Some(id) && r.action == RuleAction::Vpn
            && r.kind == RuleKind::IpCidr && same(r, route) && !remove.contains(&r.id)) {
            if new_set.contains(route.as_str()) {
                if !keep.contains(route) { keep.push(route.clone()); }
            } else {
                remove.push(rule.id);
            }
        }
    }
    let mut add = Vec::new();
    if add_rules {
        for route in new {
            if !add.contains(&route) && !rules.iter().any(|r| r.target_vpn_id == Some(id)
                && r.action == RuleAction::Vpn && r.kind == RuleKind::IpCidr && same(r, &route)) {
                add.push(route);
            }
        }
    }
    RoutePlan { remove, add, keep }
}

#[cfg(test)]
mod profile_replacement_tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::Path;

    #[derive(Default)]
    struct MemVault(RefCell<HashMap<Uuid, String>>);

    impl KeyStore for MemVault {
        fn get(&self, id: Uuid) -> keyring::Result<Option<String>> { Ok(self.0.borrow().get(&id).cloned()) }
        fn set(&self, id: Uuid, key: &str) -> keyring::Result<()> {
            self.0.borrow_mut().insert(id, key.to_string()); Ok(())
        }
        fn delete(&self, id: Uuid) -> keyring::Result<()> { self.0.borrow_mut().remove(&id); Ok(()) }
    }

    fn vpn(id: Uuid) -> VpnConnection {
        VpnConnection { id, name: "test".into(), plugin_id: "test".into(),
            config: serde_json::json!({"server":"old"}), group: None, ready: true,
            dns_servers: vec![], networks: vec![], manual_on: false }
    }

    #[test]
    fn replacement_commits_vpn_routes_and_secrets() {
        let db = Db::open(Path::new(":memory:")).unwrap();
        let vault = MemVault::default();
        let id = Uuid::new_v4();
        let old_rule = rule(Uuid::new_v4(), id, "10.0.0.0/8");
        db.insert_vpn(&vpn(id)).unwrap();
        db.insert_router_rule(&old_rule).unwrap();
        let mut updated = vpn(id);
        updated.config = serde_json::json!({"server":"new"});
        let new_rule = rule(Uuid::new_v4(), id, "192.0.2.0/24");
        let saved = store_replacement(&db, &vault, &updated, &[old_rule.id], &[new_rule.clone()],
            &VpnSecrets::new(BTreeMap::from([("password".into(), "placeholder".into())]))).unwrap();
        assert_eq!(saved[0].position, 0);
        let rules = db.list_router_rules().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, saved[0].id);
        assert_eq!(rules[0].pattern, "192.0.2.0/24");
        assert_eq!(db.get_vpn(id).unwrap().unwrap().config, updated.config);
        assert_eq!(vpn_secrets::get(&db, &vault, id).unwrap().unwrap().get("password"), Some("placeholder"));
    }

    #[test]
    fn failed_transaction_restores_vpn_routes_and_secrets() {
        let db = Db::open(Path::new(":memory:")).unwrap();
        let vault = MemVault::default();
        let id = Uuid::new_v4();
        let old = vpn(id);
        let old_rule = rule(Uuid::new_v4(), id, "10.0.0.0/8");
        db.insert_vpn(&old).unwrap();
        db.insert_router_rule(&old_rule).unwrap();
        let old_secrets = VpnSecrets::new(BTreeMap::from([("password".into(), "old-placeholder".into())]));
        vpn_secrets::put(&db, &vault, id, &old_secrets).unwrap();
        let mut updated = old.clone();
        updated.config = serde_json::json!({"server":"new"});
        // Duplicate ids make the second insert fail after the delete and first insert.
        let duplicate = rule(Uuid::new_v4(), id, "192.0.2.0/24");
        assert!(store_replacement(&db, &vault, &updated, &[old_rule.id],
            &[duplicate.clone(), duplicate], &VpnSecrets::new(BTreeMap::from([
                ("password".into(), "new-placeholder".into())]))).is_err());
        assert_eq!(db.get_vpn(id).unwrap(), Some(old));
        let rules = db.list_router_rules().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, old_rule.id);
        assert_eq!(rules[0].pattern, old_rule.pattern);
        assert_eq!(vpn_secrets::get(&db, &vault, id).unwrap(), Some(old_secrets));
    }

    #[test]
    fn failed_transaction_removes_new_secrets_when_none_existed() {
        let db = Db::open(Path::new(":memory:")).unwrap();
        let vault = MemVault::default();
        let id = Uuid::new_v4();
        let old = vpn(id);
        db.insert_vpn(&old).unwrap();
        let duplicate = rule(Uuid::new_v4(), id, "192.0.2.0/24");
        assert!(store_replacement(&db, &vault, &old, &[], &[duplicate.clone(), duplicate],
            &VpnSecrets::new(BTreeMap::from([("password".into(), "placeholder".into())]))).is_err());
        assert_eq!(vpn_secrets::get(&db, &vault, id).unwrap(), None);
        assert_eq!(vault.get(id).unwrap(), None);
        assert!(db.list_router_rules().unwrap().is_empty());
    }

    fn rule(id: Uuid, vpn: Uuid, pattern: &str) -> RouterRule {
        RouterRule {
            id, position: 0, enabled: true, kind: RuleKind::IpCidr,
            pattern: pattern.into(), port: None, action: RuleAction::Vpn,
            target_tunnel_id: None, target_vpn_id: Some(vpn),
        }
    }

    #[test]
    fn merge_keeps_only_declared_user_values_and_new_profile_values() {
        let old = serde_json::json!({"username":"alice", "server":"stale", "obsolete":"x", "profileRoutes":["10.0.0.0/8"]});
        let parsed = serde_json::json!({"server":"new", "profileRoutes":["bad"]});
        let fields: Vec<ManifestConfigField> = serde_json::from_value(serde_json::json!([
            {"name":"username","target":"config","kind":"text","label":"Username"}
        ])).unwrap();
        assert_eq!(merge_profile_config(&old, parsed.as_object().unwrap(), &fields),
            serde_json::json!({"server":"new","username":"alice"}));
    }

    #[test]
    fn reconcile_removes_only_obsolete_owned_rule_and_adds_new_route() {
        let vpn = Uuid::new_v4();
        let old_rule = Uuid::new_v4();
        let manual_rule = Uuid::new_v4();
        let rules = vec![rule(old_rule, vpn, "10.0.0.0/8"), rule(manual_rule, vpn, "10.0.0.0/8"),
            rule(Uuid::new_v4(), vpn, "172.16.0.0/12")];
        let plan = reconcile_routes(vpn, &rules, &["10.0.0.0/8".into()],
            &["192.168.0.0/16".into(), "172.16.0.0/12".into()], true);
        assert_eq!(plan.remove, vec![old_rule]);
        assert!(!plan.remove.contains(&manual_rule));
        assert_eq!(plan.add, vec!["192.168.0.0/16"]);
        assert!(plan.keep.is_empty());
    }

    #[test]
    fn the_same_profile_again_changes_nothing_however_routes_are_spelled() {
        let vpn = Uuid::new_v4();
        for (saved, tracked) in [("10.0.0.0/8", "10.0.0.0/8"), ("10.1.2.3/8", "10.1.2.3/8"), ("10.0.0.0/8", "10.1.2.3/8")] {
            let rules = vec![rule(Uuid::new_v4(), vpn, saved)];
            let plan = reconcile_routes(vpn, &rules, &[tracked.into()], &["10.1.2.3/8".into()], true);
            assert!(plan.remove.is_empty() && plan.add.is_empty(), "{saved} {tracked}");
            assert_eq!(plan.keep, ["10.0.0.0/8"]);
        }
    }
}

/// Gives the VPN the networks its profile names, except those that belong to
/// another connection: a file must not take them away.
fn add_free(entries: &mut Vec<Entry>, vpn_id: Uuid, routes: &[String]) -> Vec<String> {
    let mut added = Vec::new();
    for route in routes {
        let Ok(Network::Range(net)) = route.parse::<Network>() else { continue };
        let network = Network::Range(net);
        if net.prefix_len() == 0 || entries.iter().any(|e| e.network == network) {
            continue;
        }
        added.push(network.to_string());
        entries.push(Entry { network, route: Route::Vpn(vpn_id) });
    }
    added
}

/// Insert missing VPN route rules; caller applies the router change once.
fn add_route_rules(
    state: &AppState,
    vpn_id: Uuid,
    routes: &[String],
) -> Result<Vec<String>, String> {
    if state.router.config().networks {
        let mut entries = state.db.list_networks().map_err(|e| e.to_string())?;
        let added = add_free(&mut entries, vpn_id, routes);
        state.db.replace_networks(&entries).map_err(|e| e.to_string())?;
        return Ok(added);
    }
    let existing: Vec<String> = state
        .db
        .list_router_rules()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|r| r.target_vpn_id == Some(vpn_id) && r.action == RuleAction::Vpn && r.kind == RuleKind::IpCidr)
        .map(|r| r.pattern)
        .collect();
    let mut added = Vec::new();
    for route in routes {
        if route.parse::<ipnet::IpNet>().is_err() || existing.contains(route) || added.contains(route) {
            continue;
        }
        let rule = RouterRule {
            id: Uuid::new_v4(),
            position: state.db.next_rule_position().map_err(|e| e.to_string())?,
            enabled: true,
            kind: RuleKind::IpCidr,
            pattern: route.clone(),
            port: None,
            action: RuleAction::Vpn,
            target_tunnel_id: None,
            target_vpn_id: Some(vpn_id),
        };
        state.db.insert_router_rule(&rule).map_err(|e| e.to_string())?;
        added.push(route.clone());
    }
    Ok(added)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginList {
    pub plugins: Vec<plugins::PluginInfo>,
    /// Why the library could not be read; installed plugins are still listed.
    pub library_error: Option<String>,
}

#[tauri::command]
pub async fn list_plugins(state: State<'_, AppState>) -> Result<PluginList, String> {
    let (plugins, library_error) = plugins::list(&state.plugins_dir, &state.plugin_book).await;
    Ok(PluginList { plugins, library_error })
}

#[tauri::command]
pub fn plugin_installs(state: State<'_, AppState>) -> Vec<plugins::PluginInstallProgress> {
    state.plugin_installs.list()
}

#[tauri::command]
pub async fn install_plugin(app: AppHandle, id: String) -> Result<String, String> {
    plugins::run_install_job(app, id).await
}

#[tauri::command]
pub fn uninstall_plugin(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    plugins::uninstall(&state.plugins_dir, &id)?;
    vpns_changed(&app);
    Ok(())
}

/// Puts the person's own profile into an existing VPN (one made from an
/// administrator's export, or to replace an expired profile). Name, group,
/// rules and DNS stay; shared fields the profile does not set are kept.
#[tauri::command]
pub async fn import_vpn_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Uuid,
) -> Result<Option<VpnConnection>, String> {
    let vpn = state
        .db
        .get_vpn(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "this VPN no longer exists".to_string())?;
    let Some((_, _, parsed)) = pick_and_parse(&app, &state, &vpn.plugin_id, None).await? else {
        return Ok(None);
    };
    let (vpn, _) = replace_profile(&app, &state, vpn, &parsed, true).await?;
    vpns_changed(&app);
    Ok(Some(vpn))
}

#[tauri::command]
pub fn list_vpn_prompts(state: State<'_, AppState>) -> Vec<vpn::VpnPrompt> {
    state.vpns.prompts()
}

/// Answers a plugin's question. With `remember`, password and text answers
/// are saved (passwords in the encrypted store) so the next connect does not
/// ask; one-time codes never are.
#[tauri::command]
pub fn answer_vpn_prompt(
    state: State<'_, AppState>,
    id: Uuid,
    prompt_id: String,
    values: Option<BTreeMap<String, String>>,
    remember: bool,
) -> Result<(), String> {
    if let (true, Some(values)) = (remember, &values) {
        let fields = state
            .vpns
            .prompts()
            .into_iter()
            .find(|p| p.vpn_id == id && p.prompt_id == prompt_id)
            .map(|p| p.fields)
            .unwrap_or_default();
        let mut secrets = vpn_secrets::get(&state.db, &OsVault, id)
            .map_err(|e| e.to_string())?
            .unwrap_or_else(|| VpnSecrets::new(BTreeMap::new()));
        let mut vpn = state.db.get_vpn(id).map_err(|e| e.to_string())?;
        for f in &fields {
            let Some(value) = values.get(&f.name) else { continue };
            match f.kind {
                PromptFieldKind::Password => secrets.insert(f.name.clone(), value.clone()),
                PromptFieldKind::Text | PromptFieldKind::Choice => {
                    if let Some(serde_json::Value::Object(map)) = vpn.as_mut().map(|v| &mut v.config) {
                        map.insert(f.name.clone(), serde_json::Value::String(value.clone()));
                    }
                }
                PromptFieldKind::Otp => {}
            }
        }
        vpn_secrets::put(&state.db, &OsVault, id, &secrets).map_err(|e| e.to_string())?;
        if let Some(v) = &vpn {
            state.db.update_vpn(v).map_err(|e| e.to_string())?;
        }
    }
    state.vpns.answer(id, &prompt_id, values)
}

/// The settings form of a VPN, drawn from its plugin's `configFields`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnForm {
    pub plugin_name: String,
    pub fields: Vec<ManifestConfigField>,
    /// Current values of the `config` fields.
    pub values: BTreeMap<String, serde_json::Value>,
    /// Secret fields that hold a value (never the value itself).
    pub secrets_set: Vec<String>,
    pub dns_servers: Vec<String>,
    pub can_import: bool,
}

#[tauri::command]
pub fn get_vpn_form(state: State<'_, AppState>, id: Uuid) -> Result<VpnForm, String> {
    let vpn = state
        .db
        .get_vpn(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "this VPN no longer exists".to_string())?;
    let plugin = plugins::installed(&state.plugins_dir).remove(&vpn.plugin_id);
    let fields = plugin
        .as_ref()
        .and_then(|p| p.manifest.config_fields.clone())
        .unwrap_or_default();
    let secrets = vpn_secrets::get(&state.db, &OsVault, id).map_err(|e| e.to_string())?;
    let values = fields
        .iter()
        .filter(|f| f.target == FieldTarget::Config)
        .filter_map(|f| Some((f.name.clone(), vpn.config.get(&f.name)?.clone())))
        .collect();
    let secrets_set = fields
        .iter()
        .filter(|f| f.target == FieldTarget::Secrets)
        .filter(|f| secrets.as_ref().is_some_and(|s| s.get(&f.name).is_some_and(|v| !v.is_empty())))
        .map(|f| f.name.clone())
        .collect();
    Ok(VpnForm {
        plugin_name: plugin.as_ref().map_or(vpn.plugin_id.clone(), |p| p.manifest.name.clone()),
        can_import: plugin.as_ref().is_some_and(|p| p.manifest.import.is_some()),
        fields,
        values,
        secrets_set,
        dns_servers: vpn.dns_servers,
    })
}

/// Saves the form. A secret left empty keeps what is stored; `clear_secrets`
/// names the ones to remove.
#[tauri::command]
pub fn save_vpn_form(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Uuid,
    values: BTreeMap<String, serde_json::Value>,
    secrets: BTreeMap<String, String>,
    clear_secrets: Vec<String>,
    dns_servers: Vec<String>,
) -> Result<(), String> {
    let mut vpn = state
        .db
        .get_vpn(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "this VPN no longer exists".to_string())?;
    for s in &dns_servers {
        s.trim()
            .parse::<std::net::IpAddr>()
            .map_err(|_| format!("\"{s}\" is not an IP address"))?;
    }
    let plugin = plugins::installed(&state.plugins_dir).remove(&vpn.plugin_id);
    // A plugin that imports profiles is ready once the profile is in; one
    // configured only by its form is ready once the form is saved.
    let form_only = plugin.as_ref().is_some_and(|p| p.manifest.import.is_none());
    let fields = plugin.and_then(|p| p.manifest.config_fields).unwrap_or_default();
    let mut config = match vpn.config.clone() {
        serde_json::Value::Object(map) => map,
        _ => Default::default(),
    };
    for f in fields.iter().filter(|f| f.target == FieldTarget::Config) {
        match values.get(&f.name) {
            Some(serde_json::Value::Null) | None => {
                config.remove(&f.name);
            }
            Some(v) => {
                config.insert(f.name.clone(), v.clone());
            }
        }
    }
    let mut stored = vpn_secrets::get(&state.db, &OsVault, id)
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| VpnSecrets::new(BTreeMap::new()));
    let mut map = stored.as_map().clone();
    for f in fields.iter().filter(|f| f.target == FieldTarget::Secrets) {
        if clear_secrets.contains(&f.name) {
            map.remove(&f.name);
        } else if let Some(v) = secrets.get(&f.name).filter(|v| !v.is_empty()) {
            map.insert(f.name.clone(), v.clone());
        }
    }
    stored = VpnSecrets::new(map);
    vpn_secrets::put(&state.db, &OsVault, id, &stored).map_err(|e| e.to_string())?;
    vpn.config = serde_json::Value::Object(config);
    vpn.dns_servers = dns_servers.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    vpn.ready = vpn.ready || form_only;
    state.db.update_vpn(&vpn).map_err(|e| e.to_string())?;
    vpn::clear_error(&app, &state.vpns, id);
    vpns_changed(&app);
    Ok(())
}
