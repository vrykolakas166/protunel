//! The proxy router: config, the one switch, rules and the decision log.

use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::router::rules::{RouterRule, RuleAction, Target};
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
        error: state.router.start_error().or_else(|| state.router.proxy_error()),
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

/// What became of an address the person typed (`check_address`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressCheck {
    pub host: String,
    pub port: u16,
    pub action: RuleAction,
    /// The SSH or VPN connection it goes through.
    pub connection: Option<String>,
    pub connection_id: Option<uuid::Uuid>,
    /// Something answered there, by the way a browser would take.
    pub reached: bool,
    /// The connection's own trouble, or why nothing answered.
    pub message: Option<String>,
}

const CHECK_TIMEOUT: Duration = Duration::from_secs(8);

/// Tries an address the way a browser would: through the router's own port, with
/// its rules, its connections and their name servers.
#[tauri::command]
pub async fn check_address(state: State<'_, AppState>, address: String) -> Result<AddressCheck, String> {
    let (host, ports) = parse_address(&address).ok_or("not-an-address")?;
    let router = state.router.running_port().ok_or("off")?;
    let outcome = state.router.evaluate(&Target::from_host(&host, ports[0]), &state.vpns, &state.db).await;
    let (connection_id, connection) = match outcome.action {
        RuleAction::Tunnel => outcome.target_tunnel_id.and_then(|id| state.db.get(id).ok().flatten()).map(|t| (t.id, t.name)),
        RuleAction::Vpn => outcome.target_vpn_id.and_then(|id| state.db.get_vpn(id).ok().flatten()).map(|v| (v.id, v.name)),
        _ => None,
    }
    .unzip();
    let mut check = AddressCheck { host, port: ports[0], action: outcome.action, connection, connection_id, reached: false, message: None };
    if outcome.action == RuleAction::Block {
        return Ok(check);
    }
    for port in ports {
        match tokio::time::timeout(CHECK_TIMEOUT, dial_through(router, &check.host, port)).await {
            Ok(Ok(())) => {
                (check.port, check.reached, check.message) = (port, true, None);
                break;
            }
            Ok(Err(e)) => check.message = Some(e.to_string()),
            Err(_) => check.message = Some("timed out".into()),
        }
    }
    if !check.reached {
        // The router knows why; its answer to a program is only a number.
        let said = state.router.decisions().into_iter().find(|d| d.host == check.host).map(|d| d.outcome);
        check.message = said.filter(|s| s != "ok").or(check.message);
    }
    Ok(check)
}

/// Host and the ports to try, from a pasted link or a bare name. `None`: neither.
fn parse_address(text: &str) -> Option<(String, Vec<u16>)> {
    let text = text.trim();
    let (scheme, rest) = text.split_once("://").map_or((None, text), |(s, r)| (Some(s.to_ascii_lowercase()), r));
    let rest = rest.split(['/', '?', '#']).next()?;
    let rest = rest.rsplit('@').next()?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') || host.ends_with(']') => (host, Some(port.parse::<u16>().ok().filter(|p| *p > 0)?)),
        _ => (rest, None),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_lowercase();
    let known = host.parse::<std::net::IpAddr>().is_ok();
    let label = |l: &str| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    if !known && (host.len() > 253 || !host.split('.').all(label)) {
        return None;
    }
    let ports = match (port, scheme.as_deref()) {
        (Some(port), _) => vec![port],
        (None, Some("http")) => vec![80],
        (None, None) => vec![443, 80],
        _ => vec![443],
    };
    Some((host, ports))
}

/// Opens and closes one SOCKS5 connection.
async fn dial_through(router: u16, host: &str, port: u16) -> std::io::Result<()> {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", router)).await?;
    stream.write_all(&[5, 1, 0]).await?;
    let mut hello = [0; 2];
    stream.read_exact(&mut hello).await?;
    let mut ask = vec![5, 1, 0, 3, host.len() as u8];
    ask.extend(host.as_bytes());
    ask.extend(port.to_be_bytes());
    stream.write_all(&ask).await?;
    let mut answer = [0; 2];
    stream.read_exact(&mut answer).await?;
    if answer[1] == 0 { Ok(()) } else { Err(std::io::Error::other("no answer")) }
}

#[cfg(test)]
mod tests {
    use super::parse_address;

    #[test]
    fn addresses_people_paste() {
        let ok = |text: &str| parse_address(text).unwrap();
        assert_eq!(ok(" https://Jira.corp.example/browse/A-1?x=1 "), ("jira.corp.example".into(), vec![443]));
        assert_eq!(ok("http://10.20.0.5:8080/x"), ("10.20.0.5".into(), vec![8080]));
        assert_eq!(ok("http://wiki"), ("wiki".into(), vec![80]));
        assert_eq!(ok("wiki.corp.example."), ("wiki.corp.example".into(), vec![443, 80]));
        assert_eq!(ok("https://user:pass@wiki.corp.example/"), ("wiki.corp.example".into(), vec![443]));
        assert_eq!(ok("https://[fd00::1]:8443/"), ("fd00::1".into(), vec![8443]));
        assert_eq!(ok("fd00::1"), ("fd00::1".into(), vec![443, 80]));
        for bad in ["", "https://", "not an address", "wiki:port", "wiki:0", "a..b"] {
            assert!(parse_address(bad).is_none(), "{bad}");
        }
    }
}
