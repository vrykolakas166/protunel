import { useEffect, useRef } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { importVpn, listPlugins } from "../api";
import type { VpnImported } from "../types";
import { matchingVpnPlugins } from "../vpnPluginMatch";

/** A single supported profile dropped on the main Full-mode window. */
export function useVpnFileDrop(
  enabled: boolean,
  onImported: (result: VpnImported) => void,
  onChoose: (path: string) => void,
  onError: (message: string) => void,
) {
  const callbacks = useRef({ onImported, onChoose, onError });
  callbacks.current = { onImported, onChoose, onError };

  useEffect(() => {
    if (!enabled) return;
    let active = true;
    let busy = false;
    const listener = getCurrentWebview().onDragDropEvent((event) => {
      if (event.payload.type !== "drop" || event.payload.paths.length !== 1 || busy) return;
      // A different dialog owns this moment; let its own interaction finish.
      if (document.querySelector('[aria-modal="true"]')) return;
      const path = event.payload.paths[0];
      busy = true;
      void listPlugins().then(async (list) => {
        if (!active) return;
        const matches = matchingVpnPlugins(path, list.plugins);
        if (matches.length === 0) return;
        const installed = matches.filter((plugin) => plugin.installed);
        if (installed.length === 1) {
          const result = await importVpn(installed[0].id, true, path);
          if (active && result) callbacks.current.onImported(result);
        } else {
          callbacks.current.onChoose(path);
        }
      }).catch((error) => {
        if (active) callbacks.current.onError(String(error));
      }).finally(() => { busy = false; });
    });
    return () => {
      active = false;
      void listener.then((unlisten) => unlisten());
    };
  }, [enabled]);
}
