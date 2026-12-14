import { describe, expect, test } from "bun:test";
import { layoutGhost } from "../src/terminal/ghost";

describe("layoutGhost", () => {
  test("fits on the cursor's row", () => {
    expect(layoutGhost("status", 4, 80, 0)).toEqual([{ row: 0, x: 4, text: "status" }]);
  });

  test("wraps onto blank rows below", () => {
    expect(layoutGhost("abcdefgh", 6, 10, 2)).toEqual([
      { row: 0, x: 6, text: "abcd" },
      { row: 1, x: 0, text: "efgh" },
    ]);
  });

  test("ends in an ellipsis when no row is left", () => {
    expect(layoutGhost("abcdefgh", 6, 10, 0)).toEqual([{ row: 0, x: 6, text: "abc…" }]);
    expect(layoutGhost("abcdefghijklmnop", 6, 10, 1)).toEqual([
      { row: 0, x: 6, text: "abcd" },
      { row: 1, x: 0, text: "efghijklm…" },
    ]);
  });

  test("cursor at the right edge starts on the next row", () => {
    expect(layoutGhost("abc", 10, 10, 1)).toEqual([{ row: 1, x: 0, text: "abc" }]);
    expect(layoutGhost("abc", 10, 10, 0)).toEqual([]);
  });
});
