import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { listVpnStatuses, listVpns } from "../api";
import type { VpnConnection, VpnStatusEvent } from "../types";

/**
 * VPN connections and their live status. The backend owns both; this mirrors
 * them, seeded from `list_vpn_statuses` so a reloaded webview sees where each
 * VPN stands.
 */
export function useVpns() {
  const [vpns, setVpns] = useState<VpnConnection[]>([]);
  const [statuses, setStatuses] = useState<Record<string, VpnStatusEvent>>({});

  const refresh = useCallback(async () => {
    try {
      setVpns(await listVpns());
    } catch {
      // The list stays as it was; the next change event retries.
    }
  }, []);

  useEffect(() => {
    void refresh();
    listVpnStatuses()
      .then((all) =>
        // Live events that arrived first win over the snapshot.
        setStatuses((prev) => ({ ...Object.fromEntries(all.map((s) => [s.vpnId, s])), ...prev })),
      )
      .catch(() => {});
    const unStatus = listen<VpnStatusEvent>("vpn-status", (e) =>
      setStatuses((prev) => ({ ...prev, [e.payload.vpnId]: e.payload })),
    );
    const unChanged = listen("vpns-changed", () => void refresh());
    return () => {
      void unStatus.then((f) => f());
      void unChanged.then((f) => f());
    };
  }, [refresh]);

  return { vpns, statuses, refresh };
}
