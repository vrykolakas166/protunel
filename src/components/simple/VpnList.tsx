import { useState } from "react";
import { useTranslation } from "react-i18next";
import { deleteVpn, renameVpn, setSimpleVpn } from "../../api";
import { openMenu, openMenuBelow, type MenuEntry } from "../../contextMenu";
import type { VpnConnection, VpnStatusEvent } from "../../types";
import { vpnErrorMessage } from "../../vpnError";
import { ConfirmDialog } from "../ConfirmDialog";
import { PromptDialog } from "../PromptDialog";
import { VpnSettingsDialog } from "../VpnSettingsDialog";

const DOT: Record<string, string> = {
  disconnected: "bg-slate",
  connecting: "bg-amber",
  reconnecting: "bg-amber",
  connected: "bg-accent",
  error: "bg-coral",
};

interface Props {
  vpns: VpnConnection[];
  vpnStatuses: Record<string, VpnStatusEvent>;
  onNewVpn: () => void;
  onDisconnectVpn: (vpn: VpnConnection) => void;
  onError: (text: string) => void;
}

/** The person's own VPN accounts, each with its own switch. */
export function VpnList({ vpns, vpnStatuses, onNewVpn, onDisconnectVpn, onError }: Props) {
  const { t } = useTranslation("simple");
  const { t: tv } = useTranslation("vpn");
  const { t: tc } = useTranslation("common");
  const [editingVpn, setEditingVpn] = useState<VpnConnection | null>(null);
  const [deletingVpn, setDeletingVpn] = useState<VpnConnection | null>(null);
  const [renamingVpn, setRenamingVpn] = useState<VpnConnection | null>(null);
  const [pendingVpn, setPendingVpn] = useState<string | null>(null);

  const vpnMenu = (v: VpnConnection): MenuEntry[] => [
    { label: tv("profileAndDns"), action: () => setEditingVpn(v) },
    { label: tv("rename"), action: () => setRenamingVpn(v) },
    "separator",
    { label: tc("delete"), action: () => setDeletingVpn(v) },
  ];

  const toggleVpn = async (vpn: VpnConnection) => {
    if (vpn.manualOn) { onDisconnectVpn(vpn); return; }
    setPendingVpn(vpn.id);
    try {
      await setSimpleVpn(vpn.id, true);
    } catch (err) {
      onError(String(err));
    } finally {
      setPendingVpn(null);
    }
  };

  return (
    <section aria-label={tv("title")} className="space-y-1.5">
      <div className="flex items-center justify-between gap-3 px-1">
        <h2 className="text-xs font-semibold text-text">{tv("title")}</h2>
        {/* As "New" in Full mode's toolbar. */}
        <button
          onClick={onNewVpn}
          className="flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-sm font-semibold text-on-accent shadow-sm transition-all hover:-translate-y-px hover:bg-accent-hover hover:shadow-md"
        >
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
            <path d="M8 3v10M3 8h10" />
          </svg>
          {t("empty.vpn")}
        </button>
      </div>
      {vpns.length > 0 && <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-surface">
        {vpns.map((v) => {
          const status = vpnStatuses[v.id]?.status ?? "disconnected";
          const detail = !v.ready ? tv("needsDetails")
            : status === "connected" ? tv("status.connected", { addresses: vpnStatuses[v.id]?.addresses.join(", ") || "" })
            : status === "connecting" || status === "reconnecting" ? tv("status.connecting")
            : status === "error" ? (vpnErrorMessage(vpnStatuses[v.id]?.message, tv) ?? t("problem.other")) : tv("status.off");
          return (
            <li key={v.id} className="flex items-center gap-2.5 px-3 py-2.5" onContextMenu={(e) => openMenu(e, vpnMenu(v))}>
              <span className={`h-2 w-2 shrink-0 rounded-full ${!v.ready || status === "error" ? "bg-coral" : DOT[status]}`} />
              <div className="min-w-0 flex-1">
                <p className="truncate text-sm text-text">{v.name}</p>
                <p title={vpnErrorMessage(vpnStatuses[v.id]?.message, tv) ?? undefined} className={`truncate text-[11px] ${!v.ready || status === "error" ? "text-coral" : "text-muted"}`}>{detail}</p>
              </div>
              {!v.ready && (
                <button onClick={() => setEditingVpn(v)} className="shrink-0 rounded-lg bg-accent px-2.5 py-1 text-xs font-medium text-on-accent hover:bg-accent-hover">
                  {tv("setUp")}
                </button>
              )}
              <button
                onClick={(e) => openMenuBelow(e.currentTarget, vpnMenu(v))}
                aria-label={tv("options", { name: v.name })}
                title={tv("options", { name: v.name })}
                className="shrink-0 rounded-lg p-1.5 text-muted transition-colors hover:bg-surface-hover hover:text-text"
              >
                {/* Sliders: adjust this VPN; the app's settings are the gear above. */}
                <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
                  <path d="M2.5 4.5h6M11.5 4.5h2M2.5 11.5h2M7.5 11.5h6" />
                  <circle cx="10" cy="4.5" r="1.5" />
                  <circle cx="6" cy="11.5" r="1.5" />
                </svg>
              </button>
              <button role="switch" aria-checked={v.manualOn} aria-label={`${v.name}: ${v.manualOn ? tv("disconnect") : tv("connect")}`}
                disabled={!v.ready || pendingVpn === v.id} onClick={() => void toggleVpn(v)}
                className={`relative h-6 w-10 shrink-0 rounded-full disabled:opacity-40 ${v.manualOn ? "bg-accent" : "bg-slate/40"}`}>
                <span className={`absolute left-0.5 top-0.5 h-5 w-5 rounded-full bg-surface shadow transition-transform ${v.manualOn ? "translate-x-4" : ""}`} />
              </button>
            </li>
          );
        })}
      </ul>}
      {editingVpn && <VpnSettingsDialog showNetworks={false} vpn={editingVpn} onClose={() => setEditingVpn(null)} onError={onError} />}
      {renamingVpn && <PromptDialog title={tv("renameTitle")} label={tv("nameLabel")} initial={renamingVpn.name} confirmLabel={tc("save")}
        onConfirm={(name) => { const v = renamingVpn; setRenamingVpn(null); void renameVpn(v.id, name, v.group).catch((e) => onError(String(e))); }}
        onCancel={() => setRenamingVpn(null)} />}
      {deletingVpn && <ConfirmDialog title={tv("deleteTitle")} message={tv("deleteMessage", { name: deletingVpn.name })} confirmLabel={tc("delete")} tone="danger"
        onConfirm={() => { const v = deletingVpn; setDeletingVpn(null); void deleteVpn(v.id).catch((e) => onError(String(e))); }}
        onCancel={() => setDeletingVpn(null)} />}
    </section>
  );
}
