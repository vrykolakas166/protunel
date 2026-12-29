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
use crate::settings::RouterConfig;
use crate::AppState;

/// Whether the Internal network switch reads on, independent of VPN-only use.
pub fn is_on(app: &AppHandle) -> bool {
    app.try_state::<AppState>()
        .is_some_and(|state| {
            network_on(&state.router.config())
        })
}

fn network_on(config: &RouterConfig) -> bool {
    config.enabled && config.tunnels_allowed
}

/// What the Internal network switch saves.
fn network_switched(config: &mut RouterConfig, on: bool, any_manual_vpn: bool) {
    config.enabled = on || any_manual_vpn;
    config.tunnels_allowed = on;
    if on {
        // Browsers take this way even where the card (`tun`) opens the networks to
        // every program: the router looks names up in a VPN's DNS for them.
        config.set_system_proxy = true;
    }
}

/// What a VPN switch saves, once the VPN's own row is written. Also what a
/// launch in Simple mode puts right after a split write.
fn vpn_switched(config: &mut RouterConfig, any_manual_vpn: bool) {
    config.enabled = network_on(config) || any_manual_vpn;
    if config.enabled {
        config.set_system_proxy = true;
    }
}

/// What is left of the Internal network switch where it is not shown (`has_switch`):
/// left on, it would keep the proxy up with nothing in sight to turn it off.
fn switch_hidden(config: &mut RouterConfig, any_manual_vpn: bool) {
    config.tunnels_allowed = false;
    vpn_switched(config, any_manual_vpn);
}

fn any_manual_vpn(db: &Db) -> bool {
    db.list_vpns().unwrap_or_default().iter().any(|v| v.manual_on)
}

/// Tunnels that enabled rules (or the default action) route through.
fn routed_tunnels(db: &Db, router: &RouterState) -> Vec<Uuid> {
    let config = router.config();
    let mut ids: Vec<Uuid> = Vec::new();
    let mut seen = HashSet::new();
    let rules = crate::networks::rules_in_use(db, &config).unwrap_or_default();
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

/// VPNs that enabled rules route to (Full mode), at launch for those who asked for
/// it. Turning the switch on does not: with several VPNs it would bring up ones
/// nobody needs, and each comes up with the first connection to its networks.
pub fn connect_routed_vpns(app: &AppHandle) {
    if is_simple(app) {
        return;
    }
    let state = app.state::<AppState>();
    let mut seen = HashSet::new();
    // One still waiting for the person's profile stays off until they add it.
    let ready: HashSet<_> = state.db.list_vpns().unwrap_or_default().into_iter().filter(|v| v.ready).map(|v| v.id).collect();
    for rule in crate::networks::rules_in_use(&state.db, &state.router.config()).unwrap_or_default() {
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

/// Asking again is also how a proxy that Windows refused gets another try.
fn needs_restart(state: &AppState, previous: &RouterConfig, config: &RouterConfig) -> bool {
    previous.set_system_proxy != config.set_system_proxy || state.router.proxy_error().is_some()
}

/// Simple mode's switch opens the way to the tunnels. With VPNs only, each has its own
/// switch, which opens its networks too, and this one is not shown; nor with nothing at all.
pub fn has_switch(state: &AppState) -> bool {
    !routed_tunnels(&state.db, &state.router).is_empty()
        || (state.db.list_vpns().unwrap_or_default().is_empty() && !state.db.list().unwrap_or_default().is_empty())
}

pub async fn set(app: &AppHandle, on: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    // The administrator's file asks for it whatever the file holds.
    let on = on && has_switch(&state);
    let mut config = state.router.config();
    let previous = config.clone();
    network_switched(&mut config, on, any_manual_vpn(&state.db));
    state.router.store.update(config.clone())?;

    if on {
        // The card may want a password on Linux, and domains an administrator's yes
        // on both systems. This is the moment for it.
        crate::tun::asked_for(app);
    }
    if config.enabled {
        if let Err(e) = crate::router::apply_change(app, needs_restart(&state, &previous, &config)).await {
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
        crate::router::emit_status(app, crate::events::RouterStatus::Running, Some(port), state.router.proxy_error());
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
    let manual = any_manual_vpn(&state.db);
    if has_switch(&state) { vpn_switched(&mut config, manual) } else { switch_hidden(&mut config, manual) }
    if let Err(e) = state.router.store.update(config.clone()) {
        let _ = state.db.set_vpn_manual_on(id, vpn.manual_on);
        return Err(e);
    }
    if on {
        crate::tun::asked_for(app);
    }
    if let Err(e) = crate::router::apply_change(app, needs_restart(&state, &previous, &config)).await {
        let _ = state.db.set_vpn_manual_on(id, vpn.manual_on);
        state.router.store.update_or_log(previous);
        return Err(e);
    }
    if on {
        crate::vpn::connect(app, &state.vpns, id);
    } else {
        state.vpns.stop(id);
        crate::vpn::clear_error(app, &state.vpns, id);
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

/// Whether the router should be listening: always in Full mode, by its
/// switches in Simple mode.
pub fn router_should_run(app: &AppHandle) -> bool {
    !is_simple(app) || app.state::<AppState>().router.config().enabled
}

/// Whether Full mode brings the routed VPNs up without waiting for traffic.
pub fn wants_routed_vpns(app: &AppHandle) -> bool {
    !is_simple(app) && app.state::<AppState>().router.config().connect_vpns_on_start
}

/// Fits the saved router config to the current mode. Call after anything that
/// changes the mode or replaces the config, before applying it.
pub fn fit_router_config(app: &AppHandle) {
    let state = app.state::<AppState>();
    let config = state.router.config();
    let fitted = config.clone().for_mode(is_simple(app), cfg!(windows));
    if fitted != config {
        state.router.store.update_or_log(fitted);
    }
    crate::networks::adopt_in(app);
    // The service may have come or gone since the switch was last set.
    let config = state.router.config();
    if cfg!(windows) && !is_simple(app) && config.networks {
        let fitted = config.clone().with_switch(config.switched_on(), crate::tun::available(app));
        if fitted != config {
            state.router.store.update_or_log(fitted);
        }
    } else if config.tun && !crate::tun::has_switch(app) {
        // A copy without the helper, after one that had it.
        state.router.store.modify_or_log(|c| c.tun = false);
    }
    // Full mode's switch was on, or the networks that led to tunnels went.
    if is_simple(app) && state.router.config().tunnels_allowed && !has_switch(&state) {
        let manual = any_manual_vpn(&state.db);
        state.router.store.modify_or_log(|c| switch_hidden(c, manual));
    }
}

/// After the UI mode changed: Full mode always runs the router, Simple mode
/// only when one of its switches is on.
pub async fn mode_changed(app: &AppHandle) {
    fit_router_config(app);
    // Also the system proxy: going to Full mode may have turned it off.
    if let Err(e) = crate::router::apply_change(app, true).await {
        log::warn!("router: {e}");
    }
    // Simple mode's switch means its tunnels are up; Full mode dials on demand.
    if is_simple(app) && is_on(app) {
        connect_routed(app);
    }
}

/// Fits router.json to the mode, then repairs a split write (VPN row saved
/// before router.json) after a crash.
pub fn reconcile_on_launch(app: &AppHandle) {
    fit_router_config(app);
    if !is_simple(app) { return; }
    let state = app.state::<AppState>();
    let config = state.router.config();
    let manual = any_manual_vpn(&state.db);
    if config.enabled != (network_on(&config) || manual) {
        state.router.store.modify_or_log(|c| vpn_switched(c, manual));
    }
}

/// The UI mode is Simple ("simple"); unset or "full" is the full app.
pub fn is_simple(app: &AppHandle) -> bool {
    app.try_state::<AppState>()
        .is_some_and(|state| state.settings.get().ui_mode.as_deref() == Some("simple"))
}

/// Simple mode's states, pinned: the people using it cannot repair a router
/// that comes up wrong, so a change here has to be deliberate.
#[cfg(test)]
mod tests {
    use super::*;

    /// (enabled, tunnels_allowed, set_system_proxy)
    fn config(state: (bool, bool, bool)) -> RouterConfig {
        RouterConfig {
            enabled: state.0,
            tunnels_allowed: state.1,
            set_system_proxy: state.2,
            ..RouterConfig::default()
        }
    }

    fn state(c: &RouterConfig) -> (bool, bool, bool) {
        (c.enabled, c.tunnels_allowed, c.set_system_proxy)
    }

    #[test]
    fn a_hidden_switch_is_off() {
        for (vpn, expected) in [(false, (false, false, true)), (true, (true, false, true))] {
            let mut c = config((true, true, true));
            switch_hidden(&mut c, vpn);
            assert_eq!(state(&c), expected);
        }
    }

    #[test]
    fn internal_network_switch() {
        for start in [(false, true, false), (false, false, true), (true, false, true), (true, true, true)] {
            for vpn_left_on in [false, true] {
                let mut c = config(start);
                network_switched(&mut c, true, vpn_left_on);
                assert_eq!(state(&c), (true, true, true), "on from {start:?}");
                assert!(network_on(&c));

                let mut c = config(start);
                network_switched(&mut c, false, vpn_left_on);
                // Off keeps the router only for a VPN, and never turns the
                // saved proxy choice off.
                assert_eq!(state(&c), (vpn_left_on, false, start.2), "off from {start:?}");
                assert!(!network_on(&c));
            }
        }
    }

    #[test]
    fn vpn_switch_never_changes_internal_network() {
        // Internal network off: the router follows the VPNs.
        let mut c = config((false, false, false));
        vpn_switched(&mut c, true);
        assert_eq!(state(&c), (true, false, true));
        vpn_switched(&mut c, false);
        assert_eq!(state(&c), (false, false, true));

        // Internal network on: it stays on whatever the VPNs do.
        for vpn_left_on in [true, false] {
            let mut c = config((true, true, true));
            vpn_switched(&mut c, vpn_left_on);
            assert_eq!(state(&c), (true, true, true));
        }
    }
}
