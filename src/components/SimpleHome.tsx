import { vpnErrorMessage } from "../vpnError";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { deleteVpn, getRouterConfig, listRouterRules, renameVpn, setNetworkAccess, setSimpleVpn } from "../api";
import { hostKeyId } from "../hooks/useHostKeyMismatches";
import type { RouterRuntimeState } from "../hooks/useRouterEvents";
import type { TunnelRuntimeState } from "../hooks/useTunnelEvents";
import { isWindows } from "../platform";
import { classifyError, routedTunnels } from "../simpleMode";
import type { HostKeyMismatch, RouterConfig, RouterRule, Tunnel, VpnConnection, VpnStatusEvent } from "../types";
import { CopyLine } from "./CopyLine";
import { VpnSettingsDialog } from "./VpnSettingsDialog";
import { ConfirmDialog } from "./ConfirmDialog";
import { PromptDialog } from "./PromptDialog";
import { openMenu, openMenuBelow, type MenuEntry } from "../contextMenu";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { listen } from "@tauri-apps/api/event";

interface Props {
  tunnels: Tunnel[];
  statuses: Record<string, TunnelRuntimeState>;
  router: RouterRuntimeState;
  hostKeyMismatches: Record<string, HostKeyMismatch>;
  /** Opens Settings › Backup to import the administrator's file. */
  onImport: () => void;
  vpns: VpnConnection[];
  vpnStatuses: Record<string, VpnStatusEvent>;
  onError: (text: string) => void;
  onNewVpn: () => void;
  onDisconnectVpn: (vpn: VpnConnection) => void;
}

const DOT: Record<string, string> = {
  disconnected: "bg-slate",
  connecting: "bg-amber",
  reconnecting: "bg-amber",
  connected: "bg-accent",
  error: "bg-coral",
};

/**
 * Simple mode's window: Internal network, independent VPN switches, and a read-only
 * list of the servers it goes through. For people who browse internal sites
 * through tunnels an administrator set up and never need to change them; anything that
 * needs fixing is the administrator's job, so errors say who to ask, not how to fix.
 */
export function SimpleHome({ tunnels, statuses, router, hostKeyMismatches, onImport, vpns, vpnStatuses, onError, onNewVpn, onDisconnectVpn }: Props) {
  const { t } = useTranslation("simple");
  const { t: tv } = useTranslation("vpn");
  const { t: tc } = useTranslation("common");
  const [editingVpn, setEditingVpn] = useState<VpnConnection | null>(null);
  const [deletingVpn, setDeletingVpn] = useState<VpnConnection | null>(null);
  const [renamingVpn, setRenamingVpn] = useState<VpnConnection | null>(null);
  const [pendingVpn, setPendingVpn] = useState<string | null>(null);
  const [rules, setRules] = useState<RouterRule[]>([]);
  const [config, setConfig] = useState<RouterConfig | null>(null);
  const [pending, setPending] = useState(false);

  // Tunnels change on import, which also replaces the rules.
  useEffect(() => {
    listRouterRules().then(setRules).catch(() => {});
    getRouterConfig().then(setConfig).catch(() => {});
  }, [tunnels, router.status]);
  useEffect(() => {
    const listener = listen("router-status", () => { void getRouterConfig().then(setConfig).catch(() => {}); });
    return () => { void listener.then((unlisten) => unlisten()); };
  }, []);

  const on = router.status === "running" && config?.tunnelsAllowed === true;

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

  const toggle = async () => {
    setPending(true);
    try {
      await setNetworkAccess(!on);
      setConfig(await getRouterConfig());
    } catch (err) {
      onError(t("switchFailed", { error: String(err) }));
    } finally {
      setPending(false);
    }
  };

  // The router serves either way; a failed system proxy only means the
  // browser isn't pointed at it, which is worth saying (`router::start`).
  const proxyProblem = on && isWindows && router.message ? router.message : null;
  const statusLine = pending
    ? on
      ? t("turningOff")
      : t("turningOn")
    : router.status === "error"
      ? t("error", { error: router.message ?? "" })
      : on
        ? proxyProblem
          ? t("onNoProxy", { error: proxyProblem })
          : isWindows
            ? t("on")
            : t("onManual")
        : isWindows
          ? t("off")
          : t("offManual");

  const shown = routedTunnels(tunnels, rules, config);

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-4">
      <section
        className={`rounded-xl border p-4 transition-colors ${
          on ? "border-accent/50 bg-accent/10" : "border-border bg-surface"
        }`}
      >
        <div className="flex items-center gap-4">
          <span
            className={`flex h-11 w-11 shrink-0 items-center justify-center rounded-full ${
              on ? "bg-accent text-on-accent" : "bg-bg text-muted"
            }`}
          >
            {/* Globe: "the network", not a particular server. */}
            <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
              <circle cx="12" cy="12" r="9" />
              <path d="M3 12h18M12 3c2.5 2.7 3.8 5.7 3.8 9s-1.3 6.3-3.8 9c-2.5-2.7-3.8-5.7-3.8-9S9.5 5.7 12 3Z" />
            </svg>
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="font-display text-base font-semibold text-text">{t("title")}</h2>
            <p className={`text-xs ${router.status === "error" || proxyProblem ? "text-coral" : "text-muted"}`}>
              {statusLine}
            </p>
          </div>
          <button
            role="switch"
            aria-checked={on}
            aria-label={t("title")}
            onClick={() => void toggle()}
            disabled={pending}
            className={`relative h-7 w-12 shrink-0 rounded-full transition-colors disabled:opacity-60 ${
              on ? "bg-accent" : "bg-slate/40"
            }`}
          >
            <span
              className={`absolute left-1 top-1 h-5 w-5 rounded-full bg-surface shadow transition-transform ${
                on ? "translate-x-5" : ""
              }`}
            />
          </button>
        </div>
        {on && !isWindows && router.port && (
          <div className="mt-3 space-y-1 text-[11px] text-muted">
            <p>{t("pacHint")}</p>
            <CopyLine text={`http://127.0.0.1:${router.port}/protunel.pac`} />
          </div>
        )}
      </section>

      <section className="space-y-1.5">
        <div className="flex items-center justify-between px-1">
          <h3 className="text-xs font-semibold text-text">{tv("title")}</h3>
          <button
            onClick={onNewVpn}
            className="flex items-center gap-1 rounded-lg border border-border bg-surface px-2.5 py-1 text-xs font-medium text-text shadow-sm transition-colors hover:border-accent/50 hover:bg-surface-hover"
          >
            <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
              <path d="M8 3v10M3 8h10" />
            </svg>
            {tv("newVpn")}
          </button>
        </div>
        {vpns.length === 0 ? (
          <p className="rounded-lg border border-border bg-surface px-3.5 py-3 text-xs text-muted">{tv("emptySimple")}</p>
        ) : (
          <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-surface">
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
          </ul>
        )}
      </section>
      {editingVpn && <VpnSettingsDialog showNetworks={false} vpn={editingVpn} onClose={() => setEditingVpn(null)} onError={onError} />}
      {renamingVpn && <PromptDialog title={tv("renameTitle")} label={tv("nameLabel")} initial={renamingVpn.name} confirmLabel={tc("save")}
        onConfirm={(name) => { const v = renamingVpn; setRenamingVpn(null); void renameVpn(v.id, name, v.group).catch((e) => onError(String(e))); }}
        onCancel={() => setRenamingVpn(null)} />}
      {deletingVpn && <ConfirmDialog title={tv("deleteTitle")} message={tv("deleteMessage", { name: deletingVpn.name })} confirmLabel={tc("delete")} tone="danger"
        onConfirm={() => { const v = deletingVpn; setDeletingVpn(null); void deleteVpn(v.id).catch((e) => onError(String(e))); }}
        onCancel={() => setDeletingVpn(null)} />}

      <section className="space-y-1.5">
        <h3 className="px-1 text-xs font-semibold text-text">{t("servers")}</h3>
        <ul className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-surface">
          {shown.length === 0 && <li className="px-3.5 py-3 text-xs text-muted">{t("empty.body")} <button onClick={onImport} className="text-accent">{t("empty.import")}</button></li>}
          {shown.map((tunnel) => {
            const runtime = statuses[tunnel.id];
            const status = runtime?.status ?? "disconnected";
            const keyChanged = !!hostKeyMismatches[hostKeyId(tunnel)] && status !== "connected";
            const problem = keyChanged ? "hostKey" : status === "error" ? classifyError(runtime?.message ?? "") : null;
            const text = problem
              ? t(`problem.${problem}`)
              : status === "connected"
                ? t("status.connected")
                : status === "connecting" || status === "reconnecting"
                  ? t("status.connecting")
                  : on
                    ? t("status.standby")
                    : t("status.off");
            return (
              <li
                key={tunnel.id}
                onContextMenu={(e) => {
                  // Only something worth sending to the administrator.
                  if (problem && runtime?.message) {
                    openMenu(e, [
                      {
                        label: t("copyError"),
                        action: () => void writeText(`${tunnel.name} (${tunnel.host}:${tunnel.port}): ${runtime.message}`),
                      },
                    ]);
                  }
                }}
                className="flex items-center gap-3 px-3.5 py-2.5"
              >
                <span className={`h-2 w-2 shrink-0 rounded-full ${problem ? "bg-coral" : DOT[status]}`} />
                <span className="min-w-0 flex-1 truncate text-sm text-text">{tunnel.name}</span>
                <span
                  // The raw error, for whoever ends up helping.
                  title={problem ? (runtime?.message ?? undefined) : undefined}
                  className={`max-w-[60%] shrink-0 truncate text-right text-[11px] ${problem ? "text-coral" : "text-muted"}`}
                >
                  {text}
                </span>
              </li>
            );
          })}
        </ul>
      </section>

      <p className="mt-auto px-1 text-[11px] text-muted">{t("needChanges")}</p>
    </div>
  );
}
