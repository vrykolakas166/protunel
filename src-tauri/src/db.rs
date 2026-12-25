use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;
use uuid::Uuid;

use crate::networks::{Entry, Route};
use crate::router::rules::{RouterRule, RuleAction, RuleKind};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AuthMethod {
    Password,
    PrivateKey { path: String },
    Agent,
}

impl AuthMethod {
    fn kind(&self) -> &'static str {
        match self {
            AuthMethod::Password => "password",
            AuthMethod::PrivateKey { .. } => "private_key",
            AuthMethod::Agent => "agent",
        }
    }

    fn key_path(&self) -> Option<&str> {
        match self {
            AuthMethod::PrivateKey { path } => Some(path.as_str()),
            _ => None,
        }
    }

    fn from_row(kind: &str, key_path: Option<String>) -> Self {
        match kind {
            "private_key" => AuthMethod::PrivateKey {
                path: key_path.unwrap_or_default(),
            },
            "agent" => AuthMethod::Agent,
            _ => AuthMethod::Password,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tunnel {
    pub id: Uuid,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthMethod,
    pub local_socks_port: u16,
    pub auto_connect: bool,
    #[serde(default)]
    pub forwards: Vec<PortForward>,
    #[serde(default)]
    pub jump_tunnel_id: Option<Uuid>,
    #[serde(default = "default_socks_enabled")]
    pub socks_enabled: bool,
    /// One-level folder the host is shown under (WinSCP-style). None: ungrouped.
    #[serde(default)]
    pub group: Option<String>,
    /// Remote directories to offer first when browsing files on this host
    /// (WinSCP's RemoteDirectory on import). Like `position`, `update` never
    /// touches it: the form doesn't edit it, so an edit can't wipe it.
    #[serde(default)]
    pub bookmarks: Vec<String>,
}

fn default_socks_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortForward {
    pub id: Uuid,
    pub tunnel_id: Uuid,
    pub remote_host: String,
    pub remote_port: u16,
    pub local_port: u16,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortForwardInput {
    pub remote_host: String,
    pub remote_port: u16,
    pub local_port: u16,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelInput {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthMethod,
    pub local_socks_port: u16,
    pub auto_connect: bool,
    #[serde(default)]
    pub jump_tunnel_id: Option<Uuid>,
    #[serde(default = "default_socks_enabled")]
    pub socks_enabled: bool,
    #[serde(default)]
    pub group: Option<String>,
}

fn bookmarks_json(bookmarks: &[String]) -> Option<String> {
    (!bookmarks.is_empty()).then(|| serde_json::to_string(bookmarks).unwrap_or_default())
}

/// A group name as stored: trimmed, and blank means no group.
pub fn clean_group(group: Option<String>) -> Option<String> {
    group.map(|g| g.trim().to_string()).filter(|g| !g.is_empty())
}

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS tunnels (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        host TEXT NOT NULL,
        port INTEGER NOT NULL,
        username TEXT NOT NULL,
        auth_kind TEXT NOT NULL,
        auth_key_path TEXT,
        local_socks_port INTEGER NOT NULL,
        auto_connect INTEGER NOT NULL DEFAULT 0,
        jump_tunnel_id TEXT,
        socks_enabled INTEGER NOT NULL DEFAULT 1,
        position INTEGER NOT NULL DEFAULT 0,
        group_name TEXT,
        bookmarks TEXT
    );
    CREATE TABLE IF NOT EXISTS port_forwards (
        id TEXT PRIMARY KEY,
        tunnel_id TEXT NOT NULL,
        remote_host TEXT NOT NULL,
        remote_port INTEGER NOT NULL,
        local_port INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS router_rules (
        id TEXT PRIMARY KEY,
        position INTEGER NOT NULL,
        enabled INTEGER NOT NULL DEFAULT 1,
        kind TEXT NOT NULL,
        pattern TEXT NOT NULL,
        port INTEGER,
        action TEXT NOT NULL,
        target_tunnel_id TEXT
    );
    CREATE TABLE IF NOT EXISTS vpn_connections (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        plugin_id TEXT NOT NULL,
        config TEXT NOT NULL,
        group_name TEXT,
        position INTEGER NOT NULL DEFAULT 0,
        ready INTEGER NOT NULL DEFAULT 1,
        dns_servers TEXT,
        networks TEXT,
        manual_on INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS vpn_secrets (
        vpn_id TEXT PRIMARY KEY,
        format INTEGER NOT NULL,
        nonce BLOB NOT NULL,
        ciphertext BLOB NOT NULL
    );
    CREATE TABLE IF NOT EXISTS networks (
        network TEXT PRIMARY KEY,
        kind TEXT NOT NULL,
        target_id TEXT
    );
";

fn migrate(conn: &Connection) {
    let _ = conn.execute("ALTER TABLE tunnels ADD COLUMN jump_tunnel_id TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE tunnels ADD COLUMN socks_enabled INTEGER NOT NULL DEFAULT 1",
        [],
    );
    // Display order, set by drag-and-drop. Existing rows all start at 0, which
    // `ORDER BY position, name` turns into the old alphabetical order.
    let _ = conn.execute(
        "ALTER TABLE tunnels ADD COLUMN position INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute("ALTER TABLE tunnels ADD COLUMN group_name TEXT", []);
    let _ = conn.execute("ALTER TABLE tunnels ADD COLUMN bookmarks TEXT", []);
    let _ = conn.execute("ALTER TABLE router_rules ADD COLUMN target_vpn_id TEXT", []);
    let _ = conn.execute("ALTER TABLE vpn_connections ADD COLUMN ready INTEGER NOT NULL DEFAULT 1", []);
    let _ = conn.execute("ALTER TABLE vpn_connections ADD COLUMN dns_servers TEXT", []);
    let _ = conn.execute("ALTER TABLE vpn_connections ADD COLUMN networks TEXT", []);
    let _ = conn.execute("ALTER TABLE vpn_connections ADD COLUMN manual_on INTEGER NOT NULL DEFAULT 0", []);
}

/// One `vpn_secrets` row: AES-256-GCM ciphertext of a VPN's secret map.
#[derive(Debug, Clone, PartialEq)]
pub struct VpnSecretBlob {
    pub format: i64,
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

/// A VPN connection run by a plugin (`vpn/`). Not a tunnel: no SSH host, no
/// host key, no forwards. Its secrets live in `vpn_secrets` (`vpn_secrets.rs`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnConnection {
    pub id: Uuid,
    pub name: String,
    pub plugin_id: String,
    /// The plugin's config object from `--parse`, never any secret.
    pub config: serde_json::Value,
    #[serde(default)]
    pub group: Option<String>,
    /// False for a VPN made from an administrator's export until the person
    /// adds their own part (profile, account): it cannot connect before.
    #[serde(default = "crate::db::yes")]
    pub ready: bool,
    /// Name servers typed by the user. Empty: use the ones the VPN pushes.
    #[serde(default)]
    pub dns_servers: Vec<String>,
    /// The networks the server put this VPN on, as of its last connect
    /// ("10.20.0.0/24"). Written only by the VPN session, never by edits.
    #[serde(default)]
    pub networks: Vec<String>,
    /// The person's own on/off choice in Simple mode.
    #[serde(default)]
    pub manual_on: bool,
}

pub(crate) fn yes() -> bool {
    true
}

const VPN_COLUMNS: &str = "id, name, plugin_id, config, group_name, ready, dns_servers, networks, manual_on";

fn row_to_vpn(row: &rusqlite::Row) -> rusqlite::Result<VpnConnection> {
    let id: String = row.get(0)?;
    let config: String = row.get(3)?;
    Ok(VpnConnection {
        id: Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::nil()),
        name: row.get(1)?,
        plugin_id: row.get(2)?,
        config: serde_json::from_str(&config).unwrap_or(serde_json::Value::Null),
        group: row.get(4)?,
        ready: row.get(5)?,
        dns_servers: row
            .get::<_, Option<String>>(6)?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        networks: row
            .get::<_, Option<String>>(7)?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        manual_on: row.get(8)?,
    })
}

const FORWARD_COLUMNS: &str = "id, tunnel_id, remote_host, remote_port, local_port";

fn row_to_forward(row: &rusqlite::Row) -> rusqlite::Result<PortForward> {
    let id: String = row.get(0)?;
    let tunnel_id: String = row.get(1)?;
    Ok(PortForward {
        id: Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::nil()),
        tunnel_id: Uuid::parse_str(&tunnel_id).unwrap_or_else(|_| Uuid::nil()),
        remote_host: row.get(2)?,
        remote_port: row.get(3)?,
        local_port: row.get(4)?,
    })
}

const RULE_COLUMNS: &str =
    "id, position, enabled, kind, pattern, port, action, target_tunnel_id, target_vpn_id";

fn row_to_rule(row: &rusqlite::Row) -> rusqlite::Result<RouterRule> {
    let id: String = row.get(0)?;
    let kind: String = row.get(3)?;
    let action: String = row.get(6)?;
    let target_tunnel_id: Option<String> = row.get(7)?;
    let target_vpn_id: Option<String> = row.get(8)?;
    Ok(RouterRule {
        id: Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::nil()),
        position: row.get(1)?,
        enabled: row.get(2)?,
        kind: RuleKind::from_str(&kind),
        pattern: row.get(4)?,
        port: row.get(5)?,
        action: RuleAction::from_str(&action),
        target_tunnel_id: target_tunnel_id.and_then(|s| Uuid::parse_str(&s).ok()),
        target_vpn_id: target_vpn_id.and_then(|s| Uuid::parse_str(&s).ok()),
    })
}

const COLUMNS: &str = "id, name, host, port, username, auth_kind, auth_key_path, local_socks_port, auto_connect, jump_tunnel_id, socks_enabled, group_name, bookmarks";

fn row_to_tunnel(row: &rusqlite::Row) -> rusqlite::Result<Tunnel> {
    let id: String = row.get(0)?;
    let auth_kind: String = row.get(5)?;
    let auth_key_path: Option<String> = row.get(6)?;
    let jump_tunnel_id: Option<String> = row.get(9)?;
    Ok(Tunnel {
        id: Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::nil()),
        name: row.get(1)?,
        host: row.get(2)?,
        port: row.get(3)?,
        username: row.get(4)?,
        auth: AuthMethod::from_row(&auth_kind, auth_key_path),
        local_socks_port: row.get(7)?,
        auto_connect: row.get(8)?,
        forwards: Vec::new(),
        jump_tunnel_id: jump_tunnel_id.and_then(|s| Uuid::parse_str(&s).ok()),
        socks_enabled: row.get(10)?,
        group: row.get(11)?,
        bookmarks: row
            .get::<_, Option<String>>(12)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default(),
    })
}

pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn list(&self) -> rusqlite::Result<Vec<Tunnel>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM tunnels ORDER BY position, name"))?;
        let mut tunnels: Vec<Tunnel> = stmt.query_map([], row_to_tunnel)?.collect::<rusqlite::Result<_>>()?;

        let mut forward_stmt =
            conn.prepare(&format!("SELECT {FORWARD_COLUMNS} FROM port_forwards"))?;
        let forwards: Vec<PortForward> = forward_stmt
            .query_map([], row_to_forward)?
            .collect::<rusqlite::Result<_>>()?;

        for tunnel in &mut tunnels {
            tunnel.forwards = forwards.iter().filter(|f| f.tunnel_id == tunnel.id).cloned().collect();
        }
        Ok(tunnels)
    }

    pub fn get(&self, id: Uuid) -> rusqlite::Result<Option<Tunnel>> {
        let conn = self.conn.lock().unwrap();
        let tunnel = conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM tunnels WHERE id = ?1"),
                params![id.to_string()],
                row_to_tunnel,
            )
            .optional()?;

        let Some(mut tunnel) = tunnel else {
            return Ok(None);
        };
        let mut stmt =
            conn.prepare(&format!("SELECT {FORWARD_COLUMNS} FROM port_forwards WHERE tunnel_id = ?1"))?;
        tunnel.forwards = stmt
            .query_map(params![id.to_string()], row_to_forward)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(tunnel))
    }

    pub fn insert(&self, t: &Tunnel) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tunnels (id, name, host, port, username, auth_kind, auth_key_path, local_socks_port, auto_connect, jump_tunnel_id, socks_enabled, group_name, bookmarks, position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                     (SELECT COALESCE(MAX(position), -1) + 1 FROM tunnels))",
            params![
                t.id.to_string(),
                t.name,
                t.host,
                t.port,
                t.username,
                t.auth.kind(),
                t.auth.key_path(),
                t.local_socks_port,
                t.auto_connect,
                t.jump_tunnel_id.map(|id| id.to_string()),
                t.socks_enabled,
                t.group,
                bookmarks_json(&t.bookmarks),
            ],
        )?;
        Ok(())
    }

    pub fn update(&self, t: &Tunnel) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE tunnels SET name=?2, host=?3, port=?4, username=?5, auth_kind=?6, auth_key_path=?7, local_socks_port=?8, auto_connect=?9, jump_tunnel_id=?10, socks_enabled=?11, group_name=?12
             WHERE id=?1",
            params![
                t.id.to_string(),
                t.name,
                t.host,
                t.port,
                t.username,
                t.auth.kind(),
                t.auth.key_path(),
                t.local_socks_port,
                t.auto_connect,
                t.jump_tunnel_id.map(|id| id.to_string()),
                t.socks_enabled,
                t.group,
            ],
        )?;
        Ok(())
    }

    pub fn set_bookmarks(&self, id: Uuid, bookmarks: &[String]) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE tunnels SET bookmarks = ?2 WHERE id = ?1",
            params![id.to_string(), bookmarks_json(bookmarks)],
        )?;
        Ok(())
    }

    /// Adds or removes one bookmark against the stored list, under the
    /// connection lock, so two panels editing at once never lose a change.
    /// Returns false when adding would go past `limit`.
    pub fn edit_bookmark(&self, id: Uuid, path: &str, add: bool, limit: usize) -> rusqlite::Result<bool> {
        let conn = self.conn.lock().unwrap();
        let stored: Option<String> = conn.query_row(
            "SELECT bookmarks FROM tunnels WHERE id = ?1",
            params![id.to_string()],
            |row| row.get(0),
        )?;
        let mut list: Vec<String> = stored.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let had = list.iter().any(|b| b == path);
        match (add, had) {
            (true, true) | (false, false) => return Ok(true),
            (true, false) if list.len() >= limit => return Ok(false),
            (true, false) => list.push(path.to_string()),
            (false, true) => list.retain(|b| b != path),
        }
        conn.execute(
            "UPDATE tunnels SET bookmarks = ?2 WHERE id = ?1",
            params![id.to_string(), bookmarks_json(&list)],
        )?;
        Ok(true)
    }

    /// Files `ids` under `group` (None: ungrouped) in one transaction. Only
    /// the group changes, so live sessions are left alone.
    pub fn set_group(&self, ids: &[Uuid], group: Option<&str>) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for id in ids {
            tx.execute(
                "UPDATE tunnels SET group_name = ?2 WHERE id = ?1",
                params![id.to_string(), group],
            )?;
        }
        tx.commit()
    }

    /// Display order. Position is never touched by [`Db::update`], so editing a
    /// tunnel cannot move it; ids missing from `ids` keep their old position.
    /// One transaction, so a failure part-way can't leave a half-applied order.
    pub fn reorder_tunnels(&self, ids: &[Uuid]) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for (position, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE tunnels SET position = ?2 WHERE id = ?1",
                params![id.to_string(), position as i64],
            )?;
        }
        tx.commit()
    }

    /// Encrypted VPN secret map (`vpn_secrets.rs`). The row holds ciphertext
    /// only; its key lives in the OS vault.
    pub fn put_vpn_secret_blob(&self, vpn_id: Uuid, blob: &VpnSecretBlob) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO vpn_secrets (vpn_id, format, nonce, ciphertext) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(vpn_id) DO UPDATE SET format = ?2, nonce = ?3, ciphertext = ?4",
            params![vpn_id.to_string(), blob.format, blob.nonce, blob.ciphertext],
        )?;
        Ok(())
    }

    pub fn get_vpn_secret_blob(&self, vpn_id: Uuid) -> rusqlite::Result<Option<VpnSecretBlob>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT format, nonce, ciphertext FROM vpn_secrets WHERE vpn_id = ?1",
            params![vpn_id.to_string()],
            |row| {
                Ok(VpnSecretBlob {
                    format: row.get(0)?,
                    nonce: row.get(1)?,
                    ciphertext: row.get(2)?,
                })
            },
        )
        .optional()
    }

    pub fn delete_vpn_secret_blob(&self, vpn_id: Uuid) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM vpn_secrets WHERE vpn_id = ?1",
            params![vpn_id.to_string()],
        )?;
        Ok(())
    }

    pub fn delete(&self, id: Uuid) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM port_forwards WHERE tunnel_id = ?1",
            params![id.to_string()],
        )?;
        conn.execute("DELETE FROM tunnels WHERE id = ?1", params![id.to_string()])?;
        conn.execute("DELETE FROM networks WHERE target_id = ?1", params![id.to_string()])?;
        Ok(())
    }

    pub fn insert_forward(&self, f: &PortForward) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO port_forwards (id, tunnel_id, remote_host, remote_port, local_port)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                f.id.to_string(),
                f.tunnel_id.to_string(),
                f.remote_host,
                f.remote_port,
                f.local_port,
            ],
        )?;
        Ok(())
    }

    pub fn delete_forward(&self, id: Uuid) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM port_forwards WHERE id = ?1", params![id.to_string()])?;
        Ok(())
    }

    pub fn get_forward(&self, id: Uuid) -> rusqlite::Result<Option<PortForward>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!("SELECT {FORWARD_COLUMNS} FROM port_forwards WHERE id = ?1"),
            params![id.to_string()],
            row_to_forward,
        )
        .optional()
    }

    pub fn list_router_rules(&self) -> rusqlite::Result<Vec<RouterRule>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {RULE_COLUMNS} FROM router_rules ORDER BY position"
        ))?;
        let rules: Vec<RouterRule> = stmt.query_map([], row_to_rule)?.collect::<rusqlite::Result<_>>()?;
        Ok(rules)
    }

    /// Appends at the end of the evaluation order. `MAX(position)` rather than a
    /// row count so the order survives deletions from the middle of the list.
    pub fn next_rule_position(&self) -> rusqlite::Result<i64> {
        let conn = self.conn.lock().unwrap();
        let max: Option<i64> =
            conn.query_row("SELECT MAX(position) FROM router_rules", [], |row| row.get(0))?;
        Ok(max.map_or(0, |m| m + 1))
    }

    pub fn insert_router_rule(&self, r: &RouterRule) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO router_rules (id, position, enabled, kind, pattern, port, action, target_tunnel_id, target_vpn_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                r.id.to_string(),
                r.position,
                r.enabled,
                r.kind.as_str(),
                r.pattern,
                r.port,
                r.action.as_str(),
                r.target_tunnel_id.map(|id| id.to_string()),
                r.target_vpn_id.map(|id| id.to_string()),
            ],
        )?;
        Ok(())
    }

    /// Position is deliberately not updated here — reordering goes through
    /// [`Db::reorder_router_rules`] so editing a rule can't shuffle the list.
    pub fn update_router_rule(&self, r: &RouterRule) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE router_rules SET enabled=?2, kind=?3, pattern=?4, port=?5, action=?6, target_tunnel_id=?7, target_vpn_id=?8
             WHERE id=?1",
            params![
                r.id.to_string(),
                r.enabled,
                r.kind.as_str(),
                r.pattern,
                r.port,
                r.action.as_str(),
                r.target_tunnel_id.map(|id| id.to_string()),
                r.target_vpn_id.map(|id| id.to_string()),
            ],
        )?;
        Ok(())
    }

    pub fn delete_router_rule(&self, id: Uuid) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM router_rules WHERE id = ?1", params![id.to_string()])?;
        Ok(())
    }

    pub fn get_router_rule(&self, id: Uuid) -> rusqlite::Result<Option<RouterRule>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!("SELECT {RULE_COLUMNS} FROM router_rules WHERE id = ?1"),
            params![id.to_string()],
            row_to_rule,
        )
        .optional()
    }

    /// Rewrites the evaluation order from an explicit id list, in one transaction
    /// so a failure part-way can't leave two rules fighting over one position.
    pub fn reorder_router_rules(&self, ids: &[Uuid]) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for (position, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE router_rules SET position = ?2 WHERE id = ?1",
                params![id.to_string(), position as i64],
            )?;
        }
        tx.commit()
    }

    /// Swaps the whole rule list for a new one, in a transaction. Import
    /// replaces rather than merges: position *is* the meaning of a rule list, so
    /// interleaving two of them produces an order nobody chose.
    pub fn replace_router_rules(&self, rules: &[RouterRule]) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM router_rules", [])?;
        for (position, r) in rules.iter().enumerate() {
            tx.execute(
                "INSERT INTO router_rules (id, position, enabled, kind, pattern, port, action, target_tunnel_id, target_vpn_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    r.id.to_string(),
                    position as i64,
                    r.enabled,
                    r.kind.as_str(),
                    r.pattern,
                    r.port,
                    r.action.as_str(),
                    r.target_tunnel_id.map(|id| id.to_string()),
                    r.target_vpn_id.map(|id| id.to_string()),
                ],
            )?;
        }
        tx.commit()
    }

    /// Swaps a tunnel's forwards for a new set, in a transaction.
    pub fn replace_forwards(
        &self,
        tunnel_id: Uuid,
        forwards: &[PortForward],
    ) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM port_forwards WHERE tunnel_id = ?1",
            params![tunnel_id.to_string()],
        )?;
        for f in forwards {
            tx.execute(
                "INSERT INTO port_forwards (id, tunnel_id, remote_host, remote_port, local_port)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    f.id.to_string(),
                    tunnel_id.to_string(),
                    f.remote_host,
                    f.remote_port,
                    f.local_port,
                ],
            )?;
        }
        tx.commit()
    }

    pub fn list_vpns(&self) -> rusqlite::Result<Vec<VpnConnection>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {VPN_COLUMNS} FROM vpn_connections ORDER BY position, name"
        ))?;
        let vpns = stmt.query_map([], row_to_vpn)?.collect::<rusqlite::Result<_>>()?;
        Ok(vpns)
    }

    pub fn get_vpn(&self, id: Uuid) -> rusqlite::Result<Option<VpnConnection>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!("SELECT {VPN_COLUMNS} FROM vpn_connections WHERE id = ?1"),
            params![id.to_string()],
            row_to_vpn,
        )
        .optional()
    }

    /// Appends at the end of the display order.
    pub fn insert_vpn(&self, v: &VpnConnection) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO vpn_connections (id, name, plugin_id, config, group_name, ready, dns_servers, manual_on, position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, (SELECT COALESCE(MAX(position), -1) + 1 FROM vpn_connections))",
            params![
                v.id.to_string(),
                v.name,
                v.plugin_id,
                v.config.to_string(),
                clean_group(v.group.clone()),
                v.ready,
                serde_json::to_string(&v.dns_servers).unwrap_or_default(),
                v.manual_on,
            ],
        )?;
        Ok(())
    }

    /// Everything but the position.
    /// Records the networks a VPN was last put on (see `VpnConnection::networks`).
    pub fn set_vpn_networks(&self, id: Uuid, networks: &[String]) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE vpn_connections SET networks = ?2 WHERE id = ?1",
            params![id.to_string(), serde_json::to_string(networks).unwrap_or_default()],
        )?;
        Ok(())
    }

    pub fn update_vpn(&self, v: &VpnConnection) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE vpn_connections SET name = ?2, config = ?3, group_name = ?4, ready = ?5, dns_servers = ?6, manual_on = ?7 WHERE id = ?1",
            params![
                v.id.to_string(),
                v.name,
                v.config.to_string(),
                clean_group(v.group.clone()),
                v.ready,
                serde_json::to_string(&v.dns_servers).unwrap_or_default(),
                v.manual_on,
            ],
        )?;
        Ok(())
    }

    /// Replace a profile and its owned routes as one unit. New rules append
    /// after the current highest position, including gaps left by deletions.
    pub fn replace_vpn_profile(&self, v: &VpnConnection, remove_rule_ids: &[Uuid], new_rules: &[RouterRule]) -> rusqlite::Result<Vec<RouterRule>> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for id in remove_rule_ids {
            tx.execute("DELETE FROM router_rules WHERE id = ?1", params![id.to_string()])?;
        }
        let mut position: i64 = tx.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM router_rules", [], |row| row.get(0)
        )?;
        let mut inserted = Vec::with_capacity(new_rules.len());
        for rule in new_rules {
            let mut rule = rule.clone();
            rule.position = position;
            tx.execute(
                "INSERT INTO router_rules (id, position, enabled, kind, pattern, port, action, target_tunnel_id, target_vpn_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![rule.id.to_string(), rule.position, rule.enabled, rule.kind.as_str(),
                    rule.pattern, rule.port, rule.action.as_str(),
                    rule.target_tunnel_id.map(|id| id.to_string()), rule.target_vpn_id.map(|id| id.to_string())],
            )?;
            inserted.push(rule);
            position += 1;
        }
        let changed = tx.execute(
            "UPDATE vpn_connections SET name = ?2, config = ?3, group_name = ?4, ready = ?5, dns_servers = ?6, manual_on = ?7 WHERE id = ?1",
            params![v.id.to_string(), v.name, v.config.to_string(), clean_group(v.group.clone()),
                v.ready, serde_json::to_string(&v.dns_servers).unwrap_or_default(), v.manual_on],
        )?;
        if changed != 1 { return Err(rusqlite::Error::QueryReturnedNoRows); }
        tx.commit()?;
        Ok(inserted)
    }

    /// Undo a committed profile replacement if refreshing the router fails.
    pub fn restore_vpn_profile(&self, old: &VpnConnection, added_ids: &[Uuid], removed: &[RouterRule]) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for id in added_ids {
            tx.execute("DELETE FROM router_rules WHERE id = ?1", params![id.to_string()])?;
        }
        for rule in removed {
            tx.execute(
                "INSERT INTO router_rules (id, position, enabled, kind, pattern, port, action, target_tunnel_id, target_vpn_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![rule.id.to_string(), rule.position, rule.enabled, rule.kind.as_str(),
                    rule.pattern, rule.port, rule.action.as_str(),
                    rule.target_tunnel_id.map(|id| id.to_string()), rule.target_vpn_id.map(|id| id.to_string())],
            )?;
        }
        tx.execute(
            "UPDATE vpn_connections SET name = ?2, config = ?3, group_name = ?4, ready = ?5, dns_servers = ?6, manual_on = ?7 WHERE id = ?1",
            params![old.id.to_string(), old.name, old.config.to_string(), clean_group(old.group.clone()),
                old.ready, serde_json::to_string(&old.dns_servers).unwrap_or_default(), old.manual_on],
        )?;
        tx.commit()
    }

    pub fn set_vpn_manual_on(&self, id: Uuid, on: bool) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("UPDATE vpn_connections SET manual_on = ?2 WHERE id = ?1", params![id.to_string(), on])?;
        Ok(())
    }

    /// Deletes the VPN and disables the rules that routed to it, in one
    /// transaction, so no rule is left pointing at nothing.
    pub fn delete_vpn(&self, id: Uuid) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM vpn_connections WHERE id = ?1", params![id.to_string()])?;
        tx.execute("DELETE FROM networks WHERE target_id = ?1", params![id.to_string()])?;
        tx.execute(
            "UPDATE router_rules SET enabled = 0, target_vpn_id = NULL WHERE target_vpn_id = ?1",
            params![id.to_string()],
        )?;
        tx.commit()
    }

    /// What each connection leads to, in the order it was added.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn list_networks(&self) -> rusqlite::Result<Vec<Entry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT network, kind, target_id FROM networks ORDER BY rowid")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (network, kind, target) = row?;
            let target = target.and_then(|id| Uuid::parse_str(&id).ok());
            let route = match (kind.as_str(), target) {
                ("tunnel", Some(id)) => Route::Tunnel(id),
                ("vpn", Some(id)) => Route::Vpn(id),
                ("direct", _) => Route::Direct,
                _ => continue,
            };
            if let Ok(network) = network.parse() {
                out.push(Entry { network, route });
            }
        }
        Ok(out)
    }

    /// Swaps the whole list, or leaves it as it was: a network named twice is an
    /// error, since only one connection can have it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn replace_networks(&self, entries: &[Entry]) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM networks", [])?;
        for entry in entries {
            let (kind, target) = match entry.route {
                Route::Tunnel(id) => ("tunnel", Some(id)),
                Route::Vpn(id) => ("vpn", Some(id)),
                Route::Direct => ("direct", None),
            };
            tx.execute(
                "INSERT INTO networks (network, kind, target_id) VALUES (?1, ?2, ?3)",
                params![entry.network.to_string(), kind, target.map(|id| id.to_string())],
            )?;
        }
        tx.commit()
    }

    /// A whole, consistent copy, also while the database is in use.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn copy_to(&self, path: &Path) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("VACUUM INTO ?1", params![path.to_string_lossy()])?;
        Ok(())
    }

    /// Clears the tunnel target of every rule pointing at a deleted tunnel and
    /// disables them, so a stale rule can't silently fall through to the default
    /// action once its tunnel is gone.
    pub fn orphan_router_rules(&self, tunnel_id: Uuid) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE router_rules SET enabled = 0, target_tunnel_id = NULL WHERE target_tunnel_id = ?1",
            params![tunnel_id.to_string()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tunnel(name: &str) -> Tunnel {
        Tunnel {
            id: Uuid::new_v4(),
            name: name.to_string(),
            host: "example.com".to_string(),
            port: 22,
            username: "root".to_string(),
            auth: AuthMethod::Agent,
            local_socks_port: 1080,
            auto_connect: false,
            forwards: Vec::new(),
            jump_tunnel_id: None,
            socks_enabled: false,
            group: None,
            bookmarks: Vec::new(),
        }
    }

    #[test]
    fn networks_are_unique_and_go_with_their_connection() {
        let db = Db::open(Path::new(":memory:")).unwrap();
        let host = tunnel("bastion");
        db.insert(&host).unwrap();
        let entry = |n: &str, route| Entry { network: n.parse().unwrap(), route };
        let saved = [entry("corp.example", Route::Tunnel(host.id)), entry("10.0.0.0/8", Route::Direct)];
        db.replace_networks(&saved).unwrap();
        assert!(db.replace_networks(&[entry("a.example", Route::Direct), entry("*.a.example", Route::Direct)]).is_err());
        assert_eq!(db.list_networks().unwrap(), saved);
        db.delete(host.id).unwrap();
        assert_eq!(db.list_networks().unwrap(), saved[1..]);
    }

    fn names(db: &Db) -> Vec<String> {
        db.list().unwrap().into_iter().map(|t| t.name).collect()
    }

    #[test]
    fn vpn_manual_choice_survives_unrelated_edits() {
        let db = Db::open(Path::new(":memory:")).unwrap();
        let mut vpn = VpnConnection {
            id: Uuid::new_v4(), name: "office".into(), plugin_id: "example".into(),
            config: serde_json::json!({}), group: None, ready: true,
            dns_servers: Vec::new(), networks: Vec::new(), manual_on: false,
        };
        db.insert_vpn(&vpn).unwrap();
        assert!(!db.get_vpn(vpn.id).unwrap().unwrap().manual_on);
        db.set_vpn_manual_on(vpn.id, true).unwrap();
        vpn = db.get_vpn(vpn.id).unwrap().unwrap();
        vpn.name = "renamed".into();
        db.update_vpn(&vpn).unwrap();
        assert!(db.get_vpn(vpn.id).unwrap().unwrap().manual_on);
    }

    #[test]
    fn tunnel_order_survives_edits_and_new_tunnels_go_last() {
        // ":memory:" is a fresh, private database per connection.
        let db = Db::open(Path::new(":memory:")).unwrap();
        let (b, a, c) = (tunnel("b"), tunnel("a"), tunnel("c"));
        for t in [&b, &a, &c] {
            db.insert(t).unwrap();
        }
        assert_eq!(names(&db), ["b", "a", "c"], "insertion order, not alphabetical");

        db.reorder_tunnels(&[c.id, b.id, a.id]).unwrap();
        assert_eq!(names(&db), ["c", "b", "a"]);

        let mut renamed = b.clone();
        renamed.name = "b2".to_string();
        db.update(&renamed).unwrap();
        assert_eq!(names(&db), ["c", "b2", "a"], "editing keeps the position");

        db.insert(&tunnel("d")).unwrap();
        assert_eq!(names(&db), ["c", "b2", "a", "d"]);
    }

    #[test]
    fn group_is_stored_and_cleared() {
        let db = Db::open(Path::new(":memory:")).unwrap();
        let mut t = tunnel("a");
        t.group = clean_group(Some("  PT ".into()));
        db.insert(&t).unwrap();
        assert_eq!(db.get(t.id).unwrap().unwrap().group.as_deref(), Some("PT"));
        t.group = clean_group(Some("   ".into()));
        db.update(&t).unwrap();
        assert_eq!(db.get(t.id).unwrap().unwrap().group, None);
    }
}
