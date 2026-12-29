use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client;
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::known_hosts;
use crate::events::{HostKeyPending, HOST_KEY_MISMATCH_EVENT, HOST_KEY_PENDING_EVENT};

/// Registry of host-key confirmation prompts currently waiting on the frontend.
#[derive(Default, Clone)]
pub struct PendingHostKeyRequests(Arc<Mutex<HashMap<Uuid, oneshot::Sender<bool>>>>);

impl PendingHostKeyRequests {
    pub fn insert(&self, id: Uuid, tx: oneshot::Sender<bool>) {
        self.0.lock().unwrap().insert(id, tx);
    }

    pub fn resolve(&self, id: Uuid, accepted: bool) -> bool {
        if let Some(tx) = self.0.lock().unwrap().remove(&id) {
            let _ = tx.send(accepted);
            true
        } else {
            false
        }
    }
}

pub struct SshHandler {
    pub(super) app: AppHandle,
    pub(super) tunnel_id: Uuid,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) known_hosts: Arc<known_hosts::KnownHosts>,
    pub(super) pending: PendingHostKeyRequests,
}

impl client::Handler for SshHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // TOFU and direct copies pin raw host keys. Keep certificate trust disabled.
        let PublicKeyOrCertificate::PublicKey {
            key: server_public_key,
            ..
        } = server_key
        else {
            return Ok(false);
        };
        let key_id = format!("{}:{}", self.host, self.port);
        let openssh_key = server_public_key.to_openssh().unwrap_or_default();

        if let Some(matches) = self.known_hosts.check(&key_id, &openssh_key) {
            if matches {
                self.known_hosts.clear_mismatch(&key_id);
            } else {
                // Refused outright (TOFU); the record lets the UI show the user
                // both fingerprints and offer to forget the old key on purpose.
                let fingerprint = server_public_key.fingerprint(HashAlg::Sha256).to_string();
                let algorithm = server_public_key.algorithm().to_string();
                if let Some(mismatch) =
                    self.known_hosts
                        .record_mismatch(&key_id, &fingerprint, &algorithm)
                {
                    let _ = self.app.emit(HOST_KEY_MISMATCH_EVENT, mismatch);
                }
            }
            return Ok(matches);
        }

        // Unknown host key: block on an explicit user decision instead of the old
        // app's silent auto-trust. Frontend renders a confirm modal off this event.
        let fingerprint = server_public_key.fingerprint(HashAlg::Sha256).to_string();
        let algorithm = server_public_key.algorithm().to_string();
        let request_id = Uuid::new_v4();
        let (tx, rx) = oneshot::channel();
        self.pending.insert(request_id, tx);

        let _ = self.app.emit(
            HOST_KEY_PENDING_EVENT,
            HostKeyPending {
                request_id,
                tunnel_id: self.tunnel_id,
                host: self.host.clone(),
                port: self.port,
                fingerprint: fingerprint.clone(),
                algorithm: algorithm.clone(),
            },
        );
        crate::commands::show_for_question(&self.app, true);

        let accepted = tokio::time::timeout(Duration::from_secs(120), rx)
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or(false);

        if accepted {
            self.known_hosts
                .trust(&key_id, &openssh_key, &fingerprint, &algorithm);
        }

        Ok(accepted)
    }
}
