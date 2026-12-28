import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { approveNetworks, getRouterConfig, installTunHelper, retryTun, setNetworkSwitch, updateRouterConfig } from "../api";
import type { RouterRuntimeState } from "../hooks/useRouterEvents";
import { NAMES_MANAGED } from "../networks";
import { useTun } from "../hooks/useTun";
import { isWindows } from "../platform";
import type { NetworkState, RouterConfig, TunSkipped } from "../types";
import { Switch } from "./SettingsPanel";

const primary =
  "shrink-0 rounded-md bg-accent px-3 py-1 text-xs font-semibold text-on-accent hover:bg-accent-hover disabled:opacity-50";
const link = "font-medium text-accent hover:underline disabled:opacity-50";

interface Props {
  networks: NetworkState | null;
  router: RouterRuntimeState;
  onOpenSettings: () => void;
  onError: (text: string) => void;
}

/**
 * Full mode's one switch: internal networks open to programs, or not. How it
 * works underneath (the network card, or the system proxy where the network
 * service is not installed) is the backend's choice; the bar only says what is
 * covered. An AppImage cannot get the rights a card needs, so it has no switch:
 * programs are pointed at the address.
 */
export function AccessBar({ networks, router, onOpenSettings, onError }: Props) {
  const { t } = useTranslation("networks");
  const { tun, reload } = useTun(true);
  const [config, setConfig] = useState<RouterConfig | null>(null);
  const [busy, setBusy] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [open, setOpen] = useState(false);

  const loadConfig = useCallback(() => {
    getRouterConfig().then(setConfig).catch(() => {});
  }, []);
  // The tray, an import and the backend itself change the switch too.
  useEffect(loadConfig, [loadConfig, router.status, router.pacUrl, tun, networks]);
  useEffect(reload, [reload, networks]);

  if (!config || (!isWindows && !tun)) return null;

  const hasSwitch = isWindows || !!tun?.supported;
  // Linux has no system proxy to drive; an older version may have saved it as on.
  const on = hasSwitch && ((isWindows && config.setSystemProxy) || !!config.tun);
  const viaCard = hasSwitch && !!config.tun;
  const entries = networks?.entries.filter((e) => e.route.kind !== "direct") ?? [];
  // The card also covers what a VPN's server reported about itself.
  const covered = viaCard && tun ? [...tun.networks, ...tun.names.map((n) => n.replace(/^\*\./, ""))] : entries.map((e) => e.network);
  const skipped = viaCard && tun ? tun.skipped : [];

  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await action();
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
      loadConfig();
      reload();
    }
  };
  const install = async () => {
    setInstalling(true);
    // False: the person said no to Windows' question.
    await run(async () => {
      if (await installTunHelper()) await setNetworkSwitch(true);
    });
    setInstalling(false);
  };

  const why = (s: TunSkipped) =>
    s.reason === "attached" ? t("skipped.attached", { card: s.card }) : t(`skipped.${s.reason}`);

  const routerFailed = router.status === "error";
  const cardFailed = on && viaCard && tun?.phase === "error" && !routerFailed;
  const needsService = cardFailed && (tun?.problem === "helperMissing" || tun?.problem === "helperOutdated");
  const warning = !routerFailed && !cardFailed && on ? (viaCard ? tun?.message : router.message) : null;

  const pending = on && viaCard && !routerFailed && !cardFailed ? (tun?.pending ?? []) : [];
  const approve = () =>
    run(() =>
      approveNetworks().catch((e) => {
        throw e === "refused" ? t("problem.refused") : e;
      }),
    );

  const failed = on && (routerFailed || cardFailed);
  const state = !hasSwitch
    ? t("access.linux", { address: `127.0.0.1:${router.port ?? config.port}` })
    : !on
      ? t("access.off")
      : failed
        ? t("access.stopped")
        : !viaCard
          ? t("access.onProxy")
          : tun?.phase === "starting"
            ? t(isWindows ? "access.starting" : "access.startingLinux")
            : t("access.onCard");

  return (
    <section data-tour="access" aria-label={t("access.title")} className="border-b border-border bg-surface px-4 py-2.5">
      <div className="flex items-center gap-3">
        <span
          aria-hidden="true"
          className={`h-2 w-2 shrink-0 rounded-full ${
            routerFailed || cardFailed ? "bg-coral" : on || !hasSwitch ? "bg-accent" : "bg-slate"
          }`}
        />
        <div className="min-w-0 flex-1">
          <h2 className="font-display text-sm font-semibold text-text">{t("access.title")}</h2>
          <p className="text-[11px] text-muted">
            {entries.length === 0 && covered.length === 0 && pending.length === 0 ? (
              t("access.none")
            ) : (
              <>
                {state}{" "}
                <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className={link}>
                  {t("access.count", { count: covered.length })}
                </button>
              </>
            )}
          </p>
        </div>
        {hasSwitch ? (
          <Switch
            label={t("access.title")}
            checked={on}
            disabled={busy}
            onChange={(next) => void run(() => setNetworkSwitch(next))}
          />
        ) : (
          <button type="button" onClick={onOpenSettings} className={`shrink-0 text-xs ${link}`}>
            {t("access.setUp")}
          </button>
        )}
      </div>

      {open && covered.length > 0 && (
        <div className="mt-2 space-y-1.5 rounded-md border border-border bg-bg/60 p-2.5 text-[11px] text-muted">
          <p className="max-h-24 overflow-y-auto break-words font-mono text-text">{covered.join(", ")}</p>
          {skipped.map((s) => (
            <p key={s.network} className="text-amber">
              <span className="font-mono">{s.network}</span> {why(s)}
            </p>
          ))}
          {viaCard && <p>{t("access.limits")}</p>}
        </div>
      )}

      {/* Only browsers and the like so far: the service opens it to everything. */}
      {isWindows && on && !viaCard && !routerFailed && (
        <div className="mt-2 flex flex-wrap items-center gap-2 rounded-md border border-accent/35 bg-accent/8 p-2.5">
          <p className="min-w-0 flex-1 basis-60 text-xs text-text">{t("access.openAllHint")}</p>
          <button type="button" onClick={() => void install()} disabled={busy} className={primary}>
            {t(installing ? "access.installing" : "access.openAll")}
          </button>
        </div>
      )}

      {pending.length > 0 && (
        <div role="status" className="mt-2 flex flex-wrap items-center gap-2 rounded-md border border-amber/40 bg-amber/10 p-2.5">
          <div className="min-w-0 flex-1 basis-60 text-xs text-text">
            <p>{t("access.pending", { count: pending.length })}</p>
            <p className="mt-1 max-h-24 overflow-y-auto break-words font-mono text-[11px]">{pending.map((n) => n.replace(/^\*\./, "")).join(", ")}</p>
          </div>
          <button type="button" onClick={() => void approve()} disabled={busy || tun?.approving} className={primary}>
            {t(tun?.approving ? "access.approving" : "access.approve")}
          </button>
        </div>
      )}

      {routerFailed && (
        <Problem text={t("problem.routerDown", { message: router.message ?? "" })}>
          <button type="button" onClick={onOpenSettings} className={`text-xs ${link}`}>
            {t("access.changePort")}
          </button>
          <button type="button" disabled={busy} onClick={() => void run(() => updateRouterConfig(config))} className={primary}>
            {t("retry")}
          </button>
        </Problem>
      )}
      {cardFailed && (
        <Problem text={t(`problem.${tun?.problem ?? "other"}`, { message: tun?.message ?? "" })}>
          <button
            type="button"
            disabled={busy}
            onClick={() => void (needsService ? install() : run(retryTun))}
            className={primary}
          >
            {t(installing ? "access.installing" : needsService ? "access.install" : tun?.problem === "needsPermission" ? "access.allow" : "retry")}
          </button>
        </Problem>
      )}
      {warning && (
        <p className="mt-2 break-words text-xs text-amber">
          {!viaCard ? warning : warning.includes(NAMES_MANAGED) ? t("access.namesManaged") : t("access.namesFailed", { message: warning })}
        </p>
      )}
      {networks?.error && (
        <p role="alert" className="mt-2 break-words text-xs text-coral">
          {t("conversion.failed", { message: networks.error })}
        </p>
      )}
    </section>
  );
}

function Problem({ text, children }: { text: string; children: React.ReactNode }) {
  return (
    <div role="alert" className="mt-2 flex flex-wrap items-center gap-2 text-xs text-coral">
      <p className="min-w-0 flex-1 basis-60 break-words">{text}</p>
      {children}
    </div>
  );
}
