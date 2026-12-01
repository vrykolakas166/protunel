import { useCallback, useEffect, useLayoutEffect, useRef, useState, type WheelEvent } from "react";

/** Kept clear at an edge when scrolling to a tab: the width of the fade. */
const EDGE = 24;

/**
 * The tab strip's scrolling: the active tab is brought into view, the wheel
 * scrolls sideways, and what is out of sight is known (for the edge fades and
 * the bell on the list button).
 */
export function useTabStrip(activeKey: string | null, layoutKey: string, drag: { x: number; y: number } | null) {
  const stripRef = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ left: false, right: false });
  /** The active tab was in view at the last look. */
  const activeShown = useRef(true);
  /** Keys of tabs not fully in view, joined, so an unchanged set re-renders nothing. */
  const [hidden, setHidden] = useState("");

  const measure = useCallback(() => {
    const strip = stripRef.current;
    if (!strip) return;
    const left = strip.scrollLeft > 1;
    const right = strip.scrollLeft + strip.clientWidth < strip.scrollWidth - 1;
    setEdges((prev) => (prev.left === left && prev.right === right ? prev : { left, right }));
    const box = strip.getBoundingClientRect();
    const out = [...strip.querySelectorAll<HTMLElement>("[data-drop-tab]")].filter((el) => {
      const r = el.getBoundingClientRect();
      const middle = r.left + r.width / 2;
      return middle < box.left || middle > box.right;
    });
    setHidden(out.map((el) => el.dataset.dropTab).join(" "));
    activeShown.current = !out.some((el) => el.ariaSelected === "true");
  }, []);

  const reveal = useCallback(() => {
    const strip = stripRef.current;
    const tab = strip?.querySelector<HTMLElement>("[aria-selected='true']");
    if (strip && tab) {
      // By hand: scrollIntoView would also scroll the window's own boxes.
      const box = strip.getBoundingClientRect();
      const r = tab.getBoundingClientRect();
      const slack = box.width - r.width;
      // Hardly fits: centred, so both its name and its close button show.
      if (slack < 2 * EDGE) strip.scrollLeft += r.left - box.left - Math.max(0, slack / 2);
      else if (r.left < box.left + EDGE) strip.scrollLeft += r.left - box.left - EDGE;
      else if (r.right > box.right - EDGE) strip.scrollLeft += r.right - box.right + EDGE;
    }
    measure();
  }, [measure]);

  useLayoutEffect(reveal, [activeKey, reveal]);
  // Tabs came, went, moved or were renamed: the active one stays in view,
  // unless the user had scrolled away from it.
  useLayoutEffect(() => (activeShown.current ? reveal() : measure()), [layoutKey, reveal, measure]);

  useEffect(() => {
    const strip = stripRef.current;
    if (!strip) return;
    const observer = new ResizeObserver(reveal);
    observer.observe(strip);
    return () => observer.disconnect();
  }, [reveal]);

  // Dragging near an end of the strip scrolls it, to reach tabs out of view.
  const dragRef = useRef(drag);
  dragRef.current = drag;
  const dragging = drag !== null;
  useEffect(() => {
    if (!dragging) return;
    let frame = 0;
    const step = () => {
      frame = requestAnimationFrame(step);
      const strip = stripRef.current;
      const at = dragRef.current;
      if (!strip || !at) return;
      const box = strip.getBoundingClientRect();
      if (at.y < box.top || at.y > box.bottom || at.x < box.left || at.x > box.right) return;
      if (at.x < box.left + EDGE) strip.scrollLeft -= 6;
      else if (at.x > box.right - EDGE) strip.scrollLeft += 6;
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  }, [dragging]);

  const onWheel = (e: WheelEvent<HTMLDivElement>) => {
    if (e.ctrlKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
    e.currentTarget.scrollLeft += e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY;
  };

  return { stripRef, edges, hidden: new Set(hidden.split(" ")), onScroll: measure, onWheel };
}
