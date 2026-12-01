import { describe, expect, test } from "bun:test";
import { WebglPool } from "../src/terminal/webglPool";

const pane = (works = true) => {
  const p = {
    live: false,
    attached: 0,
    attach: () => {
      p.attached++;
      return (p.live = works);
    },
    detach: () => {
      p.live = false;
    },
  };
  return p;
};

describe("WebglPool", () => {
  test("hidden panes keep their context while there is room", () => {
    const pool = new WebglPool(2);
    const [a, b] = [pane(), pane()];
    pool.show(a);
    pool.hide(a);
    pool.show(b);
    expect([a.live, b.live]).toEqual([true, true]);
    pool.show(a);
    expect(a.attached).toBe(1);
  });
  test("the pane hidden longest gives way, never one on screen", () => {
    const pool = new WebglPool(2);
    const [a, b, c, d] = [pane(), pane(), pane(), pane()];
    for (const p of [a, b]) pool.show(p);
    pool.hide(a);
    pool.hide(b);
    pool.show(c);
    expect([a.live, b.live, c.live]).toEqual([false, true, true]);
    pool.show(b);
    pool.show(d);
    expect([b.live, c.live, d.live]).toEqual([true, true, true]);
  });
  test("panes hidden after filling the screen give theirs up", async () => {
    const pool = new WebglPool(2);
    const panes = [pane(), pane(), pane(), pane()];
    for (const p of panes) pool.show(p);
    expect(panes.every((p) => p.live)).toBe(true);
    for (const p of panes.slice(0, 3)) pool.hide(p);
    expect(panes.every((p) => p.live)).toBe(true);
    await Promise.resolve();
    expect(panes.map((p) => p.live)).toEqual([false, false, true, true]);
  });
  test("a pane hidden and shown in one go keeps its context", async () => {
    const pool = new WebglPool(1);
    const [a, b] = [pane(), pane()];
    for (const p of [a, b]) pool.show(p);
    pool.hide(a);
    pool.show(a);
    await Promise.resolve();
    expect([a.live, b.live, a.attached]).toEqual([true, true, 1]);
  });
  test("a lost context is made again when asked", () => {
    const pool = new WebglPool(2);
    const a = pane();
    pool.show(a);
    a.live = false;
    pool.lost(a);
    expect(pool.show(a)).toBe(true);
    expect(a.attached).toBe(2);
  });
  test("a pane that cannot use WebGL says so and is not detached", () => {
    const pool = new WebglPool(1);
    const a = pane(false);
    expect(pool.show(a)).toBe(false);
  });
  test("rebuild drops all and restores only panes on screen", () => {
    const pool = new WebglPool(4);
    const [a, b] = [pane(), pane()];
    pool.show(a);
    pool.hide(a);
    pool.show(b);
    pool.rebuild();
    expect([a.live, b.live]).toEqual([false, true]);
    expect(b.attached).toBe(2);
    expect(pool.show(a)).toBe(true);
  });
  test("remove detaches and forgets", () => {
    const pool = new WebglPool(1);
    const a = pane();
    pool.show(a);
    pool.remove(a);
    expect(a.live).toBe(false);
    pool.rebuild();
    expect(a.attached).toBe(1);
  });
});
