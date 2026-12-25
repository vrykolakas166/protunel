//! The worker's hold on the network service and the engine, on Windows.

use std::path::Path;
use std::process::Stdio;

use protunel_tun::proto::{Reply, Request};
use protunel_tun::win::client::{self, Client, Failure};
use tauri::AppHandle;
use tokio::process::Child;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use super::worker::{other, Fault};
use super::Problem;
use crate::vpn::process::{scrub, win::Job, win::SPAWN_LOCK};

/// The service starts without asking, so every card gets a fresh conversation.
pub const KEPT: bool = false;
/// In messages.
pub const NAME: &str = "the network service";

/// Dropping this removes the card.
pub struct Helper {
    client: Client,
    pub replies: UnboundedReceiver<Result<Reply, String>>,
}

pub async fn connect(_app: &AppHandle) -> Result<Helper, Fault> {
    let (client, mut from_helper) =
        tauri::async_runtime::spawn_blocking(client::connect).await.map_err(other)?.map_err(|e| match e {
            Failure::NotInstalled => (Problem::HelperMissing, String::new()),
            Failure::Outdated => (Problem::HelperOutdated, String::new()),
            Failure::Busy => (Problem::Busy, String::new()),
            Failure::Other(e) => other(e),
        })?;
    let (tx, replies) = unbounded_channel();
    std::thread::spawn(move || loop {
        let reply = from_helper.recv();
        let last = reply.is_err();
        if tx.send(reply).is_err() || last {
            break;
        }
    });
    Ok(Helper { client, replies })
}

/// Never asked: none is kept.
pub fn usable(helper: Helper) -> Option<Helper> {
    Some(helper)
}

impl Helper {
    pub fn send(&self, request: &Request) -> Result<(), Fault> {
        self.client.send(request).map_err(other)
    }

    pub fn start_engine(&mut self, app: &AppHandle, config: &Path, folder: &Path) -> Result<Engine, Fault> {
        let engine = super::install::resource(app, "protunel-tun-engine.exe").map_err(other)?;
        let mut command = tokio::process::Command::new(engine);
        scrub(&mut command, folder);
        command.arg(config).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        let job = Job::new().map_err(other)?;
        let child = {
            // Not while a plugin's pipe is inheritable (`vpn::process::spawn`).
            let _guard = SPAWN_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            command.spawn().map_err(|e| other(format!("starting the engine: {e}")))?
        };
        if let Some(handle) = child.raw_handle() {
            job.assign(handle).map_err(other)?;
        }
        Ok(Engine { child, _job: job })
    }
}

pub struct Engine {
    pub child: Child,
    _job: Job,
}
