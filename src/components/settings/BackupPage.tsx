import { useState } from "react";
import { useTranslation } from "react-i18next";
import { removeAllData } from "../../api";
import type { Tunnel } from "../../types";
import { ConfigFlow } from "../ConfigFlow";
import { ConfirmDialog } from "../ConfirmDialog";
import { Group, Row } from "./parts";

export function BackupPage({
  tunnels,
  simple,
  inBackupFlow,
  onBackupFlow,
  onImported,
  onOpenHosts,
  onError,
}: {
  tunnels: Tunnel[];
  simple: boolean;
  inBackupFlow: boolean;
  onBackupFlow: (inFlow: boolean) => void;
  onImported: () => void;
  onOpenHosts: () => void;
  onError: (message: string | null) => void;
}) {
  const { t } = useTranslation("settingsPanel");
  const [asking, setAsking] = useState(false);
  const [removing, setRemoving] = useState(false);

  const removeAll = async () => {
    setAsking(false);
    setRemoving(true);
    onError(null);
    try {
      // protunel restarts: on success this page is gone in a moment.
      await removeAllData();
    } catch (err) {
      setRemoving(false);
      onError(t("removeAll.failed", { message: String(err) }));
    }
  };
  return (
    <>
      <div data-tour="settings-config">
        <ConfigFlow tunnels={tunnels} onImported={onImported} onBusyChange={onBackupFlow} />
      </div>
      {!inBackupFlow && !simple && (
        <Group title={t("groups.security")} tour="settings-hosts">
          <Row
            title={t("knownHostsTitle")}
            description={t("knownHostsHint")}
            control={
              <button
                onClick={onOpenHosts}
                className="shrink-0 rounded border border-border bg-surface px-2.5 py-1 text-xs font-medium text-text hover:bg-surface-hover"
              >
                {t("manageKnownHosts")}
              </button>
            }
          />
        </Group>
      )}
      {/* Not in Simple mode: an administrator set that up. */}
      {!inBackupFlow && !simple && (
        <Group title={t("removeAll.title")}>
          <Row
            title={t("removeAll.row")}
            description={t("removeAll.hint")}
            control={
              <button
                onClick={() => setAsking(true)}
                disabled={removing}
                className="shrink-0 rounded border border-coral/50 bg-surface px-2.5 py-1 text-xs font-medium text-coral hover:bg-coral/10 disabled:opacity-50"
              >
                {t(removing ? "removeAll.busy" : "removeAll.button")}
              </button>
            }
          />
        </Group>
      )}
      {asking && (
        <ConfirmDialog
          title={t("removeAll.askTitle")}
          message={t("removeAll.ask")}
          confirmLabel={t("removeAll.confirm")}
          onConfirm={() => void removeAll()}
          onCancel={() => setAsking(false)}
        />
      )}
    </>
  );
}
