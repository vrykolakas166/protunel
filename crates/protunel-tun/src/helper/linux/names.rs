//! Leads lookups of the listed names to the engine. With systemd-resolved, by
//! telling it which names belong to the card; otherwise with `redirect`. Both go
//! away with the card or this process.

use std::process::{Command, Stdio};

use protunel_tun::linux::resolv;
use protunel_tun::proto::{CARD, CARD_ADDRESS};

use super::dns::{Forwarder, Table};
use super::redirect::Redirect;

const RESOLVECTL: &str = "/usr/bin/resolvectl";

pub struct Names {
    resolved: bool,
    table: Table,
    /// Before the forwarder it leads to.
    redirect: Option<Redirect>,
    forwarder: Forwarder,
}

impl Names {
    pub fn new(names: Vec<String>, except: Vec<String>) -> Result<Self, String> {
        let resolved = resolv::resolved_runs();
        let table = Table { names, except, servers: resolv::servers(resolved) };
        let forwarder = Forwarder::new(resolved, table.clone()).map_err(|e| format!("listening for lookups: {e}"))?;
        let mut new = Self { resolved, table, redirect: None, forwarder };
        new.steer()?;
        Ok(new)
    }

    fn steer(&mut self) -> Result<(), String> {
        if self.resolved {
            let domains = self.table.names.iter().map(|n| format!("~{}", n.trim_start_matches('.')));
            resolvectl(["default-route".into(), CARD.into(), "no".into()])?;
            resolvectl(["domain".into(), CARD.into()].into_iter().chain(domains))?;
            return resolvectl(["dns".into(), CARD.into(), CARD_ADDRESS.to_string()]);
        }
        if self.table.servers.is_empty() {
            return Err("/etc/resolv.conf names no server".into());
        }
        // The old table has the same name.
        self.redirect = None;
        self.redirect = Some(Redirect::new(&self.table.servers, self.forwarder.port_v4, self.forwarder.port_v6)?);
        Ok(())
    }

    /// Follows the machine to other name servers. `None` when it has to be
    /// built anew.
    pub fn refresh(&mut self) -> Option<Result<(), String>> {
        if resolv::resolved_runs() != self.resolved {
            return None;
        }
        let servers = resolv::servers(self.resolved);
        // Empty while the network is changing.
        if servers.is_empty() || servers == self.table.servers {
            return Some(Ok(()));
        }
        self.table.servers = servers;
        self.forwarder.set(self.table.clone());
        let done = if self.resolved { Ok(()) } else { self.steer() };
        if done.is_err() {
            // So the next look tries again.
            self.table.servers.clear();
        }
        Some(done)
    }

    pub fn lists(&self) -> (Vec<String>, Vec<String>) {
        (self.table.names.clone(), self.table.except.clone())
    }
}

impl Drop for Names {
    fn drop(&mut self) {
        if self.resolved {
            // Fails when the card is gone, and its settings with it.
            let _ = resolvectl(["revert".into(), CARD.into()]);
        }
    }
}

/// The names in it went through `names::parse`, and none starts with a dash.
fn resolvectl(arguments: impl IntoIterator<Item = String>) -> Result<(), String> {
    let done = Command::new(RESOLVECTL)
        .args(arguments)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("{RESOLVECTL}: {e}"))?;
    if done.status.success() {
        return Ok(());
    }
    let why: String = String::from_utf8_lossy(&done.stderr).trim().chars().take(300).collect();
    Err(format!("systemd-resolved: {why}"))
}
