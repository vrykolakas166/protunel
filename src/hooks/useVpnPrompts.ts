import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { listVpnPrompts } from "../api";
import type { VpnPrompt } from "../types";

/**
 * Questions VPN plugins are asking (passwords, one-time codes), one per VPN.
 * Seeded from `list_vpn_prompts` so a reloaded window still shows them.
 */
export function useVpnPrompts() {
  const [prompts, setPrompts] = useState<VpnPrompt[]>([]);

  useEffect(() => {
    listVpnPrompts()
      .then((all) => setPrompts((prev) => [...prev, ...all.filter((p) => !prev.some((q) => q.vpnId === p.vpnId))]))
      .catch(() => {});
    const unOpen = listen<VpnPrompt>("vpn-prompt", (e) =>
      setPrompts((prev) => [...prev.filter((p) => p.vpnId !== e.payload.vpnId), e.payload]),
    );
    const unClose = listen<{ vpnId: string }>("vpn-prompt-closed", (e) =>
      setPrompts((prev) => prev.filter((p) => p.vpnId !== e.payload.vpnId)),
    );
    return () => {
      void unOpen.then((f) => f());
      void unClose.then((f) => f());
    };
  }, []);

  const dismiss = (vpnId: string) => setPrompts((prev) => prev.filter((p) => p.vpnId !== vpnId));
  return { prompts, dismiss };
}
