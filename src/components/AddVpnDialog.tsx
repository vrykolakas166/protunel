import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { importVpn, installPlugin, listPlugins } from "../api";
import type { PluginInfo } from "../types";
import { matchingVpnPlugins, profileFileName } from "../vpnPluginMatch";
import { Modal } from "./Modal";

interface Props {
  droppedPath?: string;
  onClose: () => void;
  onDone: (message: string) => void;
  onError: (message: string) => void;
}

export function AddVpnDialog({ droppedPath, onClose, onDone, onError }: Props) {
  const { t } = useTranslation("vpn");
  const [plugins, setPlugins] = useState<PluginInfo[] | null>(null);
  const [libraryError, setLibraryError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  useEffect(() => {
    let active = true;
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
    return () => { active = false; };
  }, []);

  const visible = plugins === null ? null : droppedPath
    ? matchingVpnPlugins(droppedPath, plugins)
    : plugins.filter((plugin) => plugin.kind === "vpn");

  const run = async (plugin: PluginInfo) => {
    if (busy !== null) return;
    setBusy(plugin.id);
    try {
      if (!plugin.installed) {
        const version = await installPlugin(plugin.id);
        setPlugins((current) => current?.map((item) => item.id === plugin.id ? { ...item, installed: version } : item) ?? null);
      }
      const result = await importVpn(plugin.id, true, droppedPath);
      if (result) {
        onDone(result.rulesAdded > 0
          ? t("importedRules", { name: result.vpn.name, count: result.rulesAdded })
          : t("imported", { name: result.vpn.name }));
        onClose();
      }
    } catch (error) {
      onError(String(error));
    } finally {
      setBusy(null);
    }
  };

  return (
    <Modal title={t("add.title")}
      onClose={() => { if (busy === null) onClose(); }} size="lg" dismissible={busy === null}>
      <div className="space-y-3">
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
              {plugin.description && <p className="text-xs text-muted">{plugin.description}</p>}
              {plugin.publisher && <p className="text-xs text-muted">{t("add.publisher", { name: plugin.publisher })}</p>}
              <p className="text-xs text-muted">{t("add.fileTypes", { types: plugin.extensions.map((ext) => `.${ext}`).join(", ") || t("add.none") })}</p>
            </div>
            {plugin.installed && plugin.extensions.length > 0 ? (
              <button className="rounded bg-accent px-3 py-1.5 text-xs font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
                disabled={busy !== null} onClick={() => void run(plugin)}>{busy === plugin.id ? t("add.working") : t("plugins.importProfile")}</button>
            ) : !plugin.installed && plugin.available ? (
              <button className="rounded bg-accent px-3 py-1.5 text-xs font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
                disabled={busy !== null} onClick={() => void run(plugin)}>{busy === plugin.id ? t("add.working") : t("add.installContinue")}</button>
            ) : <span className="text-xs text-muted">{t("add.unavailable")}</span>}
          </div>
        ))}
      </div>
    </Modal>
  );
}
