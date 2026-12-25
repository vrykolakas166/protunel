import { useTranslation } from "react-i18next";
import { dismissConversion } from "../api";
import type { NetworkConversion, NetworkRoute, OldOutcome, Tunnel, VpnConnection } from "../types";
import { Modal } from "./Modal";
import { primaryButton } from "./config/parts";

interface Props {
  report: NetworkConversion;
  tunnels: Tunnel[];
  vpns: VpnConnection[];
  onError: (text: string) => void;
}

/** Shown once after rules became networks: what moved, and what no longer works. */
export function ConversionDialog({ report, tunnels, vpns, onError }: Props) {
  const { t } = useTranslation("networks");
  const names = new Map([...tunnels, ...vpns].map((c) => [c.id, c.name]));
  const routeName = (route: NetworkRoute) =>
    route.kind === "direct" ? t("action.direct") : (names.get(route.id) ?? t("deleted"));
  const outcome = (o: OldOutcome) => (o === "block" ? t("action.block") : routeName(o.route));
  const ruleTarget = (rule: NetworkConversion["dropped"][number]["rule"]) => {
    const id = rule.targetTunnelId ?? rule.targetVpnId;
    return id ? (names.get(id) ?? t("deleted")) : rule.action === "block" || rule.action === "direct" ? t(`action.${rule.action}`) : t("deleted");
  };
  const close = () => void dismissConversion().catch((e) => onError(String(e)));
  const lost = report.dropped.length + report.bypassDropped.length + (report.defaultDropped ? 1 : 0);

  return (
    <Modal title={t("conversion.title")} size="lg" onClose={close} dismissible={false}>
      <div className="space-y-4 text-sm text-text">
        <p>
          {t("conversion.moved", { count: report.entries.length })} {t("conversion.where")}
        </p>

        {lost > 0 && (
          <Section title={t("conversion.lostTitle", { count: lost })} hint={t("conversion.lostHint")}>
            {report.dropped.map(({ rule, reason }) => (
              <li key={rule.id} className="px-3 py-2">
                <p className="break-all font-mono text-xs">
                  {rule.pattern || "*"}
                  {rule.port ? `:${rule.port}` : ""} <span className="font-sans text-muted">· {ruleTarget(rule)}</span>
                </p>
                <p className="text-[11px] text-muted">{t(`conversion.reason.${reason}`)}</p>
              </li>
            ))}
            {report.defaultDropped && (
              <li className="px-3 py-2">
                <p className="text-xs">{t("conversion.default", { action: outcome(report.defaultDropped) })}</p>
                <p className="text-[11px] text-muted">{t("conversion.defaultHint")}</p>
              </li>
            )}
            {report.bypassDropped.map((pattern) => (
              <li key={pattern} className="px-3 py-2">
                <p className="break-all font-mono text-xs">{pattern}</p>
                <p className="text-[11px] text-muted">{t("conversion.reason.bypass")}</p>
              </li>
            ))}
          </Section>
        )}

        {report.changes.length > 0 && (
          <Section title={t("conversion.changesTitle")} hint={t("conversion.changesHint")}>
            {report.changes.map((c) => (
              <li key={c.host} className="px-3 py-2">
                <p className="break-all font-mono text-xs">{c.host}</p>
                <p className="text-[11px] text-muted">
                  {t("conversion.change", { before: outcome(c.before), after: routeName(c.after) })}
                </p>
              </li>
            ))}
          </Section>
        )}

        {report.needsDomains.length > 0 && (
          <Section title={t("conversion.domainsTitle")} hint={t("conversion.domainsHint")}>
            {report.needsDomains.map((id) => (
              <li key={id} className="px-3 py-2 text-xs">
                {names.get(id) ?? t("deleted")}
              </li>
            ))}
          </Section>
        )}

        <div className="flex justify-end">
          <button type="button" className={primaryButton} onClick={close}>
            {t("conversion.done")}
          </button>
        </div>
      </div>
    </Modal>
  );
}

function Section({ title, hint, children }: { title: string; hint: string; children: React.ReactNode }) {
  return (
    <section className="space-y-1.5">
      <h3 className="text-xs font-semibold text-text">{title}</h3>
      <p className="text-[11px] text-muted">{hint}</p>
      <ul className="max-h-52 divide-y divide-border overflow-y-auto rounded-lg border border-border bg-bg/50">{children}</ul>
    </section>
  );
}
