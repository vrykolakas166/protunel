import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { installTunHelper, retryTun } from "../api";
import { useTun } from "../hooks/useTun";
import type { RouterRule, TunSkipped } from "../types";
import { Switch } from "./SettingsPanel";

const primary =
  "rounded-md bg-accent px-3 py-1 text-xs font-semibold text-on-accent hover:bg-accent-hover disabled:opacity-50";
const quiet = "rounded-md px-3 py-1 text-xs font-medium text-muted hover:bg-surface-hover hover:text-text disabled:opacity-50";

interface Props {
  checked: boolean;
  busy: boolean;
  /** Only to look again when they change: the networks come from them. */
  rules: RouterRule[];
  onChange: (on: boolean) => Promise<void>;
}

/** The All apps switch (Windows): what it covers, and what it needs to work. */
export function AllAppsRow({ checked, busy, rules, onChange }: Props) {
  const { t } = useTranslation("routerPanel");
  const { t: tc } = useTranslation("common");
  const { tun, reload } = useTun(true);
  const [asking, setAsking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState(false);

  useEffect(reload, [reload, rules]);

  if (!tun?.supported) return null;

  const install = async () => {
    setInstalling(true);
    setError(null);
    try {
      // False: the person said no to Windows' question.
      if (await installTunHelper()) {
        setAsking(false);
        if (!checked) await onChange(true);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setInstalling(false);
    }
  };

  const toggle = (on: boolean) => {
    setError(null);
    if (on && !tun.helperInstalled) setAsking(true);
    else {
      setAsking(false);
      void onChange(on);
    }
  };

  const covered = [...tun.networks, ...tun.names];
  const failed = checked && tun.phase === "error";
  const helperProblem = failed && (tun.problem === "helperMissing" || tun.problem === "helperOutdated");
  const skipped = (s: TunSkipped) =>
    s.reason === "attached" ? t("allApps.skipped.attached", { card: s.card }) : t(`allApps.skipped.${s.reason}`);

  return (
    <div data-tour="router-all-apps" className="relative border-t border-border px-3.5 py-2.5">
      <div className="flex items-center gap-3">
        <div className="min-w-0 flex-1">
          <p className="text-sm text-text">
            {t("allApps.title")}
            {checked && tun.phase === "starting" && <span className="ml-2 text-[11px] text-muted">{t("allApps.starting")}</span>}
          </p>
          <p className="text-[11px] text-muted">
            {t("allApps.hint")}{" "}
            <button
              type="button"
              aria-expanded={open}
              onClick={() => setOpen(!open)}
              className="font-medium text-accent hover:underline"
            >
              {t("allApps.networks", { count: covered.length })}
            </button>
          </p>
        </div>
        <Switch label={t("allApps.title")} checked={checked} disabled={busy || installing} onChange={toggle} />
      </div>

      {open && (
        <div className="mt-2 space-y-1.5 rounded-md border border-border bg-bg/60 p-2.5 text-[11px] text-muted">
          {covered.length === 0 ? (
            <p>{t("allApps.none")}</p>
          ) : (
            <p className="break-words font-mono text-text">{covered.join("  ")}</p>
          )}
          {tun.skipped.map((s) => (
            <p key={s.network} className="text-amber">
              <span className="font-mono">{s.network}</span> {skipped(s)}
            </p>
          ))}
          <p>{t("allApps.limits")}</p>
        </div>
      )}

      {checked && tun.phase === "on" && tun.message && (
        <p className="mt-2 text-xs text-amber">{t("allApps.namesFailed", { message: tun.message })}</p>
      )}

      {asking && !tun.helperInstalled && (
        <div className="mt-2 flex flex-wrap items-center gap-2 rounded-md border border-accent/35 bg-accent/8 p-2.5">
          <p className="min-w-0 flex-1 basis-60 text-xs text-text">{t("allApps.ask")}</p>
          <button type="button" onClick={() => setAsking(false)} disabled={installing} className={quiet}>
            {tc("cancel")}
          </button>
          <button type="button" onClick={install} disabled={installing} className={primary}>
            {t(installing ? "allApps.installing" : "allApps.install")}
          </button>
        </div>
      )}

      {failed && !asking && (
        <div className="mt-2 flex flex-wrap items-center gap-2 text-xs text-coral" role="alert">
          <p className="min-w-0 flex-1 basis-60 break-words">
            {t(`allApps.problem.${tun.problem ?? "other"}`, { message: tun.message ?? "" })}
          </p>
          <button type="button" onClick={helperProblem ? install : () => void retryTun()} disabled={installing} className={primary}>
            {t(
              installing
                ? "allApps.installing"
                : tun.problem === "helperMissing"
                  ? "allApps.install"
                  : tun.problem === "helperOutdated"
                    ? "allApps.update"
                    : "retry",
            )}
          </button>
        </div>
      )}
      {error && <p className="mt-2 text-xs text-coral" role="alert">{t("allApps.installFailed", { error })}</p>}
    </div>
  );
}
