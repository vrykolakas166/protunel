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
import { adminReport, classifyError, openNetworks, routedTunnels, serverHealth, simpleState, switchVpns, vpnHealth, type SimpleState } from "../simpleMode";
import { vpnErrorMessage } from "../vpnError";
import type { HostKeyMismatch, ImportPreview, RouterConfig, RouterRule, Tunnel, VpnConnection, VpnStatusEvent } from "../types";
import { CopyLine } from "./CopyLine";
import { AddressCheck } from "./simple/AddressCheck";
import { SetupFile } from "./simple/SetupFile";
import { StateIcon } from "./simple/StateIcon";
import { TunnelToolbar } from "./TunnelToolbar";
import { VpnSection } from "./VpnSection";

interface Props {
  tunnels: Tunnel[];
  statuses: Record<string, TunnelRuntimeState>;
  router: RouterRuntimeState;
  hostKeyMismatches: Record<string, HostKeyMismatch>;
  vpns: VpnConnection[];
  vpnStatuses: Record<string, VpnStatusEvent>;
  /** What each connection leads to, as people wrote it. */
  networks: Record<string, string[]>;
  onMessage: (text: string, isError: boolean) => void;
  onNewVpn: () => void;
  onDisconnectVpn: (vpn: VpnConnection) => void;
}

const FRAME: Record<SimpleState, string> = {
  off: "border-border bg-surface",
  connecting: "border-border bg-surface",
  ready: "border-accent/40 bg-accent/5",
  partly: "border-amber/50 bg-amber/10",
  down: "border-coral/50 bg-coral/10",
};
/** The switch was turned on, so it never looks off; but green would say it works. */
const TRACK: Record<SimpleState, string> = { off: "bg-slate/50", connecting: "bg-accent/60", ready: "bg-accent", partly: "bg-amber", down: "bg-coral" };
const ring = "rounded focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60";
const link = `font-medium text-accent hover:underline ${ring}`;
const quiet = `text-muted hover:text-text hover:underline ${ring}`;
const small = "rounded-lg border border-border bg-surface px-2.5 py-1 text-xs font-medium text-text hover:bg-surface-hover focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60 disabled:opacity-50";

/**
 * Simple mode's window, for people who open internal sites through connections an
 * administrator set up. One big switch answers three things: do the sites open, if not
 * whose turn it is, and how to start. What needs no attention stays one click away.
 * The VPNs below it look and are added as in Full mode.
 */
export function SimpleHome({ tunnels, statuses, router, hostKeyMismatches, vpns, vpnStatuses, networks, onMessage, onNewVpn, onDisconnectVpn }: Props) {
  const { t } = useTranslation("simple");
  const { t: tv } = useTranslation("vpn");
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
    // Shown together: without its rules, a configuration looks like one with no servers.
    void Promise.all([listRouterRules().catch(() => null), getRouterConfig().catch(() => null)]).then(([rules, config]) => {
      if (rules) setRules(rules);
      if (config) setConfig(config);
    });
  }, []);
  useEffect(load, [load, tunnels, router.status]);
  useEffect(() => {
    const listener = listen("router-status", load);
    return () => void listener.then((unlisten) => unlisten());
  }, [load]);

  // No network leads to a tunnel: the switch turns these on and off instead.
  const byVpn = switchVpns(vpns, rules, config);
  const asked = byVpn.length > 0 ? byVpn.some((v) => v.manualOn) : config?.tunnelsAllowed === true;
  const on = router.status === "running" && asked;
  // The switch follows the hand, not the answer; one that could not start stays on.
  const switchedOn = turning ? turning === "on" : on || (router.status === "error" && asked);
  const failedToStart = switchedOn && router.status === "error" && !turning;
  // Domains no administrator approved yet do not go through the card.
  const pending = tun?.pending ?? [];
  const card = tun?.phase === "on" && pending.length === 0;
  // Linux with the helper has only the card; an AppImage has an address to paste.
  const byHand = !isWindows && !tun?.supported;
  const proxyProblem = isWindows && !card ? router.message : null;
  const cardProblem = isWindows || byHand
    ? null
    : tun?.phase === "error"
      ? (tun.message ?? "")
      : pending.length > 0 && !tun?.approving ? `not approved: ${pending.join(", ")}` : null;

  // There the card is the only way in, so nothing opens before it is up.
  const cardWaiting = on && !isWindows && !byHand && !card && cardProblem === null;

  const servers = routedTunnels(tunnels, rules, config).map((tunnel) => {
    const runtime = statuses[tunnel.id];
    const keyChanged = !!hostKeyMismatches[hostKeyId(tunnel)];
    const health = serverHealth(runtime, keyChanged);
    return { tunnel, health, message: runtime?.message ?? null, problem: health !== "bad" ? null : keyChanged ? ("hostKey" as const) : classifyError(runtime?.message ?? "") };
  });
  const vpnServers = byVpn.filter((v) => v.manualOn).map((vpn) => {
    const message = vpnStatuses[vpn.id]?.message ?? null;
    return { name: vpn.name, health: vpnHealth(vpnStatuses[vpn.id]?.status), message };
  });
  const healths = [...servers, ...vpnServers].map((s) => s.health);
  // A VPN's row says itself what is wrong with it.
  const badVpns = on && !turning ? vpnServers.filter((v) => v.health === "bad") : [];
  const bad = on && !turning ? servers.filter((s) => s.problem) : [];
  const state: SimpleState = failedToStart
    ? "down"
    : turning
      ? turning === "on" ? "connecting" : "off"
      : simpleState(on, !proxyProblem && cardProblem === null, [...healths, ...(cardWaiting ? ["waiting" as const] : [])]);
  const computerProblem = failedToStart || (on && !turning && (!!proxyProblem || cardProblem !== null));
  const noServer = on && !turning && healths.length === 0;
  // One line per problem: offline, every server has the same one.
  const problems = new Map<string, string[]>();
  for (const { tunnel, problem } of bad) {
    const text = t(problem === "unreachable" && servers.some((s) => s.health === "ok") ? "problem.unreachableOne" : `problem.${problem}`);
    problems.set(text, [...(problems.get(text) ?? []), tunnel.name]);
  }
  // Asking for another try can only help with these.
  const canRetry = computerProblem || badVpns.length > 0 || bad.some((s) => s.problem !== "hostKey");
  const configured = openNetworks(rules, true, byVpn.map((v) => ({ ...v, manualOn: true })));
  // Nothing to turn on yet: every VPN still waits for the person's details.
  const notReady = vpns.length > 0 && byVpn.length === 0 && servers.length === 0 && configured.length === 0 && !switchedOn;

  const line = notReady ? tv("needsDetails") : failedToStart
      ? t("line.notStarted")
      : computerProblem
        ? t("line.notReachable")
        : noServer
        ? t("line.noServer")
        : state === "partly"
          ? t("line.partly", { bad: bad.length + badVpns.length, count: healths.length })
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
      const whole = computerProblem || badVpns.length > 0;
      if (whole) await turn(true);
      const again = (whole ? [] : bad).filter((s) => s.problem !== "hostKey").map(({ tunnel }) => disconnectTunnel(tunnel.id).then(() => connectTunnel(tunnel.id)));
      const refused = (await Promise.allSettled(again)).find((r) => r.status === "rejected");
      if (refused) throw refused.reason;
    } catch (err) {
      onMessage(String(err), true);
    }
    await seen;
    setRetrying(false);
  };
  const copyForAdmin = async () => {
    const version = await getVersion().catch(() => "?");
    await writeText(adminReport({ version, state, servers, vpns: vpnServers.map((v) => ({ ...v, message: vpnErrorMessage(v.message, tv) ?? v.message })), router: router.message, card: tun?.message ?? (pending.length > 0 ? `not approved: ${pending.join(", ")}` : null), open: openNetworks(rules, on, vpns) }));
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
        // Off first: a server the new file changed may still be connected the old way.
        if (result.tunnelsAdded + result.tunnelsUpdated > 0) void (async () => {
          if (on) await turn(false);
          await turn(true);
        })();
      }}
    />
  );

  // Not "off" for a moment while the saved state is still being read.
  if (!config || (!isWindows && !tun)) return <div className="flex-1" />;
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
        <button onClick={onNewVpn} className={`mt-2 text-xs ${quiet}`}>{t("empty.vpn")}</button>
        </div>
        {dialog}
      </div>
    );
  }

  const vpnCount = (wanted: string[]) => vpns.filter((v) => v.manualOn && wanted.includes(vpnStatuses[v.id]?.status ?? "")).length;

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
      <div className="px-4 pt-4">
        <section data-tour="access" aria-label={t("title")} className={`rounded-xl border transition-colors motion-reduce:transition-none ${FRAME[state]}`}>
          <div className="flex items-center gap-4 p-4">
            <StateIcon state={state} />
            <div className="min-w-0 flex-1" role="status">
              <h2 className="font-display text-lg font-semibold leading-tight text-text">{turning === "off" ? t("turningOff") : t(`state.${state}`)}</h2>
              {turning !== "off" && <p className="mt-0.5 text-sm text-muted">{line}</p>}
            </div>
            <button
              role="switch"
              aria-checked={switchedOn}
              aria-label={t("title")}
              onClick={() => void turn(!switchedOn)}
              disabled={turning !== null || retrying || notReady}
              className={`relative h-8 w-14 shrink-0 rounded-full transition-colors focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:ring-offset-2 focus-visible:ring-offset-bg disabled:opacity-60 ${TRACK[switchedOn ? state : "off"]}`}
            >
              <span className={`absolute left-1 top-1 h-6 w-6 rounded-full bg-surface shadow transition-transform motion-reduce:transition-none ${switchedOn ? "translate-x-6" : ""}`} />
            </button>
          </div>

          {(bad.length > 0 || badVpns.length > 0 || computerProblem || noServer) && (
            <div role="status" className="space-y-2.5 border-t border-border px-4 py-3">
              {[...problems].map(([text, names]) => (
                <p key={text} className="text-sm text-text">
                  <span className="font-semibold">{names.join(", ")}:</span> {text}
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
              <button aria-expanded={details} onClick={() => setDetails(!details)} className={quiet}>
                {t("details", {
                  servers: byVpn.length > 0 ? t("setup.vpns", { count: byVpn.length }) : t("setup.servers", { count: servers.length }),
                  addresses: t("addresses", { count: configured.length }),
                })}{" "}
                <span aria-hidden="true">{details ? "▴" : "▾"}</span>
              </button>
              {on && !turning && !computerProblem && !noServer && (checking || state !== "connecting") && (
                <button aria-expanded={checking} onClick={() => setChecking(!checking)} className={link}>{t(checking ? "check.hide" : "check.ask")}</button>
              )}
            </div>
            {details && (
              <div className="mt-2 grid gap-3 min-[520px]:grid-cols-2">
                {servers.length > 0 && <ul className="max-h-28 space-y-1 overflow-y-auto">
                  {servers.map(({ tunnel, health }) => (
                    <li key={tunnel.id} className="flex items-center gap-2 text-text">
                      <span aria-hidden="true" className={`h-2 w-2 shrink-0 rounded-full ${!on ? "bg-slate" : health === "ok" ? "bg-accent" : health === "bad" ? "bg-coral" : "bg-amber"}`} />
                      <span className="min-w-0 truncate">{tunnel.name}</span>
                      <span className="shrink-0 text-muted">{t(on ? `health.${health}` : "health.off")}</span>
                    </li>
                  ))}
                </ul>}
                <ul className="flex max-h-28 flex-wrap content-start gap-1 overflow-y-auto">
                  {configured.map((address) => (
                    <li key={address} className="break-all rounded bg-slate/10 px-1.5 py-0.5 font-mono text-[11px] text-muted">{address}</li>
                  ))}
                </ul>
              </div>
            )}
            {on && !turning && !computerProblem && !noServer && checking && <div className="mt-3"><AddressCheck vpns={vpns} badServers={bad.map((b) => b.tunnel.id)} /></div>}
          </div>
        </section>
      </div>

      <TunnelToolbar total={vpns.length} connected={vpnCount(["connected"])} connecting={vpnCount(["connecting", "reconnecting"])} onAddVpn={onNewVpn} />
      <div className="pt-2">
        <VpnSection simple vpns={vpns} statuses={vpnStatuses} networks={networks} onDisconnect={onDisconnectVpn} onError={(text) => onMessage(text, true)} />
      </div>

      {tunnels.length === 0 && (
        <div className="m-4 flex flex-wrap items-center gap-3 rounded-lg border border-dashed border-border p-3.5">
          <p className="min-w-0 flex-1 basis-60 text-xs text-muted">{t("empty.title")}. {t("empty.body")}</p>
          <button onClick={() => void chooseFile()} className={small}>{t("empty.import")}</button>
        </div>
      )}
      {dialog}
    </div>
  );
}
