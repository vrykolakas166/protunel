// A VPN's settings: the plugin's own fields (from its manifest), the name
// servers to use for it, and "import your profile" for plugins that read one.

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getVpnForm, importVpnProfile, saveVpnForm, setNetworks } from "../api";
import type { VpnConnection, VpnForm } from "../types";
import { Modal } from "./Modal";
import { NetworksField, useNetworksDraft } from "./NetworksField";
import { VpnConfigFields } from "./VpnConfigFields";
import { ghostButton, inputClass, primaryButton } from "./config/parts";

interface Props {
  vpn: VpnConnection;
  onClose: () => void;
  onError: (text: string) => void;
  /** Simple mode does not show networks: an administrator set them up. */
  showNetworks?: boolean;
}

export function VpnSettingsDialog({ vpn, onClose, onError, showNetworks = true }: Props) {
  const { t } = useTranslation("vpn");
  const [form, setForm] = useState<VpnForm | null>(null);
  const [values, setValues] = useState<Record<string, unknown>>({});
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [cleared, setCleared] = useState<string[]>([]);
  const route = { kind: "vpn", id: vpn.id } as const;
  const networks = useNetworksDraft(route);
  const [dns, setDns] = useState("");
  const [busy, setBusy] = useState(false);
  const [imported, setImported] = useState(false);

  useEffect(() => {
    getVpnForm(vpn.id)
      .then((f) => {
        setForm(f);
        setValues(f.values);
        setDns(f.dnsServers.join(", "));
      })
      .catch((e) => onError(String(e)));
  }, [vpn.id, onError]);

  const save = async () => {
    setBusy(true);
    try {
      const list = showNetworks ? await networks.commit() : null;
      if (showNetworks && !list) return;
      const servers = dns.split(/[\s,]+/).filter(Boolean);
      await saveVpnForm(vpn.id, values, secrets, cleared, servers);
      if (list) await setNetworks(route, list);
      onClose();
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const importProfile = async () => {
    try {
      if (await importVpnProfile(vpn.id)) {
        setImported(true);
        networks.reload();
      }
    } catch (e) {
      onError(String(e));
    }
  };

  return (
    <Modal title={t("settings.title", { name: vpn.name })} size="md" onClose={onClose}>
      {!form ? (
        <p className="text-sm text-muted">{t("settings.loading")}</p>
      ) : (
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            void save();
          }}
        >
          <p className="text-xs text-muted">{t("settings.plugin", { name: form.pluginName })}</p>
          {form.canImport && (
            <div className="flex items-center gap-2 rounded-lg border border-border bg-surface p-2.5">
              <p className="min-w-0 flex-1 text-xs text-text">
                {imported ? t("settings.profileImported") : vpn.ready ? t("settings.profileReady") : t("settings.profileMissing")}
              </p>
              <button type="button" className={ghostButton} onClick={() => void importProfile()}>
                {t("settings.importProfile")}
              </button>
            </div>
          )}
          <VpnConfigFields fields={form.fields} values={values} onValues={setValues}
            secrets={secrets} onSecrets={setSecrets} secretsSet={form.secretsSet}
            cleared={cleared} onCleared={setCleared} />
          {showNetworks && <NetworksField draft={networks} label={t("settings.networks")} hint={t("settings.networksHelp")} disabled={busy} />}
          <label className="flex flex-col gap-1 text-xs text-muted">
            {t("settings.dns")}
            <input
              className={inputClass}
              placeholder="10.0.0.53, 10.0.0.54"
              value={dns}
              onChange={(e) => setDns(e.target.value)}
            />
            <span className="text-[11px]">{t("settings.dnsHelp")}</span>
          </label>
          <div className="flex justify-end gap-2">
            <button type="button" className={ghostButton} onClick={onClose}>
              {t("settings.cancel")}
            </button>
            <button type="submit" className={primaryButton} disabled={busy || (showNetworks && networks.loading)}>
              {networks.conflicts.length > 0 ? t("settings.saveAndMove") : t("settings.save")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}
