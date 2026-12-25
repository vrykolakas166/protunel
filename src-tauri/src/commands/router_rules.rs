//! The proxy router: config, the one switch, rules and the decision log.

use serde::Serialize;
use tauri::{AppHandle, State};

use crate::router::rules::RouterRule;
use crate::router::RoutingDecision;
use crate::settings::RouterConfig;
use crate::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouterSnapshot {
    pub running: bool,
    /// Why the router is not running, when it should be.
    pub error: Option<String>,
    pub port: Option<u16>,
    /// Where the PAC script is served, when the system proxy is being driven.
    pub pac_url: Option<String>,
    /// Rules dropped from the active set because their pattern no longer compiles.
    pub compile_errors: Vec<String>,
}

#[tauri::command]
pub fn get_router_config(state: State<AppState>) -> RouterConfig {
    state.router.config()
}

#[tauri::command]
pub fn router_snapshot(state: State<AppState>) -> RouterSnapshot {
    RouterSnapshot {
        running: state.router.running_port().is_some(),
        error: state.router.start_error(),
        port: state.router.running_port(),
        pac_url: state.router.pac_url(),
        compile_errors: state.router.compile_errors(),
    }
}

/// Saves router config and reconciles the live listener with it. A port, bypass
/// list, or system-proxy change needs a full restart; a default-action change
/// does not. Saving again retries a router that could not start.
#[tauri::command]
pub async fn update_router_config(
    app: AppHandle,
    state: State<'_, AppState>,
    config: RouterConfig,
) -> Result<RouterConfig, String> {
    let simple = crate::access::is_simple(&app);
    let previous = state.router.config();
    let mut config = RouterConfig { always_on: previous.always_on, networks: previous.networks, ..config };
    // On Linux only when it moves: what Simple mode saved there stays otherwise.
    if !simple && (cfg!(windows) || config.tun != previous.tun) {
        // What Simple mode's switch would find.
        config.enabled = crate::tun::switched_on(&config);
    }
    let needs_restart = previous.set_system_proxy != config.set_system_proxy
        || previous.bypass_list != config.bypass_list
        || previous.port != config.port
        || state.router.running_port().is_none();

    state.router.store.update(config.clone())?;

    if let Err(e) = crate::router::apply_change(&app, needs_restart).await {
        if simple {
            // Its switch must not read on over a router that isn't listening.
            state.router.store.update_or_log(RouterConfig { enabled: false, ..config });
        }
        return Err(e);
    }
    let turned_on = (cfg!(windows) && config.set_system_proxy && !previous.set_system_proxy) || (config.tun && !previous.tun);
    if !simple && turned_on {
        crate::access::connect_routed_vpns(&app);
    }
    Ok(state.router.config())
}

/// Full mode's one switch: the page's, the tray's, and on Windows once more after
/// the network service was installed, which moves it from the proxy to the card.
#[tauri::command]
pub async fn set_network_switch(app: AppHandle, state: State<'_, AppState>, on: bool) -> Result<RouterConfig, String> {
    if !crate::tun::has_switch(&app) {
        return Err("this copy of protunel has no switch".into());
    }
    let config = state.router.config().with_switch(on, crate::tun::available(&app));
    if on {
        // Before the change reaches the worker.
        crate::tun::asked_for(&app);
    }
    update_router_config(app.clone(), state, config).await
}

/// The rules in use; in Full mode they are written from the networks.
#[tauri::command]
pub fn list_router_rules(state: State<AppState>) -> Result<Vec<RouterRule>, String> {
    crate::networks::rules_in_use(&state.db, &state.router.config()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_router_decisions(state: State<AppState>) -> Vec<RoutingDecision> {
    state.router.decisions()
}
