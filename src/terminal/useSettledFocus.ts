import { useEffect, useState } from "react";

/** Focus has to stay put this long before focus enlarge follows it. */
export const FOCUS_ENLARGE_DELAY_MS = 150;

// Whether a mouse button is down anywhere in the window. Focus moves on
// mousedown, so the enlarging waits for the release: a pane growing under a drag
// that is selecting text would move the text out from under it.
let pressed = false;
const releaseWaiters = new Set<() => void>();
if (typeof window !== "undefined") {
  window.addEventListener("pointerdown", () => (pressed = true), true);
  const release = () => {
    pressed = false;
    for (const waiter of [...releaseWaiters]) waiter();
  };
  window.addEventListener("pointerup", release, true);
  window.addEventListener("pointercancel", release, true);
  window.addEventListener("blur", release);
}

/**
 * `paneId` once it has held for `FOCUS_ENLARGE_DELAY_MS` with no mouse button
 * down, so stepping through panes (Alt+arrows) or clicking across them enlarges
 * only where you stop. Null (off) applies at once.
 */
export function useSettledFocus(paneId: string | null): string | null {
  const [settled, setSettled] = useState(paneId);

  useEffect(() => {
    if (paneId === settled) return;
    if (paneId === null) {
      setSettled(null);
      return;
    }
    let timer = 0;
    const arm = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        if (pressed) return; // the release re-arms
        setSettled(paneId);
      }, FOCUS_ENLARGE_DELAY_MS);
    };
    releaseWaiters.add(arm);
    arm();
    return () => {
      window.clearTimeout(timer);
      releaseWaiters.delete(arm);
    };
  }, [paneId, settled]);

  return settled;
}
