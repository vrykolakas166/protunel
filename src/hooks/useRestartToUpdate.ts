import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { installUpdate } from "../api";

/**
 * "Restart to update", from the banner, Settings › About or the tray. With
 * connections up it asks first (they drop, then come back after the restart);
 * with nothing running there is nothing to ask about.
 */
export function useRestartToUpdate(running: boolean, onError: (text: string) => void) {
  /** The confirmation is open. */
  const [confirming, setConfirming] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  const restart = async () => {
    setConfirming(false);
    setRestarting(true);
    try {
      await installUpdate(); // returns if it failed, or if unsaved edits have to be answered for first
    } catch (err) {
      onErrorRef.current(String(err));
    }
    setRestarting(false);
  };

  const request = () => (running ? setConfirming(true) : void restart());
  // The tray's item lands here so the user can be asked.
  const latest = useRef(request);
  latest.current = request;
  useEffect(() => {
    const unlisten = listen("update-restart-requested", () => latest.current());
    return () => {
      unlisten.then((f) => f());
    };
  }, []);

  return {
    confirming,
    restarting,
    request,
    confirm: () => void restart(),
    cancel: () => setConfirming(false),
  };
}
