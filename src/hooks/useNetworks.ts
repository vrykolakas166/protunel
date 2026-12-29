import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { networkState } from "../api";
import type { NetworkState } from "../types";

/** Which networks belong to which connection, and what a conversion had to say. */
export function useNetworks(): NetworkState | null {
  const [state, setState] = useState<NetworkState | null>(null);
  useEffect(() => {
    const load = () => networkState().then(setState).catch(() => {});
    void load();
    // Deleting a connection takes its networks along.
    const stops = ["networks-changed", "tunnels-changed", "vpns-changed"].map((name) => listen(name, load));
    return () => stops.forEach((stop) => void stop.then((f) => f()));
  }, []);
  return state;
}
