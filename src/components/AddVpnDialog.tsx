import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { createVpn, importVpn, installPlugin, listPlugins, setNetworks } from "../api";
import type { PluginInfo } from "../types";
import { matchingVpnPlugins, profileFileName } from "../vpnPluginMatch";
import { Modal } from "./Modal";
import { NetworksField, useNetworksDraft } from "./NetworksField";
import { inputClass, primaryButton, ghostButton } from "./config/parts";
import { VpnConfigFields } from "./VpnConfigFields";
import { usePluginInstalls } from "../hooks/usePluginInstalls";
import { pluginInstallLabel } from "../pluginInstallLabel";

interface Props {
  droppedPath?: string;
  onClose: () => void;
  onDone: (message: string) => void;
  onError: (message: string) => void;
  /** Simple mode does not show networks: an administrator set them up. */
  showNetworks?: boolean;
}

export function AddVpnDialog({ droppedPath, onClose, onDone, onError, showNetworks = true }: Props) {
  const { t } = useTranslation("vpn");
  const jobs = usePluginInstalls();
  const [installing, setInstalling] = useState(false);
  const [plugins, setPlugins] = useState<PluginInfo[] | null>(null);
  const [libraryError, setLibraryError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [selected, setSelected] = useState<PluginInfo | null>(null);
  const [name, setName] = useState("");
  const [config, setConfig] = useState<Record<string, unknown>>({});
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const networks = useNetworksDraft(null);
  const mounted = useRef(true);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  useEffect(() => {
    let active = true;
    // Development mounts twice, and the first cleanup would leave it false for good.
    mounted.current = true;
    listPlugins()
      .then((list) => {
        if (!active) return;
        setPlugins(list.plugins);
        setLibraryError(list.libraryError);
      })
      .catch((error) => {
        if (!active) return;
        setPlugins([]);
        onErrorRef.current(String(error));
      });
    return () => { active = false; mounted.current = false; };
  }, []);

  const visible = plugins === null ? null : droppedPath
    ? matchingVpnPlugins(droppedPath, plugins)
    : plugins.filter((plugin) => plugin.kind === "vpn");

  const run = async (plugin: PluginInfo) => {
    if (busy !== null) return;
    setBusy(plugin.id);
    try {
      let current = plugin;
      if (!plugin.installed) {
        setInstalling(true);
        const version = await installPlugin(plugin.id);
        if (!mounted.current) return;
        setInstalling(false);
        setPlugins((current) => current?.map((item) => item.id === plugin.id ? { ...item, installed: version } : item) ?? null);
        current = (await listPlugins()).plugins.find((item) => item.id === plugin.id) ?? plugin;
        if (!mounted.current) return;
      }
      if (!droppedPath && current.extensions.length === 0 && current.configFields.length > 0) {
        setSelected(current);
        setName(current.name);
        setConfig(Object.fromEntries(current.configFields.filter((f) => f.target === "config" && f.default !== undefined).map((f) => [f.name, f.default])));
        return;
      }
      if (current.extensions.length === 0) throw new Error(t("add.unavailable"));
      const result = await importVpn(plugin.id, true, droppedPath);
      if (result) {
        onDone(result.rulesAdded > 0
          ? t("importedRules", { name: result.vpn.name, count: result.rulesAdded })
          : t("imported", { name: result.vpn.name }));
        onClose();
      }
    } catch (error) {
      if (mounted.current) onError(String(error));
    } finally {
      if (mounted.current) { setBusy(null); setInstalling(false); }
    }
  };

  const create = async () => {
    if (!selected) return;
    setBusy(selected.id);
    try {
      const list = showNetworks ? await networks.commit() : [];
      if (!list) return;
      const result = await createVpn(selected.id, name, config, secrets);
      if (!result) return;
      onClose();
      // Left empty, a VPN that this one replaces keeps the networks it has.
      if (list.length > 0) await setNetworks({ kind: "vpn", id: result.id }, list);
      onDone(t("created", { name: result.name }));
    } catch (error) { onError(String(error)); }
    finally { setBusy(null); }
  };

  return (
    <Modal title={t("add.title")}
      onClose={() => { if (busy === null || installing) onClose(); }} size="lg" dismissible={busy === null || installing}>
      <div className="space-y-3">
        {selected ? <form className="flex flex-col gap-3" onSubmit={(e) => { e.preventDefault(); void create(); }}>
          <label className="flex flex-col gap-1 text-xs text-muted">{t("nameLabel")}
            <input className={inputClass} value={name} required onChange={(e) => setName(e.target.value)} />
          </label>
          <VpnConfigFields fields={selected.configFields} values={config} onValues={setConfig}
            secrets={secrets} onSecrets={setSecrets} />
          {showNetworks && <NetworksField draft={networks} label={t("settings.networks")} hint={t("settings.networksHelp")} disabled={busy !== null} />}
          <div className="flex justify-end gap-2"><button type="button" className={ghostButton} onClick={() => setSelected(null)}>{t("settings.cancel")}</button>
            <button type="submit" disabled={busy !== null} className={primaryButton}>{t(networks.conflicts.length > 0 ? "settings.saveAndMove" : "add.create")}</button></div>
        </form> : <>
        <p className="text-sm text-muted">
          {droppedPath ? t("add.droppedFile", { name: profileFileName(droppedPath) }) : t("add.intro")}
        </p>
        {libraryError && <p className="text-xs text-coral">{t("plugins.libraryError", { error: libraryError })}</p>}
        {visible === null && <p className="text-sm text-muted">{t("plugins.loading")}</p>}
        {visible?.length === 0 && <p className="text-sm text-muted">{t(droppedPath ? "add.noMatch" : "add.empty")}</p>}
        {visible?.map((plugin) => (
          <div key={plugin.id} className="flex flex-wrap items-center gap-3 rounded-lg border border-border bg-bg p-3">
            <div className="min-w-48 flex-1 space-y-1">
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="font-medium text-text">{plugin.name}</span>
                {plugin.official && <span className="rounded bg-accent/12 px-1.5 py-px text-[10px] font-medium text-accent">{t("plugins.official")}</span>}
                {plugin.dev && <span className="rounded bg-accent/12 px-1.5 py-px text-[10px] font-medium text-accent">{t("plugins.dev")}</span>}
              </div>
              {jobs[plugin.id] && <p className="text-xs text-accent" title={jobs[plugin.id].error ?? undefined}>{pluginInstallLabel(jobs[plugin.id], t)}</p>}
              {plugin.description && <p className="text-xs text-muted">{plugin.description}</p>}
              {plugin.publisher && <p className="text-xs text-muted">{t("add.publisher", { name: plugin.publisher })}</p>}
              <p className="text-xs text-muted">{t("add.fileTypes", { types: plugin.extensions.map((ext) => `.${ext}`).join(", ") || t("add.none") })}</p>
            </div>
            {plugin.installed && (plugin.extensions.length > 0 || plugin.configFields.length > 0) ? (
              <button className="rounded bg-accent px-3 py-1.5 text-xs font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
                disabled={busy !== null} onClick={() => void run(plugin)}>{busy === plugin.id ? t("add.working") : plugin.extensions.length > 0 ? t("plugins.importProfile") : t("add.create")}</button>
            ) : !plugin.installed && plugin.available ? (
              <button className="rounded bg-accent px-3 py-1.5 text-xs font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
                disabled={busy !== null} onClick={() => void run(plugin)}>{jobs[plugin.id] && !["done", "failed"].includes(jobs[plugin.id].phase) ? pluginInstallLabel(jobs[plugin.id], t) : busy === plugin.id ? t("add.working") : t("add.installContinue")}</button>
            ) : <span className="text-xs text-muted">{t("add.unavailable")}</span>}
          </div>
        ))}
        </>}
      </div>
    </Modal>
  );
}
