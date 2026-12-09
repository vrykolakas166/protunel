import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { importVpn, installPlugin, listPlugins, uninstallPlugin } from "../../api";
import type { PluginInfo } from "../../types";
import { Group, Row } from "./parts";

const primaryButton =
  "shrink-0 rounded bg-accent px-3 py-1.5 text-xs font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50";
const secondaryButton =
  "shrink-0 rounded border border-border bg-surface px-3 py-1.5 text-xs font-medium text-text hover:bg-surface-hover disabled:opacity-50";
const badge = "ml-1.5 rounded bg-accent/12 px-1.5 py-px text-[10px] font-medium text-accent";

/** Settings › Plugins: the online library, installed plugins, profile import. */
export function PluginsPage({ onError }: { onError: (message: string) => void }) {
  const { t } = useTranslation("vpn");
  const [plugins, setPlugins] = useState<PluginInfo[] | null>(null);
  const [libraryError, setLibraryError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  const load = async () => {
    try {
      const list = await listPlugins();
      setPlugins(list.plugins);
      setLibraryError(list.libraryError);
    } catch (e) {
      onError(String(e));
      setPlugins([]);
    }
  };

  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const act = async (id: string, action: () => Promise<string | null>) => {
    setBusy(id);
    setNote(null);
    try {
      const done = await action();
      if (done) setNote(done);
      await load();
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(null);
    }
  };

  const doImport = (p: PluginInfo) =>
    act(p.id, async () => {
      const result = await importVpn(p.id, true);
      if (!result) return null;
      return result.rulesAdded > 0
        ? t("importedRules", { name: result.vpn.name, count: result.rulesAdded })
        : t("imported", { name: result.vpn.name });
    });

  return (
    <>
      <p className="text-xs text-muted">{t("plugins.intro")}</p>
      {libraryError && <p className="text-xs text-coral">{t("plugins.libraryError", { error: libraryError })}</p>}
      {note && <p className="text-xs text-accent">{note}</p>}
      <Group>
        {plugins === null && <p className="px-3 py-3 text-xs text-muted">{t("plugins.loading")}</p>}
        {plugins?.length === 0 && <p className="px-3 py-3 text-xs text-muted">{t("plugins.empty")}</p>}
        {plugins?.map((p) => {
          const canUpdate = p.installed && p.available && p.available !== p.installed && !p.dev;
          return (
            <Row
              key={p.id}
              title={p.name}
              description={
                <>
                  {p.description}
                  <span className="mt-0.5 block">
                    {p.installed ? t("plugins.installed", { version: p.installed }) : t("plugins.notInstalled")}
                    {p.official && <span className={badge}>{t("plugins.official")}</span>}
                    {p.dev && <span className={badge}>{t("plugins.dev")}</span>}
                  </span>
                </>
              }
              control={
                <div className="flex flex-wrap justify-end gap-1.5">
                  {p.installed && p.extensions.length > 0 && (
                    <button className={primaryButton} disabled={busy !== null} onClick={() => void doImport(p)}>
                      {t("plugins.importProfile")}
                    </button>
                  )}
                  {!p.installed && p.available && (
                    <button
                      className={primaryButton}
                      disabled={busy !== null}
                      onClick={() =>
                        void act(p.id, async () =>
                          t("plugins.installedOk", { name: p.name, version: await installPlugin(p.id) }),
                        )
                      }
                    >
                      {t("plugins.install")}
                    </button>
                  )}
                  {canUpdate && (
                    <button
                      className={secondaryButton}
                      disabled={busy !== null}
                      onClick={() =>
                        void act(p.id, async () =>
                          t("plugins.installedOk", { name: p.name, version: await installPlugin(p.id) }),
                        )
                      }
                    >
                      {t("plugins.update", { version: p.available })}
                    </button>
                  )}
                  {p.installed && !p.dev && (
                    <button
                      className={secondaryButton}
                      disabled={busy !== null}
                      onClick={() =>
                        void act(p.id, async () => {
                          await uninstallPlugin(p.id);
                          return null;
                        })
                      }
                    >
                      {t("plugins.uninstall")}
                    </button>
                  )}
                </div>
              }
            />
          );
        })}
      </Group>
    </>
  );
}
