// A VPN's settings: the plugin's own fields (from its manifest), the name
// servers to use for it, and "import your profile" for plugins that read one.

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getVpnForm, importVpnProfile, saveVpnForm } from "../api";
import type { VpnConnection, VpnForm } from "../types";
import { Modal } from "./Modal";
import { ghostButton, inputClass, primaryButton } from "./config/parts";

interface Props {
  vpn: VpnConnection;
  onClose: () => void;
  onError: (text: string) => void;
}

export function VpnSettingsDialog({ vpn, onClose, onError }: Props) {
  const { t } = useTranslation("vpn");
  const [form, setForm] = useState<VpnForm | null>(null);
  const [values, setValues] = useState<Record<string, unknown>>({});
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [cleared, setCleared] = useState<string[]>([]);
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
      const servers = dns.split(/[\s,]+/).filter(Boolean);
      await saveVpnForm(vpn.id, values, secrets, cleared, servers);
      onClose();
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const importProfile = async () => {
    try {
      if (await importVpnProfile(vpn.id)) setImported(true);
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
          {form.fields.map((f) => {
            const isSecret = f.target === "secrets";
            const set = form.secretsSet.includes(f.name) && !cleared.includes(f.name);
            return (
              <label key={f.name} className="flex flex-col gap-1 text-xs text-muted">
                <span>
                  {f.label}
                  {f.scope === "shared" && <span className="ml-1 text-[10px]">· {t("settings.shared")}</span>}
                </span>
                {f.kind === "boolean" ? (
                  <input
                    type="checkbox"
                    className="self-start"
                    checked={values[f.name] === true}
                    onChange={(e) => setValues({ ...values, [f.name]: e.target.checked })}
                  />
                ) : f.kind === "select" ? (
                  <select
                    className={inputClass}
                    value={String(values[f.name] ?? f.default ?? "")}
                    onChange={(e) => setValues({ ...values, [f.name]: e.target.value })}
                  >
                    {(f.options ?? []).map((o) => (
                      <option key={o.value} value={o.value}>
                        {o.label}
                      </option>
                    ))}
                  </select>
                ) : isSecret ? (
                  <span className="flex gap-2">
                    {f.kind === "pem" ? (
                      <textarea
                        className={`${inputClass} h-20`}
                        placeholder={set ? t("settings.secretKept") : f.placeholder}
                        value={secrets[f.name] ?? ""}
                        onChange={(e) => setSecrets({ ...secrets, [f.name]: e.target.value })}
                      />
                    ) : (
                      <input
                        type="password"
                        autoComplete="off"
                        className={inputClass}
                        placeholder={set ? t("settings.secretKept") : f.placeholder}
                        value={secrets[f.name] ?? ""}
                        onChange={(e) => setSecrets({ ...secrets, [f.name]: e.target.value })}
                      />
                    )}
                    {set && (
                      <button type="button" className={ghostButton} onClick={() => setCleared([...cleared, f.name])}>
                        {t("settings.clear")}
                      </button>
                    )}
                  </span>
                ) : (
                  <input
                    type={f.kind === "number" ? "number" : "text"}
                    className={inputClass}
                    placeholder={f.placeholder}
                    value={String(values[f.name] ?? "")}
                    onChange={(e) =>
                      setValues({
                        ...values,
                        [f.name]: e.target.value === "" ? null : f.kind === "number" ? Number(e.target.value) : e.target.value,
                      })
                    }
                  />
                )}
                {f.help && <span className="text-[11px]">{f.help}</span>}
              </label>
            );
          })}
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
            <button type="submit" className={primaryButton} disabled={busy}>
              {t("settings.save")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}
