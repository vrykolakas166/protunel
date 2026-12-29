import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { VpnConnection, VpnStatusEvent } from "../types";
import { resolveVpnIdentity } from "../api";
import { Modal } from "./Modal";

export function VpnIdentityDialog({ vpn, status, onClose, onError }: {
  vpn: VpnConnection; status: VpnStatusEvent; onClose: () => void; onError: (error: string) => void;
}) {
  const { t } = useTranslation("vpn");
  const [busy, setBusy] = useState(false);
  const changed = status.errorCode === "server_identity_changed";
  const identity = status.serverIdentity;
  if (!identity) return null;
  const act = async () => {
    setBusy(true);
    try { await resolveVpnIdentity(vpn.id, !changed); onClose(); }
    catch (error) { onError(String(error)); setBusy(false); }
  };
  return <Modal title={t(changed ? "identity.changedTitle" : "identity.untrustedTitle")} size="md" onClose={onClose}>
    <div className="space-y-3 text-sm text-text">
      <p>{t(changed ? "identity.changedBody" : "identity.untrustedBody", { name: vpn.name, gateway: String(vpn.config.gateway || identity.subject) })}</p>
      <p>{t("identity.subject", { subject: identity.subject })}</p>
      {changed && <p className="break-all text-xs">{t("identity.savedPin", { pin: String(vpn.config.serverCert ?? "") })}</p>}
      <p className="break-all rounded border border-border bg-bg p-2 font-mono text-xs">{t("identity.offeredPin", { pin: identity.value })}</p>
      <p className="text-xs text-muted">{identity.reason}</p>
      {changed && <p className="rounded border border-amber/40 bg-amber/10 p-2 text-xs">{t("identity.warning")}</p>}
      <div className="flex justify-end gap-2">
        <button className="rounded px-3 py-1.5 text-muted hover:bg-surface-hover" onClick={onClose}>{t("settings.cancel")}</button>
        <button className="rounded bg-accent px-3 py-1.5 text-on-accent disabled:opacity-50" disabled={busy} onClick={() => void act()}>
          {t(changed ? "identity.forget" : "identity.trust")}
        </button>
      </div>
    </div>
  </Modal>;
}
