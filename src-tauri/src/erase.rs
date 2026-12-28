//! "Remove all data" in Settings, and what the Windows uninstaller asks for
//! before it deletes anything.
//!
//! Passwords go first, while the database that lists them is still there: if the
//! vault refuses, nothing else is touched, and the page says why and asks whether
//! to go on without them. The folders are
//! in use by this process and its webview, so the next start removes them, before
//! it opens anything ([`at_launch`]).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

use crate::vpn_secrets::{KeyStore, OsVault};

const IDENTIFIER: &str = "com.admin.protunel";
/// In the data folder: the next start removes everything.
const FLAG: &str = "remove-all-data";
/// `installer/hooks.nsh` runs `protunel.exe --clean-up [--passwords]`, with
/// protunel closed.
const CLEAN_UP_ARG: &str = "--clean-up";
const PASSWORDS_ARG: &str = "--passwords";
/// The process before this one, or its webview, may still hold a file.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq)]
enum Secret {
    Tunnel(Uuid),
    Vpn(Uuid),
}

/// Every vault entry the database and its backups know of.
fn secrets_in(data: &Path) -> Result<Vec<Secret>, String> {
    let mut found = Vec::new();
    let backups = std::fs::read_dir(data.join("backups")).into_iter().flatten().flatten();
    for file in std::iter::once(data.to_path_buf()).chain(backups.map(|e| e.path())).map(|d| d.join("protunel.db")) {
        if !file.exists() {
            continue;
        }
        // Neither created nor migrated: it may be an older version's.
        let db = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|e| e.to_string())?;
        db.busy_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
        for (table, secret) in [("tunnels", Secret::Tunnel as fn(Uuid) -> Secret), ("vpn_connections", Secret::Vpn)] {
            if !db.table_exists(None, table).map_err(|e| e.to_string())? {
                continue;
            }
            let mut query = db.prepare(&format!("SELECT id FROM {table}")).map_err(|e| e.to_string())?;
            let ids = query.query_map([], |row| row.get::<_, String>(0)).map_err(|e| e.to_string())?;
            for id in ids {
                if let Ok(id) = Uuid::parse_str(&id.map_err(|e| e.to_string())?) {
                    let secret = secret(id);
                    if !found.contains(&secret) {
                        found.push(secret);
                    }
                }
            }
        }
    }
    Ok(found)
}

fn forget_passwords(data: &Path, delete: impl Fn(&Secret) -> keyring::Result<()>) -> Result<(), String> {
    let mut failed = None;
    for secret in secrets_in(data)? {
        match delete(&secret) {
            Ok(()) => {}
            // The vault itself, not this entry. On Linux a locked one asks for its
            // password each time, so going on would ask once per connection.
            Err(e @ keyring::Error::NoStorageAccess(_)) => return Err(e.to_string()),
            Err(e) => failed = Some(e.to_string()),
        }
    }
    failed.map_or(Ok(()), Err)
}

fn from_vault(secret: &Secret) -> keyring::Result<()> {
    match secret {
        Secret::Tunnel(id) => crate::secrets::delete_secret(*id),
        Secret::Vpn(id) => OsVault.delete(*id),
    }
}

/// Removes passwords and restarts; the restart removes the rest. `keep_passwords`
/// is the person's answer after the vault refused, or there is none: without it
/// such a machine could never remove anything. Returns why the passwords could
/// not be deleted, with nothing else touched; any other failure is an error.
#[tauri::command]
pub async fn remove_all_data(app: AppHandle, keep_passwords: bool) -> Result<Option<String>, String> {
    let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    if keep_passwords {
        log::warn!("removing all data, but not the passwords in the system's vault");
    } else {
        let folder = data.clone();
        let forgotten = tauri::async_runtime::spawn_blocking(move || forget_passwords(&folder, from_vault))
            .await
            .map_err(|e| e.to_string())?;
        if let Err(refused) = forgotten {
            return Ok(Some(refused));
        }
    }
    crate::commands::sync_autostart(&app, false)?;
    std::fs::write(data.join(FLAG), "").map_err(|e| e.to_string())?;
    log::info!("removing all data at the next start");
    app.request_restart();
    Ok(None)
}

/// First thing in the process. True when it was only started to clean up.
pub fn at_launch() -> bool {
    let Some(data) = dirs::data_dir().map(|d| d.join(IDENTIFIER)) else { return false };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == CLEAN_UP_ARG) {
        // Left behind when protunel was killed. Without it nobody would put the
        // proxy back, and browsers would have no connection.
        #[cfg(windows)]
        crate::router::system_proxy::recover_from(&data);
        if args.iter().any(|a| a == PASSWORDS_ARG) {
            if let Err(e) = forget_passwords(&data, from_vault) {
                eprintln!("could not remove every password: {e}");
            }
        }
        return true;
    }
    // The data folder last: it holds the flag, so a start cut short begins again.
    let mut folders: Vec<PathBuf> =
        [dirs::cache_dir(), dirs::config_dir(), dirs::data_local_dir()].into_iter().flatten().map(|d| d.join(IDENTIFIER)).collect();
    folders.retain(|f| *f != data);
    folders.sort();
    folders.dedup();
    folders.push(data.clone());
    if data.join(FLAG).exists() {
        #[cfg(windows)]
        crate::router::system_proxy::recover_from(&data);
        let until = Instant::now() + PATIENCE;
        for folder in &folders {
            set_aside(folder, until);
        }
        // Never a second time, over data made since.
        let _ = std::fs::remove_file(data.join(FLAG));
    }
    for folder in &folders {
        remove_set_aside(folder);
    }
    false
}

/// Renames the folder away in one step, so that a new one starts empty even when
/// some file in the old one cannot be deleted yet.
fn set_aside(folder: &Path, until: Instant) {
    let aside = folder.with_file_name(format!("{IDENTIFIER}.removed-{}", Uuid::new_v4()));
    while folder.exists() {
        match std::fs::rename(folder, &aside) {
            Ok(()) => return,
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => {
                eprintln!("{} is in use ({e}), removing what can be", folder.display());
                let _ = std::fs::remove_dir_all(folder);
                return;
            }
        }
    }
}

/// Also what an earlier start could not delete.
fn remove_set_aside(folder: &Path) {
    let prefix = format!("{IDENTIFIER}.removed-");
    for entry in folder.parent().and_then(|p| std::fs::read_dir(p).ok()).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("protunel-erase-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn database(dir: &Path, sql: &str) {
        std::fs::create_dir_all(dir).unwrap();
        Connection::open(dir.join("protunel.db")).unwrap().execute_batch(sql).unwrap();
    }

    #[test]
    fn passwords_of_old_backups_are_forgotten_too() {
        let scratch = Scratch::new();
        let (a, b, v) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        database(&scratch.0, &format!(
            "CREATE TABLE tunnels(id TEXT); CREATE TABLE vpn_connections(id TEXT);
             INSERT INTO tunnels VALUES('{a}'); INSERT INTO vpn_connections VALUES('{v}');"
        ));
        // From before VPNs, with a tunnel deleted since.
        database(&scratch.0.join("backups").join("0.9"), &format!(
            "CREATE TABLE tunnels(id TEXT); INSERT INTO tunnels VALUES('{a}'),('{b}'),('not an id');"
        ));
        let gone = RefCell::new(Vec::new());
        forget_passwords(&scratch.0, |s| {
            gone.borrow_mut().push(format!("{s:?}"));
            Ok(())
        })
        .unwrap();
        assert_eq!(*gone.borrow(), [Secret::Tunnel(a), Secret::Vpn(v), Secret::Tunnel(b)].map(|s| format!("{s:?}")));
    }

    #[test]
    fn a_vault_that_refuses_is_an_error_and_an_empty_folder_is_not() {
        let scratch = Scratch::new();
        forget_passwords(&scratch.0, |_| panic!("nothing to delete")).unwrap();
        assert!(!scratch.0.join("protunel.db").exists());
        database(&scratch.0, &format!("CREATE TABLE tunnels(id TEXT); INSERT INTO tunnels VALUES('{}');", Uuid::new_v4()));
        assert!(forget_passwords(&scratch.0, |_| Err(keyring::Error::NoEntry)).is_err());

        // Locked, and the person dismissed the prompt: no second one.
        database(&scratch.0.join("backups").join("1"), &format!("CREATE TABLE tunnels(id TEXT); INSERT INTO tunnels VALUES('{}');", Uuid::new_v4()));
        let asked = RefCell::new(0);
        let locked = |_: &Secret| {
            *asked.borrow_mut() += 1;
            Err(keyring::Error::NoStorageAccess("locked".into()))
        };
        assert!(forget_passwords(&scratch.0, locked).is_err());
        assert_eq!(*asked.borrow(), 1);
    }

    #[test]
    fn a_folder_is_set_aside_whole_and_its_neighbours_stay() {
        let scratch = Scratch::new();
        let folder = scratch.0.join(IDENTIFIER);
        let neighbour = scratch.0.join(format!("{IDENTIFIER}.backup"));
        std::fs::create_dir_all(folder.join("plugins")).unwrap();
        std::fs::create_dir_all(&neighbour).unwrap();
        std::fs::write(folder.join("plugins").join("x"), "x").unwrap();
        set_aside(&folder, Instant::now());
        assert!(!folder.exists());
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 2);
        remove_set_aside(&folder);
        assert!(neighbour.exists());
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
    }
}
