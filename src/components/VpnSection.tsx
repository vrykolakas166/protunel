import { useState } from "react";
import { vpnErrorMessage } from "../vpnError";
import { useTranslation } from "react-i18next";
import { connectVpn, setSimpleVpn, deleteVpn, importVpnProfile, reconnectVpn, renameVpn } from "../api";
import { openMenu } from "../contextMenu";
import type { VpnConnection, VpnStatusEvent } from "../types";
import { ConfirmDialog } from "./ConfirmDialog";
import { PromptDialog } from "./PromptDialog";
import { VpnSettingsDialog } from "./VpnSettingsDialog";

const DOT_COLOR: Record<string, string> = {
  disconnected: "bg-slate",
  connecting: "bg-amber animate-pulse",
  reconnecting: "bg-amber animate-pulse",
  connected: "bg-accent",
  error: "bg-coral",
};

/** A shield: the VPN rows' mark, so they never read as SSH tunnels. */
const ShieldIcon = () => (
  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" aria-hidden="true">
    <path d="M8 1.5l5.5 2v4.2c0 3.2-2.3 5.8-5.5 6.8-3.2-1-5.5-3.6-5.5-6.8V3.5z" />
  </svg>
);

interface Props {
  vpns: VpnConnection[];
  statuses: Record<string, VpnStatusEvent>;
  /** VPN id to the networks it leads to. */
  networks: Record<string, string[]>;
  /** Opens Settings › Plugins, where profiles are imported. */
  onError: (text: string) => void;
  onDisconnect: (vpn: VpnConnection) => void;
  /** Simple mode: a VPN's switch is remembered, and its networks are the administrator's. */
  simple?: boolean;
}

/** The VPN connections, above the tunnel list. Hidden while there are none. */
export function VpnSection({ vpns, statuses, networks, onError, onDisconnect, simple = false }: Props) {
  const { t } = useTranslation("vpn");
  const { t: tc } = useTranslation("common");
  const [deleting, setDeleting] = useState<VpnConnection | null>(null);
  const [editing, setEditing] = useState<VpnConnection | null>(null);
  const [renaming, setRenaming] = useState<VpnConnection | null>(null);

  const [reconnecting, setReconnecting] = useState<string | null>(null);

  if (vpns.length === 0) return null;

  const connect = (vpn: VpnConnection) => void run(simple ? setSimpleVpn(vpn.id, true) : connectVpn(vpn.id));
  const run = (p: Promise<unknown>) => p.catch((e) => onError(String(e)));
  const reconnect = (vpn: VpnConnection) => {
    setReconnecting(vpn.id);
    void run(reconnectVpn(vpn.id)).finally(() => setReconnecting(null));
  };

  return (
    <section className="border-b border-border px-3 pb-2 pt-1.5" data-tour="vpns">
      <h2 className="mb-1 font-display text-xs font-semibold uppercase tracking-wide text-muted">{t("title")}</h2>
      <ul className="space-y-1">
        {vpns.map((vpn) => {
          const st = statuses[vpn.id];
          const status = st?.status ?? "disconnected";
          const on = simple ? vpn.manualOn : ["connected", "connecting", "reconnecting"].includes(status);
          // Not up although it should be: failed for good, or waiting for its next try.
          const canReconnect = vpn.ready && status !== "connected" && (on || status === "error");
          const detail = !vpn.ready
            ? t("needsDetails")
            : status === "connected"
              ? st?.addresses.join(", ")
              : vpnErrorMessage(st?.message, t);
          return (
            <li
              key={vpn.id}
              data-tunnel-row
              onContextMenu={(e) =>
                openMenu(e, [
                  ...(on || vpn.ready ? [{ label: on ? t("disconnect") : t("connect"), action: () => on ? onDisconnect(vpn) : connect(vpn) }] : []),
                  ...(on && vpn.ready ? [{ label: t("reconnect"), action: () => reconnect(vpn) }] : []),
                  ...(on || vpn.ready ? (["separator"] as const) : []),
                  { label: t("menuSettings"), action: () => setEditing(vpn) },
                  { label: t("menuImportProfile"), action: () => void run(importVpnProfile(vpn.id)) },
                  { label: t("rename"), action: () => setRenaming(vpn) },
                  { label: tc("delete"), action: () => setDeleting(vpn) },
                ])
              }
              className="flex items-center gap-2 rounded-md bg-surface px-2.5 py-1.5"
            >
              <span className={`h-2 w-2 shrink-0 rounded-full ${DOT_COLOR[status]}`} />
              <span className="shrink-0 text-muted">
                <ShieldIcon />
              </span>
              <div className="min-w-0 flex-1">
                <p title={vpn.name} className="truncate font-display text-sm font-medium text-text">
                  {vpn.name}
                </p>
                {detail && (
                  <p
                    title={detail}
                    className={`truncate text-[11px] ${status === "error" || !vpn.ready ? "text-coral" : "text-muted"}`}
                  >
                    {detail}
                  </p>
                )}
                {networks[vpn.id] && (
                  <p title={networks[vpn.id].join("\n")} className="truncate font-mono text-[11px] text-muted">
                    {networks[vpn.id].join(", ")}
                  </p>
                )}
              </div>
              {canReconnect && (
                <button
                  onClick={() => reconnect(vpn)}
                  disabled={reconnecting === vpn.id}
                  title={t("reconnect")}
                  aria-label={`${t("reconnect")}: ${vpn.name}`}
                  className="shrink-0 rounded p-1 text-muted transition-colors hover:bg-surface-hover hover:text-text disabled:opacity-40"
                >
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                    <path d="M13 8a5 5 0 1 1-1.5-3.6L13 6M13 2.8V6H9.8" />
                  </svg>
                </button>
              )}
              {!vpn.ready ? (
                <button
                  onClick={() => setEditing(vpn)}
                  className="shrink-0 rounded px-2 py-0.5 text-xs font-medium text-accent hover:bg-surface-hover"
                >
                  {t("setUp")}
                </button>
              ) : (
              <button
                onClick={() => on ? onDisconnect(vpn) : connect(vpn)}
                aria-pressed={on}
                aria-label={on ? t("disconnect") : t("connect")}
                className={`relative h-5 w-9 shrink-0 rounded-full transition-colors disabled:opacity-40 ${
                  on ? "bg-accent" : "bg-slate/40"
                }`}
              >
                <span
                  className={`absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-surface shadow transition-transform ${
                    on ? "translate-x-4" : ""
                  }`}
                />
              </button>
              )}
            </li>
          );
        })}
      </ul>

      {editing && <VpnSettingsDialog showNetworks={!simple} vpn={editing} onClose={() => setEditing(null)} onError={onError} />}
      {renaming && <PromptDialog title={t("renameTitle")} label={t("nameLabel")} initial={renaming.name} confirmLabel={tc("save")}
        onConfirm={(name) => { const vpn = renaming; setRenaming(null); void run(renameVpn(vpn.id, name, vpn.group)); }}
        onCancel={() => setRenaming(null)} />}
      {deleting && (
        <ConfirmDialog
          title={t("deleteTitle")}
          message={t("deleteMessage", { name: deleting.name })}
          confirmLabel={tc("delete")}
          tone="danger"
          onConfirm={() => {
            const vpn = deleting;
            setDeleting(null);
            void run(deleteVpn(vpn.id));
          }}
          onCancel={() => setDeleting(null)}
        />
      )}
    </section>
  );
}
