//! The per-VPN supervisor: runs the plugin, bridges its packet channel to a
//! userspace network stack, and restarts it after a retryable failure.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use protunel_netstack::{IpCidr, NetStack, StackConfig};
use protunel_plugin::{
    encode_frame, host_handshake_async, AnswerMessage, AsyncControlReader, AsyncControlWriter,
    FrameDecoder, HostToPlugin, NetworkMessage, Phase, PluginToHost, PromptField,
    PromptFieldKind, ProtocolRange, StartMessage, StateError,
};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{emit_status, emit_status_error, plugins, process, PromptReply, VpnPrompt};
use crate::events::{TunnelStatus, VpnPromptClosed, VPN_PROMPT_CLOSED_EVENT, VPN_PROMPT_EVENT};
use crate::vpn_secrets::{self, OsVault};
use crate::AppState;

/// Spec timeouts (section 5): handshake, connect, stop.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long a plugin's question waits for the person (spec 5).
const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);
/// Packets queued between the plugin and the stack before tail-drop.
const PACKET_QUEUE: usize = 1024;
/// A session that stayed up this long resets the retry counter.
const STABLE_AFTER: Duration = Duration::from_secs(60);

use crate::retry::backoff;

/// How one plugin run ended.
enum RunEnd {
    /// The user stopped it.
    Cancelled,
    /// Worth another go after a backoff.
    Retry(String),
    /// Retrying cannot help (bad credentials, missing plugin, needs input).
    Fatal(String),
    Identity(StateError),
}

pub fn spawn_supervisor(
    app: AppHandle,
    id: Uuid,
    cancel: CancellationToken,
    generation: u64,
    stack_tx: watch::Sender<Option<NetStack>>,
) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let vpns = &state.vpns;
        let mut attempt: u32 = 0;
        loop {
            attempt += 1;
            emit_status(&app, vpns, id, TunnelStatus::Connecting, None, Vec::new());
            let started = Instant::now();
            let end = run_once(&app, id, &cancel, &stack_tx).await;
            stack_tx.send_replace(None);
            if started.elapsed() >= STABLE_AFTER {
                attempt = 1;
            }
            match end {
                RunEnd::Cancelled => {
                    emit_status(&app, vpns, id, TunnelStatus::Disconnected, None, Vec::new());
                    break;
                }
                RunEnd::Fatal(msg) => {
                    log::warn!("vpn {id}: {msg}");
                    emit_status(&app, vpns, id, TunnelStatus::Error, Some(msg), Vec::new());
                    break;
                }
                RunEnd::Identity(err) => {
                    emit_status_error(&app, vpns, id, TunnelStatus::Error, Some(err.message.clone()), Vec::new(), Some(&err));
                    crate::commands::show_for_question(&app, false);
                    break;
                }
                RunEnd::Retry(msg) => {
                    log::info!("vpn {id}: {msg}; retrying");
                    emit_status(&app, vpns, id, TunnelStatus::Reconnecting, Some(msg), Vec::new());
                    tokio::select! {
                        _ = cancel.cancelled() => {
                            emit_status(&app, vpns, id, TunnelStatus::Disconnected, None, Vec::new());
                            break;
                        }
                        _ = tokio::time::sleep(backoff(attempt)) => {}
                    }
                }
            }
        }
        vpns.clear(id, generation);
    });
}

fn parse_cidr(text: &str) -> Option<IpCidr> {
    let (addr, prefix) = text.split_once('/')?;
    let addr: IpAddr = addr.trim().parse().ok()?;
    IpCidr::try_new(addr, prefix.trim().parse().ok()?).ok()
}

/// A plugin asks for a password it already had only when the server refused it.
fn asks_again(fields: &[PromptField], given: &BTreeSet<String>) -> bool {
    fields.iter().any(|f| f.kind == PromptFieldKind::Password && given.contains(&f.name))
}

fn error_end(err: &StateError) -> RunEnd {
    if matches!(err.code.as_str(), "untrusted_server" | "server_identity_changed") {
        return RunEnd::Identity(err.clone());
    }
    let msg = err.message.clone();
    if err.retryable && !err.interactive {
        RunEnd::Retry(msg)
    } else {
        RunEnd::Fatal(msg)
    }
}

async fn run_once(
    app: &AppHandle,
    id: Uuid,
    cancel: &CancellationToken,
    stack_tx: &watch::Sender<Option<NetStack>>,
) -> RunEnd {
    let state = app.state::<AppState>();
    // Re-read on every attempt, so a retry never uses stale config or secrets.
    let vpn = match state.db.get_vpn(id) {
        Ok(Some(v)) => v,
        Ok(None) => return RunEnd::Fatal("this VPN no longer exists".into()),
        Err(e) => return RunEnd::Fatal(e.to_string()),
    };
    if !vpn.ready {
        return RunEnd::Fatal("this VPN needs your details first".into());
    }
    let vpn_name = vpn.name.clone();
    let Some(plugin) = plugins::installed(&state.plugins_dir).remove(&vpn.plugin_id) else {
        return RunEnd::Fatal(format!("plugin \"{}\" is not installed", vpn.plugin_id));
    };
    if let Err(e) = plugin.verify_before_run(&state.plugin_book) {
        return RunEnd::Fatal(e);
    }
    let executable = match plugin.executable() {
        Ok(p) => p,
        Err(e) => return RunEnd::Fatal(e),
    };
    let secrets = match vpn_secrets::get(&state.db, &OsVault, id) {
        Ok(s) => s.map(|s| s.as_map().clone()).unwrap_or_default(),
        Err(e) => return RunEnd::Fatal(e.to_string()),
    };
    let config = match vpn.config {
        serde_json::Value::Object(map) => map,
        _ => return RunEnd::Fatal("this VPN's settings are unreadable; import it again".into()),
    };

    let spawned = match process::spawn(&executable).await {
        Ok(s) => s,
        Err(e) => return RunEnd::Fatal(format!("cannot start {}: {e}", plugin.manifest.name)),
    };
    let process::Spawned {
        mut child,
        stdin,
        stdout,
        packets,
        #[cfg(windows)]
        job: _job,
        // Bound, not dropped: the plugin's scratch folder lives until it exits.
        cwd: _cwd,
    } = spawned;
    let mut reader = AsyncControlReader::new(BufReader::new(stdout));
    let mut writer = AsyncControlWriter::new(stdin);

    let hello = tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        host_handshake_async(
            reader.inner_mut(),
            writer.inner_mut(),
            ProtocolRange::v1(),
            &[],
            Some(&vpn.plugin_id),
        ),
    )
    .await;
    match hello {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            let _ = child.kill().await;
            return RunEnd::Fatal(format!("{} did not start correctly: {e}", plugin.manifest.name));
        }
        Err(_) => {
            let _ = child.kill().await;
            return RunEnd::Fatal(format!("{} did not answer", plugin.manifest.name));
        }
    }

    // Names of the passwords the plugin has had, to tell a second question from a first.
    let mut given: BTreeSet<String> = secrets.iter().filter(|(_, v)| !v.is_empty()).map(|(k, _)| k.clone()).collect();
    let start = HostToPlugin::Start(StartMessage {
        config,
        secrets,
        session_token: None,
    });
    if let Err(e) = writer.write_message(&start).await {
        let _ = child.kill().await;
        return RunEnd::Retry(e.to_string());
    }

    // Control messages are read in their own task: reading a line is not
    // cancel-safe, so it must never sit inside a select! that drops it.
    let (msg_tx, mut msg_rx) = mpsc::channel::<PluginToHost>(64);
    let reader_task = tokio::spawn(async move {
        while let Ok(Some(msg)) = reader.read_message::<PluginToHost>().await {
            if msg_tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    // Packet bridge: plugin -> inbound -> stack, stack -> outbound -> plugin.
    let (inbound_tx, inbound_rx) = mpsc::channel::<Vec<u8>>(PACKET_QUEUE);
    let (outbound_tx, mut outbound_rx) = mpsc::channel::<Vec<u8>>(PACKET_QUEUE);
    let mut inbound_rx = Some(inbound_rx);
    let mut outbound_tx = Some(outbound_tx);
    let bridge = {
        let (mut rd, mut wr) = tokio::io::split(packets);
        let up = tokio::spawn(async move {
            let mut decoder = FrameDecoder::new();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = match rd.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                decoder.push(&buf[..n]);
                loop {
                    match decoder.next_frame() {
                        // Full queue: drop, TCP inside will slow down.
                        Ok(Some(frame)) => {
                            let _ = inbound_tx.try_send(frame);
                        }
                        Ok(None) => break,
                        Err(_) => return,
                    }
                }
            }
        });
        let down = tokio::spawn(async move {
            while let Some(packet) = outbound_rx.recv().await {
                let Ok(frame) = encode_frame(&packet, protunel_plugin::DEFAULT_EFFECTIVE_MTU) else {
                    continue;
                };
                if wr.write_all(&frame).await.is_err() {
                    break;
                }
            }
        });
        (up, down)
    };

    let mut stack: Option<NetStack> = None;
    let mut network: Option<NetworkMessage> = None;
    let connect_deadline = tokio::time::sleep(CONNECT_TIMEOUT);
    tokio::pin!(connect_deadline);
    let prompt_deadline = tokio::time::sleep(PROMPT_TIMEOUT);
    tokio::pin!(prompt_deadline);
    let mut connected = false;
    // The open question: its id and where the reply arrives.
    let mut pending: Option<(String, tokio::sync::oneshot::Receiver<PromptReply>)> = None;
    let close_prompt = |app: &AppHandle| {
        state.vpns.drop_prompt(id);
        let _ = tauri::Emitter::emit(app, VPN_PROMPT_CLOSED_EVENT, VpnPromptClosed { vpn_id: id });
    };

    let end = loop {
        tokio::select! {
            _ = cancel.cancelled() => break RunEnd::Cancelled,
            // Waiting for the person does not count against the server.
            _ = &mut connect_deadline, if !connected && pending.is_none() => {
                break RunEnd::Retry("the VPN server did not answer in time".into());
            }
            _ = &mut prompt_deadline, if pending.is_some() => {
                break RunEnd::Fatal("the sign-in question was not answered in time".into());
            }
            reply = async { (&mut pending.as_mut().expect("guarded").1).await }, if pending.is_some() => {
                let (prompt_id, _) = pending.take().expect("guarded");
                match reply {
                    Ok(Some(values)) => {
                        given.extend(values.keys().cloned());
                        let answer = HostToPlugin::Answer(AnswerMessage { id: prompt_id, values });
                        if let Err(e) = writer.write_message(&answer).await {
                            break RunEnd::Retry(e.to_string());
                        }
                        connect_deadline.as_mut().reset(tokio::time::Instant::now() + CONNECT_TIMEOUT);
                    }
                    _ => break RunEnd::Fatal("sign-in cancelled".into()),
                }
            }
            msg = msg_rx.recv() => {
                let Some(msg) = msg else {
                    break RunEnd::Retry(format!("{} stopped unexpectedly", plugin.manifest.name));
                };
                match msg {
                    PluginToHost::Network(net) => {
                        let addrs: Vec<IpCidr> = net.addresses.iter().filter_map(|a| parse_cidr(a)).collect();
                        if addrs.is_empty() {
                            break RunEnd::Fatal("the VPN server assigned no usable address".into());
                        }
                        match &stack {
                            Some(s) => s.set_addresses(addrs),
                            None => {
                                let mut cfg = StackConfig::new(addrs, net.mtu as usize);
                                if cfg.mtu == 0 {
                                    cfg = StackConfig::new(cfg.addresses, 1500);
                                }
                                if let (Some(rx), Some(tx)) = (inbound_rx.take(), outbound_tx.take()) {
                                    stack = Some(NetStack::spawn(cfg, rx, tx));
                                }
                            }
                        }
                        let nets = super::networks_of(&net.addresses);
                        if let Err(e) = state.db.set_vpn_networks(id, &nets) {
                            log::warn!("vpn {id}: cannot record its networks: {e}");
                        }
                        crate::tun::refresh(app);
                        let servers = net.dns_servers.iter().filter_map(|s| s.parse().ok()).collect();
                        state.vpns.set_net(id, servers);
                        network = Some(net);
                    }
                    PluginToHost::State(s) => match s.phase {
                        Phase::Connected => {
                            let Some(st) = &stack else {
                                break RunEnd::Fatal("the plugin connected without reporting its network".into());
                            };
                            connected = true;
                            stack_tx.send_replace(Some(st.clone()));
                            let addresses = network.as_ref().map(|n| n.addresses.clone()).unwrap_or_default();
                            emit_status(app, &state.vpns, id, TunnelStatus::Connected, None, addresses);
                        }
                        Phase::Reconnecting => {
                            stack_tx.send_replace(None);
                            if let Some(st) = &stack {
                                st.abort_all();
                            }
                            let msg = s.error.as_ref().map(|e| e.message.clone());
                            emit_status(app, &state.vpns, id, TunnelStatus::Reconnecting, msg, Vec::new());
                        }
                        Phase::Connecting => {}
                        Phase::Disconnected => {
                            break match &s.error {
                                Some(err) => error_end(err),
                                None => RunEnd::Retry("the VPN disconnected".into()),
                            };
                        }
                    },
                    PluginToHost::Prompt(p) => {
                        let prompt = VpnPrompt {
                            vpn_id: id,
                            vpn_name: vpn_name.clone(),
                            prompt_id: p.id.clone(),
                            message: p.message,
                            refused: asks_again(&p.fields, &given),
                            fields: p.fields,
                        };
                        let rx = state.vpns.add_prompt(prompt.clone());
                        pending = Some((p.id, rx));
                        prompt_deadline.as_mut().reset(tokio::time::Instant::now() + PROMPT_TIMEOUT);
                        let _ = tauri::Emitter::emit(app, VPN_PROMPT_EVENT, prompt);
                        crate::commands::show_for_question(app, false);
                    }
                    PluginToHost::AuthWebview(_) => {
                        break RunEnd::Fatal("this VPN asks for a browser sign-in, which protunel cannot show yet".into());
                    }
                    PluginToHost::Log(l) => log::debug!("vpn {id} [{:?}] {}", l.level, l.message),
                    PluginToHost::Hello(_) | PluginToHost::Session(_) | PluginToHost::Stats(_) => {}
                }
            }
        }
    };

    if pending.is_some() {
        close_prompt(app);
    }
    state.vpns.clear_net(id);
    if let Some(st) = &stack {
        st.abort_all();
    }
    // Graceful stop: `stop`, then stdin EOF, then kill after the grace period.
    let _ = writer.write_message(&HostToPlugin::Stop).await;
    drop(writer);
    if tokio::time::timeout(STOP_GRACE, child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
    reader_task.abort();
    bridge.0.abort();
    bridge.1.abort();
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_password_already_given_was_refused() {
        let field = |name: &str, kind| PromptField { name: name.into(), kind, label: String::new(), options: None, default: None, required: None };
        let given = BTreeSet::from(["password".to_string(), "otp".to_string()]);
        let password = field("password", PromptFieldKind::Password);
        assert!(asks_again(std::slice::from_ref(&password), &given));
        assert!(!asks_again(&[password], &BTreeSet::new()), "nothing saved: the first question");
        assert!(!asks_again(&[field("otp", PromptFieldKind::Otp)], &given), "codes are asked for every time");
    }
}
