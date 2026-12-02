import { describe, expect, test } from "bun:test";
import { FOCUS_ENLARGE_TIP_MOVES, offerFocusEnlargeTip } from "../src/tips";

describe("focus enlarge tip", () => {
  const base = { enabled: false, panes: 2, broadcast: false, zoomed: false, focusMoves: FOCUS_ENLARGE_TIP_MOVES };

  test("offered once you move between the panes of a tab", () => {
    expect(offerFocusEnlargeTip(base)).toBe(true);
    expect(offerFocusEnlargeTip({ ...base, focusMoves: FOCUS_ENLARGE_TIP_MOVES - 1 })).toBe(false);
  });

  test("not when it would do nothing or is on already", () => {
    expect(offerFocusEnlargeTip({ ...base, enabled: true })).toBe(false);
    expect(offerFocusEnlargeTip({ ...base, panes: 1 })).toBe(false);
    expect(offerFocusEnlargeTip({ ...base, broadcast: true })).toBe(false);
    expect(offerFocusEnlargeTip({ ...base, zoomed: true })).toBe(false);
  });
});
