// One-time tips that explain a feature at the moment it becomes useful
// ("guide on action"), instead of in a tour nobody remembers by then. Each
// tip shows at most once; the ids seen live in localStorage, shared by both
// windows, and Settings › About clears them.

export type TipId = "focusEnlarge";

const SEEN_KEY = "protunel.tipsSeen";

function readSeen(): Set<string> {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(SEEN_KEY) ?? "[]");
    return new Set(Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

export function tipSeen(id: TipId): boolean {
  return readSeen().has(id);
}

export function markTipSeen(id: TipId) {
  const seen = readSeen();
  seen.add(id);
  try {
    localStorage.setItem(SEEN_KEY, JSON.stringify([...seen]));
  } catch {
    // Without storage the tip may show again next time; harmless.
  }
}

/** Every tip shows again, once each (Settings › About). */
export function resetTips() {
  try {
    localStorage.removeItem(SEEN_KEY);
  } catch {
    // Nothing stored, nothing to clear.
  }
}

/** Focus moves between panes of one tab before the focus enlarge tip shows:
 * one could be a stray click, two means you are working across panes. */
export const FOCUS_ENLARGE_TIP_MOVES = 2;

/**
 * Offer focus enlarge when it would have helped just now: it is off, the tab
 * on screen has several panes, you are typing into one of them (no
 * broadcast, no pane zoomed to the whole tab), and you have moved between
 * them a few times.
 */
export function offerFocusEnlargeTip(s: {
  enabled: boolean;
  panes: number;
  broadcast: boolean;
  zoomed: boolean;
  focusMoves: number;
}): boolean {
  return !s.enabled && s.panes > 1 && !s.broadcast && !s.zoomed && s.focusMoves >= FOCUS_ENLARGE_TIP_MOVES;
}
