import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getRouterConfig, listRouterDecisions, listVpns, setNetworks, updateRouterConfig } from "../../api";
import { formatTimestamp } from "../../format";
import { useTun } from "../../hooks/useTun";
import { isWindows } from "../../platform";
import type { RouterConfig, RoutingDecision, Tunnel, VpnConnection } from "../../types";
import { CopyLine } from "../CopyLine";
import { LinuxProxyHelp } from "../LinuxProxyHelp";
import { NetworksField, useNetworksDraft } from "../NetworksField";
import { primaryButton } from "../config/parts";
import { Group, Row, Switch } from "./parts";

const DIRECT = { kind: "direct" } as const;

/** What is left of routing outside the connections themselves. */
export function NetworkPage({ tunnels, onError }: { tunnels: Tunnel[]; onError: (text: string | null) => void }) {
  const { t } = useTranslation("networks");
  const { t: tc } = useTranslation("common");
  const [config, setConfig] = useState<RouterConfig | null>(null);
  const [vpns, setVpns] = useState<VpnConnection[]>([]);
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const direct = useNetworksDraft(DIRECT);
  const { tun } = useTun(!isWindows);

  useEffect(() => {
    getRouterConfig().then(setConfig).catch((e) => onError(String(e)));
    listVpns().then(setVpns).catch(() => {});
  }, [onError]);

  if (!config || (!isWindows && !tun)) return null;

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    onError(null);
    try {
      await action();
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };
  const save = (change: Partial<RouterConfig>) =>
    run(async () => {
      try {
        // Read again: the switch may have moved while this page was open.
        setConfig(await updateRouterConfig({ ...(await getRouterConfig()), ...change }));
      } catch (e) {
        // What was saved: a port that is in use stays chosen, for Retry.
        await getRouterConfig().then(setConfig).catch(() => {});
        throw e;
      }
    });
  const saveDirect = () =>
    run(async () => {
      const list = await direct.commit();
      if (!list) return;
      await setNetworks(DIRECT, list);
      direct.setText(list.join("\n"));
      setSaved(true);
      setTimeout(() => setSaved(false), 1500);
    });
  /** The switch brings the VPNs up by itself. */
  const hasSwitch = isWindows || !!tun?.supported;
  const on = hasSwitch && ((isWindows && config.setSystemProxy) || !!config.tun);

  const directGroup = (
    <Group title={t("direct.title")} tour="settings-direct">
      <div className="space-y-2 px-3.5 py-3">
        <NetworksField draft={direct} label={t("direct.label")} hint={t("direct.hint")} disabled={busy} />
        <div className="flex justify-end">
          <button type="button" className={primaryButton} disabled={busy || direct.loading} onClick={() => void saveDirect()}>
            {saved ? t("saved") : tc("save")}
          </button>
        </div>
      </div>
    </Group>
  );

  return (
    <>
      {hasSwitch && directGroup}
      <Group title={t("address.title")}>
        <Row title={t("address.socks")} description={t("address.hint")}>
          <div className="mt-2">
            <CopyLine text={`127.0.0.1:${config.port}`} />
          </div>
        </Row>
        <Row
          title={t("address.port")}
          control={
            <input
              type="number"
              min={1}
              max={65535}
              aria-label={t("address.port")}
              className="w-24 rounded border border-border bg-bg px-2 py-1 text-right font-mono text-sm text-text focus:border-accent focus:outline-none disabled:opacity-50"
              key={config.port}
              defaultValue={config.port}
              disabled={busy}
              onBlur={(e) => {
                const port = Number(e.target.value);
                if (!Number.isInteger(port) || port < 1 || port > 65535) e.target.value = String(config.port);
                else if (port !== config.port) void save({ port });
              }}
            />
          }
        />
        {vpns.length > 0 && !on && (
          <Row
            title={t("vpnsOnStart.title")}
            description={t("vpnsOnStart.hint")}
            control={
              <Switch
                label={t("vpnsOnStart.title")}
                checked={config.connectVpnsOnStart}
                disabled={busy}
                onChange={(connectVpnsOnStart) => void save({ connectVpnsOnStart })}
              />
            }
          />
        )}
      </Group>
      {!isWindows && <LinuxProxyHelp port={config.port} needed={!hasSwitch} />}
      {/* Without a switch "Set up programs" leads here: the address comes first. */}
      {!hasSwitch && directGroup}

      <RecentConnections tunnels={tunnels} vpns={vpns} />
    </>
  );
}

const PAGE = 25;

/** "Why did that not go through the tunnel?" Newest first. */
function RecentConnections({ tunnels, vpns }: { tunnels: Tunnel[]; vpns: VpnConnection[] }) {
  const { t } = useTranslation("networks");
  const [decisions, setDecisions] = useState<RoutingDecision[]>([]);
  // On its own, so the poll does not collapse the list while it is read.
  const [visible, setVisible] = useState(PAGE);

  // Grows once per connection, too often for an event: polled while shown.
  useEffect(() => {
    const load = () => listRouterDecisions().then(setDecisions).catch(() => {});
    void load();
    const timer = setInterval(load, 2000);
    return () => clearInterval(timer);
  }, []);

  const names = new Map([...tunnels, ...vpns].map((c) => [c.id, c.name]));
  const via = (d: RoutingDecision) => {
    const id = d.action === "tunnel" ? d.targetTunnelId : d.action === "vpn" ? d.targetVpnId : null;
    if (d.action === "tunnel" || d.action === "vpn") return (id && names.get(id)) || t("deleted");
    return t(`action.${d.action}`);
  };

  return (
    <Group title={t("recent.title")} tour="settings-recent">
      {decisions.length === 0 ? (
        <p className="px-3.5 py-3 text-[11px] text-muted">{t("recent.empty")}</p>
      ) : (
        <ul className="max-h-64 divide-y divide-border overflow-y-auto">
          {decisions.slice(0, visible).map((d, i) => (
            <li key={`${d.at}-${d.host}-${i}`} className="flex flex-wrap items-baseline gap-x-2 px-3.5 py-1.5 text-[11px]">
              <span className="w-20 shrink-0 whitespace-nowrap font-mono text-muted">{formatTimestamp(d.at, "time")}</span>
              <span className="min-w-0 flex-1 break-all font-mono text-text">
                {d.host}:{d.port}
              </span>
              <span className={d.outcome === "ok" ? "text-muted" : "basis-full pl-[5.5rem] break-words text-coral"}>
                {via(d)}
                {d.outcome !== "ok" && ` · ${d.outcome}`}
              </span>
            </li>
          ))}
          {visible < decisions.length && (
            <li className="px-3.5 py-1.5">
              <button type="button" onClick={() => setVisible((v) => v + PAGE)} className="text-[11px] font-medium text-accent hover:underline">
                {t("recent.more")}
              </button>
            </li>
          )}
        </ul>
      )}
    </Group>
  );
}
