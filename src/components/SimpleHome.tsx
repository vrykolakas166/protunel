import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { connectTunnel, disconnectTunnel, getRouterConfig, listRouterRules, pickImportFile, previewImport, setNetworkAccess } from "../api";
import { hostKeyId } from "../hooks/useHostKeyMismatches";
import type { RouterRuntimeState } from "../hooks/useRouterEvents";
import { useTun } from "../hooks/useTun";
import type { TunnelRuntimeState } from "../hooks/useTunnelEvents";
import { isWindows } from "../platform";
import { adminReport, classifyError, openNetworks, routedTunnels, serverHealth, simpleState, type SimpleState } from "../simpleMode";
import type { HostKeyMismatch, ImportPreview, RouterConfig, RouterRule, Tunnel, VpnConnection, VpnStatusEvent } from "../types";
import { CopyLine } from "./CopyLine";
import { AddressCheck } from "./simple/AddressCheck";
import { SetupFile } from "./simple/SetupFile";
import { StateIcon } from "./simple/StateIcon";
import { VpnList } from "./simple/VpnList";

interface Props {
  tunnels: Tunnel[];
  statuses: Record<string, TunnelRuntimeState>;
  router: RouterRuntimeState;
  hostKeyMismatches: Record<string, HostKeyMismatch>;
  vpns: VpnConnection[];
  vpnStatuses: Record<string, VpnStatusEvent>;
  onMessage: (text: string, isError: boolean) => void;
  onNewVpn: () => void;
  onDisconnectVpn: (vpn: VpnConnection) => void;
}

const FRAME: Record<SimpleState, string> = {
  off: "border-border bg-surface",
  connecting: "border-border bg-surface",
  ready: "border-accent/50 bg-accent/10",
  partly: "border-amber/50 bg-amber/10",
  down: "border-coral/50 bg-coral/10",
};
/** The switch was turned on, so it never looks off; but green would say it works. */
const TRACK: Record<SimpleState, string> = { off: "bg-slate/50", connecting: "bg-accent", ready: "bg-accent", partly: "bg-amber", down: "bg-coral" };
const link = "font-medium text-accent hover:underline disabled:opacity-50";
const small = "rounded-lg border border-border bg-surface px-2.5 py-1 text-xs font-medium text-text hover:bg-surface-hover disabled:opacity-50";

/**
 * Simple mode's window, for people who open internal sites through connections an
 * administrator set up. It answers three things: do the sites open, if not whose turn
 * it is, and how to start. What needs no attention stays one click away.
 */
export function SimpleHome({ tunnels, statuses, router, hostKeyMismatches, vpns, vpnStatuses, onMessage, onNewVpn, onDisconnectVpn }: Props) {
  const { t } = useTranslation("simple");
  const { tun } = useTun(true);
  const [rules, setRules] = useState<RouterRule[]>([]);
  const [config, setConfig] = useState<RouterConfig | null>(null);
  const [turning, setTurning] = useState<"on" | "off" | null>(null);
  const [retrying, setRetrying] = useState(false);
  const [details, setDetails] = useState(false);
  const [checking, setChecking] = useState(false);
  const [copied, setCopied] = useState(false);
  const [setup, setSetup] = useState<{ path: string; preview: ImportPreview } | null>(null);

  // Tunnels change on import, which also replaces the rules.
  const load = useCallback(() => {
    listRouterRules().then(setRules).catch(() => {});
    getRouterConfig().then(setConfig).catch(() => {});
  }, []);
  useEffect(load, [load, tunnels, router.status]);
  useEffect(() => {
    const listener = listen("router-status", load);
    return () => void listener.then((unlisten) => unlisten());
  }, [load]);

  const on = router.status === "running" && config?.tunnelsAllowed === true;
  const failedToStart = router.status === "error";
  const card = tun?.phase === "on";
  // Linux with the helper has only the card; an AppImage has an address to paste.
  const byHand = !isWindows && !tun?.supported;
  const proxyProblem = isWindows && !card ? router.message : null;
  const cardProblem = !isWindows && !byHand && tun?.phase === "error" ? (tun.message ?? "") : null;

  const servers = routedTunnels(tunnels, rules, config).map((tunnel) => {
    const runtime = statuses[tunnel.id];
    const keyChanged = !!hostKeyMismatches[hostKeyId(tunnel)];
    const health = serverHealth(runtime, keyChanged);
    return { tunnel, health, message: runtime?.message ?? null, problem: health !== "bad" ? null : keyChanged ? ("hostKey" as const) : classifyError(runtime?.message ?? "") };
  });
  const bad = on ? servers.filter((s) => s.problem) : [];
  const state: SimpleState = failedToStart
    ? "down"
    : turning === "on"
      ? "connecting"
      : simpleState(on, !proxyProblem && cardProblem === null, servers.map((s) => s.health));
  const computerProblem = failedToStart || (on && (!!proxyProblem || cardProblem !== null || servers.length === 0));
  // Asking for another try can only help with these.
  const canRetry = computerProblem || bad.some((s) => s.problem !== "hostKey");
  const configured = openNetworks(rules, true, vpns);

  const line = turning === "off"
    ? t("turningOff")
    : failedToStart
      ? t("line.notStarted")
      : on && (proxyProblem || cardProblem !== null)
        ? t("line.notReachable")
        : state === "partly"
          ? t("line.partly", { bad: bad.length, count: servers.length })
          : state === "ready"
            ? t(byHand ? "line.readyByHand" : card ? "line.readyAll" : "line.readyBrowser")
            : t(`line.${state}`);

  const turn = async (next: boolean) => {
    setTurning(next ? "on" : "off");
    if (!next) setChecking(false);
    try {
      await setNetworkAccess(next);
    } catch (err) {
      onMessage(t("switchFailed", { error: String(err) }), true);
    } finally {
      setConfig(await getRouterConfig().catch(() => config));
      setTurning(null);
    }
  };
  // A server being retried has a task of its own, waiting up to 30 seconds.
  const retry = async () => {
    setRetrying(true);
    // Long enough to be seen: a refusal can come back at once.
    const seen = new Promise((r) => setTimeout(r, 800));
    try {
      if (computerProblem) await turn(true);
      for (const { tunnel, problem } of bad) {
        if (problem === "hostKey") continue;
        await disconnectTunnel(tunnel.id);
        await connectTunnel(tunnel.id);
      }
    } catch (err) {
      onMessage(String(err), true);
    }
    await seen;
    setRetrying(false);
  };
  const copyForAdmin = async () => {
    const version = await getVersion().catch(() => "?");
    await writeText(adminReport({ version, state, servers, router: router.message, card: tun?.message ?? null, open: openNetworks(rules, on, vpns) }));
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };
  const openFile = async (choose: () => Promise<string | null>) => {
    try {
      const path = await choose();
      if (path) setSetup({ path, preview: await previewImport(path) });
    } catch (err) {
      onMessage(t("setup.failed", { error: String(err) }), true);
    }
  };
  const chooseFile = () => openFile(pickImportFile);
  // The same file, dropped anywhere on the window. A VPN profile is not one (`useVpnFileDrop`).
  const dropped = useRef(openFile);
  dropped.current = openFile;
  useEffect(() => {
    const listener = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type !== "drop" || payload.paths.length !== 1 || !/\.json$/i.test(payload.paths[0])) return;
      if (!document.querySelector('[aria-modal="true"]')) void dropped.current(async () => payload.paths[0]);
    });
    return () => void listener.then((unlisten) => unlisten());
  }, []);

  const dialog = setup && (
    <SetupFile
      {...setup}
      again={tunnels.length > 0 || vpns.length > 0}
      onClose={() => setSetup(null)}
      onDone={(result) => {
        setSetup(null);
        if (result.pluginErrors.length) onMessage(t("setup.pluginErrors", { errors: result.pluginErrors.join("; ") }), true);
        if (result.tunnelsAdded + result.tunnelsUpdated > 0) void turn(true);
      }}
    />
  );

  if (tunnels.length === 0 && vpns.length === 0) {
    return (
      <div className="flex min-h-0 flex-1 overflow-y-auto p-6">
        {/* Auto margins, not centring: a window too short scrolls from the top. */}
        <div className="m-auto flex flex-col items-center gap-4 text-center">
        <StateIcon state="off" />
        <div className="max-w-sm space-y-1">
          <h2 className="font-display text-lg font-semibold text-text">{t("empty.title")}</h2>
          <p className="text-sm text-muted">{t("empty.body")}</p>
        </div>
        <button onClick={() => void chooseFile()} className="rounded-lg bg-accent px-4 py-2 text-sm font-semibold text-on-accent hover:bg-accent-hover">
          {t("empty.import")}
        </button>
        <p className="text-xs text-muted">{t("empty.drop")}</p>
        <button onClick={onNewVpn} className="mt-2 text-xs text-muted hover:text-text hover:underline">{t("empty.vpn")}</button>
        </div>
        {dialog}
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-4">
      {tunnels.length > 0 && (
        <section data-tour="access" className={`rounded-xl border transition-colors ${FRAME[state]}`}>
          <div className="flex items-center gap-4 p-4">
            <StateIcon state={state} />
            <div className="min-w-0 flex-1" role="status">
              <h2 className="font-display text-lg font-semibold leading-tight text-text">{t(`state.${state}`)}</h2>
              <p className="mt-0.5 text-sm text-muted">{line}</p>
            </div>
            <button
              role="switch"
              aria-checked={on}
              aria-label={t("title")}
              onClick={() => void turn(!on)}
              disabled={turning !== null}
              className={`relative h-8 w-14 shrink-0 rounded-full transition-colors focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:ring-offset-2 focus-visible:ring-offset-bg disabled:opacity-60 ${TRACK[on ? state : "off"]}`}
            >
              <span className={`absolute left-1 top-1 h-6 w-6 rounded-full bg-surface shadow transition-transform ${on ? "translate-x-6" : ""}`} />
            </button>
          </div>

          {(bad.length > 0 || computerProblem) && (
            <div className="space-y-2.5 border-t border-border px-4 py-3">
              {bad.map(({ tunnel, problem }) => (
                <p key={tunnel.id} className="text-sm text-text">
                  <span className="font-semibold">{tunnel.name}:</span> {t(problem === "unreachable" && servers.some((s) => s.health === "ok") ? "problem.unreachableOne" : `problem.${problem}`)}
                </p>
              ))}
              {computerProblem && <p className="text-sm text-text">{t("problem.computer")}</p>}
              <div className="flex flex-wrap gap-2">
                {canRetry && <button onClick={() => void retry()} disabled={turning !== null || retrying} className={small}>{t(retrying ? "retrying" : "retry")}</button>}
                <button onClick={() => void copyForAdmin()} className={small}>{t(copied ? "copied" : "copyForAdmin")}</button>
              </div>
            </div>
          )}

          {on && byHand && router.port && (
            <div className="space-y-1 border-t border-border px-4 py-3 text-xs text-muted">
              <p>{t("pacHint")}</p>
              <CopyLine text={`http://127.0.0.1:${router.port}/protunel.pac`} />
            </div>
          )}

          <div className="border-t border-border px-4 py-2.5 text-xs">
            <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
              <button aria-expanded={details} onClick={() => setDetails(!details)} className="text-muted hover:text-text">
                {t("details", { servers: t("setup.servers", { count: servers.length }), addresses: t("addresses", { count: configured.length }) })}{" "}
                <span aria-hidden="true">{details ? "▴" : "▾"}</span>
              </button>
              {on && (checking || state !== "connecting") && (
                <button aria-expanded={checking} onClick={() => setChecking(!checking)} className={link}>{t(checking ? "check.hide" : "check.ask")}</button>
              )}
            </div>
            {details && (
              <div className="mt-2 grid gap-3 sm:grid-cols-2">
                <ul className="space-y-1">
                  {servers.map(({ tunnel, health }) => (
                    <li key={tunnel.id} className="flex items-center gap-2 text-text">
                      <span aria-hidden="true" className={`h-2 w-2 shrink-0 rounded-full ${!on ? "bg-slate" : health === "ok" ? "bg-accent" : health === "bad" ? "bg-coral" : "bg-amber"}`} />
                      <span className="min-w-0 truncate">{tunnel.name}</span>
                      <span className="shrink-0 text-muted">{t(on ? `health.${health}` : "health.off")}</span>
                    </li>
                  ))}
                </ul>
                <p className="max-h-28 overflow-y-auto break-words font-mono text-[11px] leading-relaxed text-muted">{configured.join(", ")}</p>
              </div>
            )}
            {on && checking && <div className="mt-3"><AddressCheck vpns={vpns} badServers={bad.map((b) => b.tunnel.id)} /></div>}
          </div>
        </section>
      )}

      {vpns.length > 0 && <VpnList vpns={vpns} vpnStatuses={vpnStatuses} onDisconnectVpn={onDisconnectVpn} onError={(text) => onMessage(text, true)} />}

      {tunnels.length === 0 && (
        <div className="flex flex-wrap items-center gap-3 rounded-lg border border-dashed border-border p-3.5">
          <p className="min-w-0 flex-1 basis-60 text-xs text-muted">{t("empty.title")}. {t("empty.body")}</p>
          <button onClick={() => void chooseFile()} className={small}>{t("empty.import")}</button>
        </div>
      )}

      <p className="mt-auto flex flex-wrap gap-x-4 gap-y-1 px-1 text-xs text-muted">
        {tunnels.length > 0 && <button onClick={() => void chooseFile()} className="hover:text-text hover:underline">{t("newFile")}</button>}
        <button onClick={onNewVpn} className="hover:text-text hover:underline">{t("empty.vpn")}</button>
      </p>
      {dialog}
    </div>
  );
}
