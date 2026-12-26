import type { AddressCheck as Result, VpnConnection } from "../../types";

/** What a check found, as a locale key and whether it is good news. */
export function verdict(r: Result, vpns: Pick<VpnConnection, "id" | "manualOn">[], badServers: string[]): { key: string; good: boolean } {
  if (r.action === "block") return { key: "blocked", good: false };
  if (r.connection) {
    if (r.reached) return { key: "opens", good: true };
    if (vpns.some((v) => v.id === r.connectionId && !v.manualOn)) return { key: "vpnOff", good: false };
    if (r.connectionId && badServers.includes(r.connectionId)) return { key: "serverDown", good: false };
    return { key: "silent", good: false };
  }
  return { key: r.reached ? "outside" : "unknown", good: r.reached };
}
