//! Installed plugins and the online plugin library (`docs/vpn-plugins.md`,
//! "Distribution").
//!
//! Plugins live in `app_data_dir/plugins/<id>/<version>/`. A version is only
//! ever written by `protunel_plugin_registry::install`, after the package was
//! checked against the signed index and its publisher's pinned key.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tauri::{AppHandle, Emitter, Manager};
use crate::events::PLUGIN_INSTALL_EVENT;
use std::path::{Path, PathBuf};

use protunel_plugin::{Manifest, ParseResult};
use protunel_plugin_registry::{
    check_listed_manifest, check_pin, pinned_key, install, is_revoked, select_version, verify_index, verify_package, verify_installed_dir, Badge, PinStore, Revoked,
};
use serde::{Deserialize, Serialize};

use crate::settings::JsonStore;

/// The official registry. Its key is `keys/registry.pub` in protunel-plugins.
const OFFICIAL_REGISTRY: &str = "official";
const OFFICIAL_INDEX_URL: &str =
    "https://github.com/vrykolakas166/protunel-plugins/releases/download/index/index.json";
const OFFICIAL_REGISTRY_KEY: &str = "RWTJ3x8eumFtbX2myiVNwCPKsnyuLBJiOD+qLlGlUhjmB+dvrTXs3QH5";

/// Largest package the library may hand us. The index states the exact size;
/// this only bounds what is read before that check.
const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;

pub fn platform() -> &'static str {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-x86_64"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-x86_64"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-aarch64"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "windows-aarch64"
    } else {
        "unsupported"
    }
}

/// The version compared with an index entry's `minProtunel`. A debug build is
/// the next minor's code, so it counts as that release.
fn protunel_version() -> semver::Version {
    let mut v = semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("crate version");
    if cfg!(debug_assertions) {
        v = semver::Version::new(v.major, v.minor + 1, 0);
    }
    v
}

/// Pinned publisher keys per plugin id, and the newest index timestamp seen
/// (anti-rollback). `plugins.json` in `app_data_dir`.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginBook {
    #[serde(default)]
    pub pins: BTreeMap<String, String>,
    #[serde(default)]
    pub last_index: Option<String>,
    #[serde(default)]
    pub revoked: Vec<Revoked>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallProgress {
    pub id: String,
    pub name: String,
    pub phase: String,
    pub version: Option<String>,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub error: Option<String>,
}

impl PluginInstallProgress {
    fn new(id: &str) -> Self {
        Self { id: id.into(), name: id.into(), phase: "checking".into(), version: None,
            bytes_done: 0, bytes_total: None, error: None }
    }
}

struct InstallJob {
    progress: PluginInstallProgress,
    result: watch::Sender<Option<Result<String, String>>>,
    emitted_at: Instant,
    emitted_percent: u64,
    generation: uuid::Uuid,
}

#[derive(Default)]
pub struct PluginInstallJobs {
    jobs: Mutex<HashMap<String, InstallJob>>,
}

impl PluginInstallJobs {
    pub fn list(&self) -> Vec<PluginInstallProgress> {
        self.jobs.lock().unwrap().values().map(|j| j.progress.clone()).collect()
    }

    /// Returns a receiver for the existing job, or registers a new one atomically.
    pub fn join_or_start(&self, id: &str) -> (watch::Receiver<Option<Result<String, String>>>, bool, uuid::Uuid) {
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(job) = jobs.get(id) {
            if job.result.borrow().is_none() { return (job.result.subscribe(), false, job.generation); }
        }
        let (result, receiver) = watch::channel(None);
        let generation = uuid::Uuid::new_v4();
        jobs.insert(id.into(), InstallJob { progress: PluginInstallProgress::new(id), result,
            emitted_at: Instant::now(), emitted_percent: 0, generation });
        (receiver, true, generation)
    }

    pub fn announce(&self, app: &AppHandle, id: &str) {
        if let Some(job) = self.jobs.lock().unwrap().get(id) {
            let _ = app.emit(PLUGIN_INSTALL_EVENT, job.progress.clone());
        }
    }

    pub fn update(&self, app: &AppHandle, progress: PluginInstallProgress) {
        let mut jobs = self.jobs.lock().unwrap();
        let Some(job) = jobs.get_mut(&progress.id) else { return };
        let percent = progress.bytes_total.filter(|n| *n > 0)
            .map(|total| progress.bytes_done.saturating_mul(100) / total).unwrap_or(0);
        let emit = job.progress.phase != progress.phase || percent > job.emitted_percent
            && job.emitted_at.elapsed() >= Duration::from_millis(100);
        job.progress = progress.clone();
        if emit {
            job.emitted_at = Instant::now();
            job.emitted_percent = percent;
            let _ = app.emit(PLUGIN_INSTALL_EVENT, progress);
        }
    }

    pub fn finish(&self, app: &AppHandle, id: &str, result: Result<String, String>) {
        let mut jobs = self.jobs.lock().unwrap();
        let Some(job) = jobs.get_mut(id) else { return };
        job.progress.phase = if result.is_ok() { "done" } else { "failed" }.into();
        if let Ok(version) = &result { job.progress.version = Some(version.clone()); }
        if let Err(error) = &result { job.progress.error = Some(error.clone()); }
        let _ = app.emit(PLUGIN_INSTALL_EVENT, job.progress.clone());
        job.result.send_replace(Some(result));
    }

    /// Drops a finished job, unless a newer attempt replaced it meanwhile.
    pub fn remove_finished(&self, app: &AppHandle, id: &str, generation: uuid::Uuid) {
        let mut jobs = self.jobs.lock().unwrap();
        if jobs.get(id).is_some_and(|j| j.result.borrow().is_some() && j.generation == generation) {
            jobs.remove(id);
            let _ = app.emit(PLUGIN_INSTALL_EVENT, PluginInstallProgress {
                phase: "removed".into(), ..PluginInstallProgress::new(id)
            });
        }
    }
}

/// Runs one install per plugin id, independently of the invoking webview.
pub async fn run_install_job(app: AppHandle, id: String) -> Result<String, String> {
    let state = app.state::<crate::AppState>();
    let (mut receiver, start, generation) = state.plugin_installs.join_or_start(&id);
    if start {
        state.plugin_installs.announce(&app, &id);
        let worker_app = app.clone();
        tokio::spawn(async move {
            let state = worker_app.state::<crate::AppState>();
            let result = install_from_library(&state.plugins_dir, &state.plugin_book, &id,
                |progress| state.plugin_installs.update(&worker_app, progress)).await;
            if result.is_ok() {
                // It may have been what their error was about.
                for vpn in state.db.list_vpns().unwrap_or_default().iter().filter(|v| v.plugin_id == id) {
                    super::clear_error(&worker_app, &state.vpns, vpn.id);
                }
                let _ = worker_app.emit(crate::events::VPNS_CHANGED_EVENT, ());
            }
            state.plugin_installs.finish(&worker_app, &id, result.clone());
            // Done clears quickly; a failure stays long enough to be read.
            let linger = if result.is_ok() { 5 } else { 30 };
            tokio::time::sleep(Duration::from_secs(linger)).await;
            state.plugin_installs.remove_finished(&worker_app, &id, generation);
        });
    }
    loop {
        if let Some(result) = receiver.borrow_and_update().clone() { return result; }
        receiver.changed().await.map_err(|e| e.to_string())?;
    }
}

/// The plugins ticked in the installer (`installer/hooks.nsh`), one id a line.
const CHOSEN_FILE: &str = "setup-plugins.txt";

/// Installs what the installer was asked for, through the library like any other
/// install. What fails, offline for example, is tried again at the next launch.
pub fn install_chosen(app: &AppHandle, data_dir: &Path) {
    let file = data_dir.join(CHOSEN_FILE);
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let present = installed(&app.state::<crate::AppState>().plugins_dir);
    let mut left: Vec<String> = chosen_ids(&text).into_iter().filter(|id| !present.contains_key(id)).collect();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for id in left.clone() {
            match run_install_job(app.clone(), id.clone()).await {
                Ok(_) => left.retain(|l| *l != id),
                Err(e) => log::warn!("plugin {id} chosen in the installer: {e}"),
            }
        }
        let done = if left.is_empty() {
            std::fs::remove_file(&file)
        } else {
            crate::settings::write_atomic(&file, left.join("\n").as_bytes())
        };
        if let Err(e) = done {
            log::warn!("{CHOSEN_FILE}: {e}");
        }
    });
}

fn chosen_ids(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .map(String::from)
        .collect();
    ids.dedup();
    ids
}

pub type PluginBookStore = JsonStore<PluginBook>;

impl PinStore for PluginBook {
    fn get(&self, id: &str) -> Option<String> {
        self.pins.get(id).cloned()
    }
    fn set(&mut self, id: &str, key: &str) {
        self.pins.insert(id.to_string(), key.to_string());
    }
}

/// A plugin ready to run.
#[derive(Clone)]
pub struct Installed {
    pub dir: PathBuf,
    pub manifest: Manifest,
    /// Loaded from `PROTUNEL_DEV_PLUGINS`, unsigned (developer tools only).
    pub dev: bool,
}

impl Installed {
    pub fn verify_before_run(&self, book: &PluginBookStore) -> Result<(), String> {
        if self.dev { return Ok(()); }
        let snapshot = book.get();
        if let Some(revoked) = snapshot.revoked.iter().find(|r| r.id == self.manifest.id && r.version == self.manifest.version) {
            return Err(format!("plugin {} {} was revoked: {}", self.manifest.name, self.manifest.version, revoked.reason));
        }
        let key = pinned_key(&snapshot, &self.manifest.id).map_err(|e| e.to_string())?
            .ok_or_else(|| format!("plugin {} has no pinned publisher key", self.manifest.name))?;
        verify_installed_dir(&self.dir, &key, &self.manifest.id, &self.manifest.version)
            .map_err(|e| format!("plugin {} failed its installed-file check: {e}", self.manifest.name))?;
        Ok(())
    }
    pub fn executable(&self) -> Result<PathBuf, String> {
        let rel = self
            .manifest
            .executables
            .get(platform())
            .ok_or_else(|| format!("{} has no build for this system", self.manifest.name))?;
        Ok(self.dir.join(rel))
    }

    pub fn parser(&self) -> Option<PathBuf> {
        let rel = self.manifest.parser.as_ref()?.get(platform())?;
        Some(self.dir.join(rel))
    }
}

/// What the Settings › Plugins page shows per plugin.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Installed version, if any.
    pub installed: Option<String>,
    /// Newest version the library offers for this system, if any.
    pub available: Option<String>,
    pub official: bool,
    pub dev: bool,
    /// What it provides (`"vpn"`). The UI lists only kinds it knows.
    pub kind: String,
    pub publisher: Option<String>,
    /// File extensions the plugin imports, without the dot (`["ovpn"]`).
    /// Known before install: the library lists each version's manifest.
    pub extensions: Vec<String>,
    pub import_label: Option<String>,
    pub config_fields: Vec<protunel_plugin::ManifestConfigField>,
}

impl PluginInfo {
    fn describe(&mut self, m: &Manifest) {
        self.config_fields = m.config_fields.clone().unwrap_or_default();
        self.name = m.name.clone();
        self.description = m.description.clone();
        self.kind = m.kind().to_string();
        match &m.import {
            Some(spec) => {
                self.extensions = spec
                    .extensions
                    .iter()
                    .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
                    .collect();
                self.import_label = Some(spec.label.clone());
            }
            None => {
                self.extensions.clear();
                self.import_label = None;
            }
        }
    }
}

fn read_manifest(dir: &Path) -> Option<Manifest> {
    let raw = std::fs::read(dir.join("plugin.json")).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Newest installed version of each plugin, plus dev plugins when allowed.
pub fn installed(plugins_dir: &Path) -> BTreeMap<String, Installed> {
    let mut out: BTreeMap<String, Installed> = BTreeMap::new();
    if let Ok(ids) = std::fs::read_dir(plugins_dir) {
        for id_dir in ids.flatten() {
            let Ok(versions) = std::fs::read_dir(id_dir.path()) else { continue };
            for v in versions.flatten() {
                let name = v.file_name().to_string_lossy().into_owned();
                // Half-written installs are `<version>.tmp-…`.
                let Ok(version) = semver::Version::parse(&name) else { continue };
                let Some(manifest) = read_manifest(&v.path()) else { continue };
                if manifest.version != name {
                    continue;
                }
                let newer = out.get(&manifest.id).is_none_or(|cur| {
                    semver::Version::parse(&cur.manifest.version).is_ok_and(|c| version > c)
                });
                if newer {
                    out.insert(
                        manifest.id.clone(),
                        Installed {
                            dir: v.path(),
                            manifest,
                            dev: false,
                        },
                    );
                }
            }
        }
    }
    if crate::commands::dev_tools_enabled() {
        if let Some(dev_root) = std::env::var_os("PROTUNEL_DEV_PLUGINS") {
            for dir in std::env::split_paths(&dev_root) {
                if let Some(manifest) = read_manifest(&dir) {
                    out.insert(
                        manifest.id.clone(),
                        Installed {
                            dir,
                            manifest,
                            dev: true,
                        },
                    );
                }
            }
        }
    }
    out
}

fn http() -> Result<reqwest::Client, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .user_agent(concat!("protunel/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())
}

async fn fetch(client: &reqwest::Client, url: &str, limit: u64, mut progress: Option<&mut (dyn FnMut(u64) + Send)>) -> Result<Vec<u8>, String> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("cannot reach the plugin library: {e}"))?;
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        body.extend_from_slice(&chunk);
        if let Some(callback) = progress.as_deref_mut() { callback(body.len() as u64); }
        if body.len() as u64 > limit {
            return Err("the plugin library sent more data than expected".to_string());
        }
    }
    Ok(body)
}

/// Downloads and verifies the official index. Records its timestamp so an
/// older index served later is refused.
pub async fn fetch_index(book: &PluginBookStore) -> Result<protunel_plugin_registry::Index, String> {
    let client = http()?;
    let body = fetch(&client, OFFICIAL_INDEX_URL, MAX_INDEX_BYTES, None).await?;
    let sig = fetch(&client, &format!("{OFFICIAL_INDEX_URL}.minisig"), 64 * 1024, None).await?;
    let sig = String::from_utf8(sig).map_err(|_| "the library signature is not text".to_string())?;
    let index = verify_index(&body, &sig, OFFICIAL_REGISTRY_KEY, None)
        .map_err(|e| format!("the plugin library failed its check: {e}"))?;
    book.try_modify(|current| advance_index_book(current, &index))?;
    Ok(index)
}

fn advance_index_book(current: &PluginBook, index: &protunel_plugin_registry::Index) -> Result<PluginBook, String> {
    if current.last_index.as_ref().is_some_and(|last| index.generated_at < *last) {
        return Err(format!("the plugin library index is older than the stored index ({})", index.generated_at));
    }
    let mut next = current.clone();
    next.last_index = Some(index.generated_at.clone());
    next.revoked = index.revoked.clone();
    Ok(next)
}

fn host_protocol() -> std::ops::RangeInclusive<u32> {
    protunel_plugin::MIN_PROTOCOL_VERSION..=protunel_plugin::MAX_PROTOCOL_VERSION
}

/// Installed plugins merged with what the library offers.
pub async fn list(plugins_dir: &Path, book: &PluginBookStore) -> (Vec<PluginInfo>, Option<String>) {
    let local = installed(plugins_dir);
    let (index, error) = match fetch_index(book).await {
        Ok(i) => (Some(i), None),
        Err(e) => (None, Some(e)),
    };
    let mut out: BTreeMap<String, PluginInfo> = BTreeMap::new();
    if let Some(index) = &index {
        let version = protunel_version();
        for entry in &index.plugins {
            let chosen = select_version(entry, platform(), &version, host_protocol(), &index.revoked);
            let mut info = PluginInfo {
                id: entry.id.clone(),
                name: entry.name.clone(),
                description: entry.description.clone(),
                installed: None,
                available: chosen.map(|v| v.version.clone()),
                official: entry.badge == Badge::Official,
                dev: false,
                kind: protunel_plugin::KIND_VPN.to_string(),
                publisher: Some(entry.publisher.name.clone()),
                extensions: Vec::new(),
                import_label: None,
                config_fields: Vec::new(),
            };
            // The version this host would install describes the plugin.
            if let Some(m) = chosen
                .and_then(|v| v.manifest.clone())
                .and_then(|m| serde_json::from_value::<Manifest>(m).ok())
            {
                info.describe(&m);
            }
            out.insert(entry.id.clone(), info);
        }
    }
    for (id, inst) in local {
        let m = &inst.manifest;
        let info = out.entry(id.clone()).or_insert_with(|| PluginInfo {
            id: id.clone(),
            name: String::new(),
            description: String::new(),
            installed: None,
            available: None,
            official: false,
            dev: inst.dev,
            kind: String::new(),
            publisher: None,
            extensions: Vec::new(),
            import_label: None,
            config_fields: Vec::new(),
        });
        // What is on disk wins over what the library lists.
        info.describe(m);
        info.installed = Some(m.version.clone());
        info.dev = inst.dev;
    }
    (out.into_values().collect(), error)
}

/// Installs (or updates to) the newest version of `id` the library offers.
pub async fn install_from_library(
    plugins_dir: &Path,
    book: &PluginBookStore,
    id: &str,
    progress: impl Fn(PluginInstallProgress) + Send + Sync,
) -> Result<String, String> {
    let mut status = PluginInstallProgress::new(id);
    let index = fetch_index(book).await?;
    let entry = index
        .plugins
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("the plugin library has no plugin \"{id}\""))?;
    status.name = entry.name.clone();
    let chosen = select_version(entry, platform(), &protunel_version(), host_protocol(), &index.revoked)
        .ok_or_else(|| format!("{} has no version for this system or this protunel", entry.name))?;
    status.version = Some(chosen.version.clone());
    if let Some(r) = is_revoked(&index, id, &chosen.version) {
        return Err(format!("{} {} was withdrawn: {}", entry.name, chosen.version, r.reason));
    }
    if installed(plugins_dir)
        .get(id)
        .is_some_and(|i| !i.dev && i.manifest.version == chosen.version)
    {
        return Ok(chosen.version.clone());
    }
    let pkg = chosen
        .packages
        .get(platform())
        .ok_or_else(|| format!("{} has no build for this system", entry.name))?;
    status.phase = "downloading".into();
    status.bytes_total = Some(pkg.size);
    progress(status.clone());
    let client = http()?;
    let mut on_bytes = |done| { status.bytes_done = done; progress(status.clone()); };
    let bytes = fetch(&client, &pkg.url, MAX_PACKAGE_BYTES.min(pkg.size), Some(&mut on_bytes)).await?;
    status.phase = "verifying".into();
    progress(status.clone());
    let verified = verify_package(&bytes, pkg, &entry.publisher_key, id, &chosen.version, platform())
        .and_then(|v| check_listed_manifest(chosen.manifest.as_ref(), &v).map(|()| v))
        .map_err(|e| format!("the downloaded plugin failed its check: {e}"))?;
    // Pin before writing anything: a key change refuses the install.
    let mut pin_error = None;
    book.modify(|b| {
        if let Err(e) = check_pin(b, id, &entry.publisher_key, OFFICIAL_REGISTRY) {
            pin_error = Some(e.to_string());
        }
    })?;
    if let Some(e) = pin_error {
        return Err(format!("the plugin's signing key changed, so it was not installed: {e}"));
    }
    status.phase = "installing".into();
    progress(status.clone());
    let dir = plugins_dir.to_path_buf();
    tokio::task::spawn_blocking(move || install(&verified, &dir))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("cannot install the plugin: {e}"))?;
    Ok(chosen.version.clone())
}

/// Removes every installed version of `id`. VPNs using it stay, showing
/// "plugin missing".
pub fn uninstall(plugins_dir: &Path, id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        return Err("invalid plugin id".to_string());
    }
    let dir = plugins_dir.join(id);
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Runs the plugin's parser on a profile chosen by the user.
pub async fn parse_profile(plugin: &Installed, profile: &Path, book: &PluginBookStore) -> Result<ParseResult, String> {
    plugin.verify_before_run(book)?;
    let parser = plugin
        .parser()
        .or_else(|| plugin.executable().ok())
        .ok_or_else(|| format!("{} cannot import files", plugin.manifest.name))?;
    let stdout = super::process::run_parser(&parser, profile).await?;
    serde_json::from_slice(&stdout).map_err(|_| "the plugin returned an unreadable answer".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_choices_are_read_line_by_line() {
        assert_eq!(chosen_ids("openvpn\r\nfortinet\r\n\r\n../x\r\n"), ["openvpn", "fortinet"]);
    }

    #[test]
    fn install_requests_for_the_same_id_join_one_job() {
        let jobs = PluginInstallJobs::default();
        let (_, first, generation) = jobs.join_or_start("demo");
        let (_, second, joined_generation) = jobs.join_or_start("demo");
        assert!(first);
        assert!(!second);
        assert_eq!(generation, joined_generation);
        assert_eq!(jobs.list().len(), 1);
    }

    #[test]
    fn debug_builds_count_as_the_next_minor() {
        let v = protunel_version();
        let crate_v = semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
        assert!(v >= crate_v);
    }

    #[test]
    fn installed_picks_the_newest_complete_version() {
        let root = std::env::temp_dir().join(format!("pt-plugins-{}", uuid::Uuid::new_v4()));
        let manifest = |v: &str| {
            serde_json::json!({
                "manifestVersion": 1, "id": "demo", "name": "Demo", "version": v,
                "description": "d", "author": "a", "license": "MIT",
                "protocol": {"min": 1, "max": 1},
                "executables": {"linux-x86_64": "bin/demo", "windows-x86_64": "bin/demo.exe"},
                "features": []
            })
        };
        for (dir, v) in [("0.1.0", "0.1.0"), ("0.2.0", "0.2.0"), ("0.3.0.tmp-x", "0.3.0")] {
            let d = root.join("demo").join(dir);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("plugin.json"), manifest(v).to_string()).unwrap();
        }
        let found = installed(&root);
        assert_eq!(found["demo"].manifest.version, "0.2.0");
        uninstall(&root, "demo").unwrap();
        assert!(installed(&root).is_empty());
        assert!(uninstall(&root, "../x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn revoked_plugin_is_refused_before_file_or_process_access() {
        let root = std::env::temp_dir().join(format!("pt-revoked-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let book = PluginBookStore::load(root.join("plugins.json"));
        book.modify(|b| b.revoked.push(Revoked { id: "demo".into(), version: "0.2.0".into(), reason: "withdrawn".into() })).unwrap();
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "manifestVersion": 1, "id": "demo", "name": "Demo", "version": "0.2.0",
            "description": "d", "author": "a", "license": "MIT",
            "protocol": {"min": 1, "max": 1},
            "executables": {"linux-x86_64": "bin/demo"}, "features": []
        })).unwrap();
        let plugin = Installed { dir: root.join("missing"), manifest, dev: false };
        assert!(plugin.verify_before_run(&book).unwrap_err().contains("was revoked"));
        let dev = Installed { dev: true, ..plugin };
        assert!(dev.verify_before_run(&book).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unsigned_installed_plugin_fails_closed() {
        let root = std::env::temp_dir().join(format!("pt-unsigned-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let book = PluginBookStore::load(root.join("plugins.json"));
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "manifestVersion": 1, "id": "demo", "name": "Demo", "version": "0.2.0",
            "description": "d", "author": "a", "license": "MIT",
            "protocol": {"min": 1, "max": 1},
            "executables": {"linux-x86_64": "bin/demo"}, "features": []
        })).unwrap();
        let plugin = Installed { dir: root.clone(), manifest, dev: false };
        assert!(plugin.verify_before_run(&book).unwrap_err().contains("no pinned publisher key"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stored_pin_record_reaches_file_verifier_as_a_key() {
        let root = std::env::temp_dir().join(format!("pt-pinned-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let book = PluginBookStore::load(root.join("plugins.json"));
        let key = "RWTJ3x8eumFtbX2myiVNwCPKsnyuLBJiOD+qLlGlUhjmB+dvrTXs3QH5";
        book.modify(|b| { check_pin(b, "demo", key, "official").unwrap(); }).unwrap();
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "manifestVersion": 1, "id": "demo", "name": "Demo", "version": "0.2.0",
            "description": "d", "author": "a", "license": "MIT",
            "protocol": {"min": 1, "max": 1},
            "executables": {"linux-x86_64": "bin/demo"}, "features": []
        })).unwrap();
        let plugin = Installed { dir: root.clone(), manifest, dev: false };
        let error = plugin.verify_before_run(&book).unwrap_err();
        assert!(error.contains("installed-file check"), "{error}");
        assert!(!error.contains("public key must start"), "{error}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn index_floor_cannot_move_backwards_and_revocations_follow_new_index() {
        let mut index = protunel_plugin_registry::Index {
            format: 1, generated_at: "2026-12-14T02:00:00Z".into(),
            expires: "2026-12-15T02:00:00Z".into(), plugins: vec![],
            revoked: vec![Revoked { id: "demo".into(), version: "0.2.0".into(), reason: "withdrawn".into() }],
        };
        let newer = advance_index_book(&PluginBook::default(), &index).unwrap();
        assert_eq!(newer.revoked.len(), 1);
        index.generated_at = "2026-12-14T01:00:00Z".into();
        assert!(advance_index_book(&newer, &index).is_err());
    }
}
