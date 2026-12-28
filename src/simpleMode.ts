import i18n from "./i18n";
import type { RouterConfig, RouterRule, StatusEvent, Tunnel, VpnConnection } from "./types";

/**
 * What went wrong with a tunnel, in terms Simple mode can say to someone who
 * did not set it up: the fix is either theirs (network/VPN) or the administrator's.
 */
export type SimpleProblem = "auth" | "unreachable" | "hostKey" | "other";

/** Error texts come from `ssh/mod.rs` and russh/std IO; see `is_fatal`. */
export function classifyError(message: string): SimpleProblem {
  const text = message.toLowerCase();
  if (text.includes("unknown server key") || text.includes("wrong server signature")) return "hostKey";
  if (
    text.includes("authentication failed") ||
    text.includes("no password stored") ||
    text.includes("failed to load private key") ||
    text.includes("ssh-agent")
  ) {
    return "auth";
  }
  if (
    /timed out|refused|unreachable|no route|failed to lookup|dns|name or service not known|network is down|failed to connect|connection reset|os error/.test(
      text,
    )
  ) {
    return "unreachable";
  }
  return "other";
}

/**
 * The tunnels Simple mode lists: the ones the router sends traffic through,
 * plus the hops they jump through. The switch connects the same ones
 * (`access::routed_tunnels`): any other would be waited for without end.
 */
export function routedTunnels(tunnels: Tunnel[], rules: RouterRule[], config: RouterConfig | null): Tunnel[] {
  const targets = new Set<string>();
  for (const rule of rules) {
    if (rule.enabled && rule.action === "tunnel" && rule.targetTunnelId) targets.add(rule.targetTunnelId);
  }
  if (config?.defaultAction === "tunnel" && config.defaultTunnelId) targets.add(config.defaultTunnelId);

  const byId = new Map(tunnels.map((tun) => [tun.id, tun]));
  const shown = new Set<string>();
  for (const id of targets) {
    let current = byId.get(id);
    // Bounded by the list length, so a jump cycle in bad data can't spin.
    for (let hops = 0; current && hops <= tunnels.length && !shown.has(current.id); hops++) {
      shown.add(current.id);
      current = current.jumpTunnelId ? byId.get(current.jumpTunnelId) : undefined;
    }
  }
  return tunnels.filter((tun) => shown.has(tun.id));
}

/**
 * With no tunnel for the switch to connect, it stands for the VPNs: those that
 * networks lead to, or all of them where none is listed (`access::stands_for`).
 */
export function switchVpns(vpns: VpnConnection[], rules: RouterRule[], config: RouterConfig | null): VpnConnection[] {
  if (config?.defaultAction === "tunnel" && config.defaultTunnelId) return [];
  if (rules.some((r) => r.enabled && r.action === "tunnel" && r.targetTunnelId)) return [];
  const ready = vpns.filter((v) => v.ready);
  const led = ready.filter((v) => rules.some((r) => r.enabled && r.action === "vpn" && r.targetVpnId === v.id));
  return led.length > 0 ? led : ready;
}

/** A VPN that is switched on. One that ended by itself is not on its way up. */
export function vpnHealth(status: StatusEvent["status"] | undefined): Health {
  return status === "connected" ? "ok" : status === "error" || status === "disconnected" ? "bad" : "waiting";
}

/**
 * An SSH error in plain words, in the UI language, for the kinds the user can
 * act on (sign-in, unreachable); null otherwise. Callers keep the raw text
 * next to it for diagnosis. Used on the tunnel row and in the message bar.
 */
export function plainSshError(message: string): string | null {
  const kind = classifyError(message);
  return kind === "auth" || kind === "unreachable" ? i18n.t(`tunnelList:errorKind.${kind}`) : null;
}

/** One server behind the switch, as far as the person is concerned. */
export type Health = "ok" | "waiting" | "bad";

/**
 * A server that cannot be reached is tried again for as long as the switch is on,
 * under the status "reconnecting: attempt 7: …". The first retry may be a blip;
 * from the second on it is a problem, whatever the status says.
 */
export function serverHealth(runtime: Pick<StatusEvent, "status" | "message"> | undefined, keyChanged: boolean): Health {
  if (runtime?.status === "connected") return "ok";
  if (keyChanged || runtime?.status === "error") return "bad";
  const attempt = runtime?.status === "reconnecting" ? Number(/^attempt (\d+):/.exec(runtime.message ?? "")?.[1] ?? 0) : 0;
  return attempt >= 2 ? "bad" : "waiting";
}

export type SimpleState = "off" | "connecting" | "ready" | "partly" | "down";

/**
 * The one state the window shows. The switch says what was asked for; this says
 * what came of it, so nothing looks fine while no site opens.
 */
export function simpleState(on: boolean, reachesPrograms: boolean, servers: Health[]): SimpleState {
  if (!on) return "off";
  // Rules that lead to servers no longer there leave none.
  if (!reachesPrograms || servers.length === 0) return "down";
  const bad = servers.filter((h) => h === "bad").length;
  if (bad > 0) return bad === servers.length ? "down" : "partly";
  // Not "ready" on the first one: the person tries a site right away.
  return servers.includes("waiting") ? "connecting" : "ready";
}

/** The addresses the switches open right now, as people write them, names first. */
export function openNetworks(rules: RouterRule[], tunnelsOn: boolean, vpns: VpnConnection[]): string[] {
  const active = rules.filter(
    (r) =>
      r.enabled &&
      (r.kind === "ipCidr" || r.kind === "hostWildcard") &&
      (r.action === "tunnel" ? tunnelsOn : r.action === "vpn" && vpns.some((v) => v.id === r.targetVpnId && v.manualOn)),
  );
  // "*.corp.example" and "corp.example" are one thing to a reader.
  active.sort((a, b) => Number(a.kind === "ipCidr") - Number(b.kind === "ipCidr"));
  return [...new Set(active.map((r) => r.pattern.trim().replace(/^\*\./, "")))];
}

interface ReportInput {
  version: string;
  state: SimpleState;
  servers: { tunnel: Tunnel; health: Health; message: string | null }[];
  vpns?: { name: string; health: Health; message: string | null }[];
  router: string | null;
  card: string | null;
  open: string[];
}

/** For the administrator: plain English whatever the window's language, no secrets. */
export function adminReport({ version, state, servers, vpns = [], router, card, open }: ReportInput): string {
  return [
    `protunel ${version}, Simple mode: ${state}, ${new Date().toISOString()}`,
    ...servers.map(({ tunnel, health, message }) => `- ${tunnel.name} (${tunnel.username}@${tunnel.host}:${tunnel.port}): ${health}${message ? `, ${message}` : ""}`),
    ...vpns.map(({ name, health, message }) => `- VPN ${name}: ${health}${message ? `, ${message}` : ""}`),
    router && `Local port or Windows proxy: ${router}`,
    card && `Network card: ${card}`,
    `Opens: ${open.join(", ") || "nothing"}`,
  ]
    .filter(Boolean)
    .join("\n");
}
