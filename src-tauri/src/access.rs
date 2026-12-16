//! Simple mode's Internal network and independent VPN switches.
//!
//! On starts the router with the Windows system proxy pointed at it, so a
//! browser reaches internal sites with no setup of its own, and connects the
//! tunnels the router's rules send traffic to — the router would dial them on
//! the first request anyway, but connecting up front surfaces a wrong password
//! or an unreachable server while the user is looking. Turning Internal
//! network off stops every tunnel and keeps the router only for VPNs the
//! person chose to leave on.

use std::collections::HashSet;

use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

use crate::db::Db;
use crate::router::rules::RuleAction;
use crate::router::RouterState;
use crate::AppState;

/// Whether the Internal network switch reads on, independent of VPN-only use.
pub fn is_on(app: &AppHandle) -> bool {
    app.try_state::<AppState>()
        .is_some_and(|state| {
            let config = state.router.config();
            config.enabled && config.tunnels_allowed
        })
}

fn any_manual_vpn(db: &Db) -> bool {
    db.list_vpns().unwrap_or_default().iter().any(|v| v.manual_on)
}

/// Tunnels that enabled rules (or the default action) route through.
fn routed_tunnels(db: &Db, router: &RouterState) -> Vec<Uuid> {
    let config = router.config();
    let mut ids: Vec<Uuid> = Vec::new();
    let mut seen = HashSet::new();
    let rules = db.list_router_rules().unwrap_or_default();
    let from_rules = rules
        .iter()
        .filter(|rule| rule.enabled && rule.action == RuleAction::Tunnel)
        .filter_map(|rule| rule.target_tunnel_id);
    let from_default = (config.default_action == RuleAction::Tunnel)
        .then_some(config.default_tunnel_id)
        .flatten();
    for id in from_rules.chain(from_default) {
        if seen.insert(id) {
            ids.push(id);
        }
    }
    ids
}

/// VPNs that enabled rules route to. Started up front, not only on the first
/// request: a VPN takes a few seconds to come up, and a browser that sees the
/// first request fail may stop using the proxy for a while.
pub fn connect_routed_vpns(app: &AppHandle) {
    if is_simple(app) {
        return;
    }
    let state = app.state::<AppState>();
    let mut seen = HashSet::new();
    // One still waiting for the person's profile stays off until they add it.
    let ready: HashSet<_> = state.db.list_vpns().unwrap_or_default().into_iter().filter(|v| v.ready).map(|v| v.id).collect();
    for rule in state.db.list_router_rules().unwrap_or_default() {
        if let (true, RuleAction::Vpn, Some(id)) = (rule.enabled, rule.action, rule.target_vpn_id) {
            if ready.contains(&id) && seen.insert(id) {
                crate::vpn::connect(app, &state.vpns, id);
            }
        }
    }
}

/// Connects the routed tunnels one by one, in the background. Errors show up
/// on each tunnel's row through the usual status events.
pub fn connect_routed(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let ids = routed_tunnels(&state.db, &state.router);
        for id in ids {
            let state = app.state::<AppState>();
            if !state.is_connected(id) {
                let _ = crate::commands::connect_one(&app, &state, id).await;
            }
        }
    });
}

pub async fn set(app: &AppHandle, on: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut config = state.router.config();
    let previous = config.clone();
    config.enabled = on || any_manual_vpn(&state.db);
    config.tunnels_allowed = on;
    if on {
        // Simple mode has no other way to point a browser at the router.
        config.set_system_proxy = true;
    }
    state.router.store.update(config.clone())?;

    if config.enabled {
        if let Err(e) = crate::router::apply_change(app, previous.set_system_proxy != config.set_system_proxy).await {
            state.router.store.update_or_log(previous);
            crate::tray::rebuild_menu(app);
            return Err(e);
        }
        if on { connect_routed(app); }
    } else {
        crate::router::apply_change(app, false).await?;
    }
    if !on {
        for tunnel in state.db.list().map_err(|e| e.to_string())? {
            state.stop(tunnel.id);
        }
    }
    if let Some(port) = state.router.running_port() {
        crate::router::emit_status(app, crate::events::RouterStatus::Running, Some(port), None);
    }
    crate::tray::rebuild_menu(app);
    Ok(())
}

/// The user's per-VPN switch in Simple mode. Stored independently from the
/// Internal network switch, so it can restore a VPN-only router at launch.
pub async fn set_vpn(app: &AppHandle, id: Uuid, on: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let vpn = state.db.get_vpn(id).map_err(|e| e.to_string())?
        .ok_or_else(|| "this VPN no longer exists".to_string())?;
    if on && !vpn.ready {
        return Err("this VPN needs your profile or details".into());
    }
    state.db.set_vpn_manual_on(id, on).map_err(|e| e.to_string())?;
    let mut config = state.router.config();
    let previous = config.clone();
    config.enabled = is_on(app) || any_manual_vpn(&state.db);
    if config.enabled {
        config.set_system_proxy = true;
    }
    if let Err(e) = state.router.store.update(config.clone()) {
        let _ = state.db.set_vpn_manual_on(id, vpn.manual_on);
        return Err(e);
    }
    if let Err(e) = crate::router::apply_change(app, previous.set_system_proxy != config.set_system_proxy).await {
        let _ = state.db.set_vpn_manual_on(id, vpn.manual_on);
        state.router.store.update_or_log(previous);
        return Err(e);
    }
    if on {
        crate::vpn::connect(app, &state.vpns, id);
    } else {
        state.vpns.stop(id);
    }
    crate::tray::rebuild_menu(app);
    let _ = app.emit(crate::events::VPNS_CHANGED_EVENT, ());
    Ok(())
}

/// Called after a VPN is removed while Simple mode is using the router.
pub async fn vpn_removed(app: &AppHandle) -> Result<(), String> {
    if !is_simple(app) || is_on(app) { return Ok(()); }
    let state = app.state::<AppState>();
    state.router.store.modify(|c| c.enabled = any_manual_vpn(&state.db))?;
    crate::router::apply_change(app, false).await
}

pub fn connect_manual_vpns(app: &AppHandle) {
    let state = app.state::<AppState>();
    for vpn in state.db.list_vpns().unwrap_or_default() {
        if vpn.manual_on && vpn.ready {
            crate::vpn::connect(app, &state.vpns, vpn.id);
        }
    }
}

/// Repair a split write (VPN row saved before router.json) after a crash.
pub fn reconcile_on_launch(app: &AppHandle) {
    if !is_simple(app) { return; }
    let state = app.state::<AppState>();
    let config = state.router.config();
    let should_run = (config.enabled && config.tunnels_allowed) || any_manual_vpn(&state.db);
    if config.enabled != should_run {
        state.router.store.modify_or_log(|c| {
            c.enabled = should_run;
            if should_run { c.set_system_proxy = true; }
        });
    }
}

/// The UI mode is Simple ("simple"); unset or "full" is the full app.
pub fn is_simple(app: &AppHandle) -> bool {
    app.try_state::<AppState>()
        .is_some_and(|state| state.settings.get().ui_mode.as_deref() == Some("simple"))
}
