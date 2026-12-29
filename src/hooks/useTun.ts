import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { tunSnapshot } from "../api";
import type { TunSnapshot } from "../types";

/** All apps' state. The event only says "look again": the networks come with it. */
export function useTun(enabled: boolean): { tun: TunSnapshot | null; reload: () => void } {
  const [tun, setTun] = useState<TunSnapshot | null>(null);
  const reload = useCallback(() => {
    if (enabled) tunSnapshot().then(setTun).catch(() => {});
  }, [enabled]);

  useEffect(() => {
    if (!enabled) return;
    reload();
    const unlisten = listen("tun-status", reload);
    return () => {
      unlisten.then((f) => f());
    };
  }, [enabled, reload]);

  return { tun, reload };
}
