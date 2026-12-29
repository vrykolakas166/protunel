import { useEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";

/** What Tab can land on inside a dialog. */
const FOCUSABLE =
  'a[href], summary, button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

function focusables(panel: HTMLElement): HTMLElement[] {
  return Array.from(panel.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
    // Rendered, and not inside a dialog stacked within this one.
    (el) => el.getClientRects().length > 0 && el.closest("[role='dialog']") === panel,
  );
}

/**
 * Keyboard focus belongs to a modal dialog while it is open: it moves in on
 * open (unless a field already took it with autoFocus — preferring the body
 * over the header's close button), Tab and Shift+Tab wrap around inside, and
 * on close it goes back to whatever had it. Without this, Tab walks out to
 * controls the backdrop covers. Returns the panel's onKeyDown; the panel
 * needs `role="dialog"` and `tabIndex={-1}` (the fallback when it holds
 * nothing focusable).
 */
export function useDialogFocus(panelRef: RefObject<HTMLElement | null>, bodyRef?: RefObject<HTMLElement | null>) {
  // Read while rendering: a field's autoFocus has moved the focus by the time effects run.
  const [opener] = useState(() => (document.activeElement instanceof HTMLElement ? document.activeElement : null));
  useEffect(() => {
    const panel = panelRef.current;
    if (!panel) return;
    if (!panel.contains(document.activeElement)) {
      const body = bodyRef?.current;
      const items = focusables(panel);
      // Not a disclosure toggle (<summary>): it is reachable by Tab, but the
      // first thing to type into or press is what the dialog is for.
      const first = (body && items.find((el) => body.contains(el) && el.tagName !== "SUMMARY")) ?? items[0];
      (first ?? panel).focus();
    }
    return () => {
      // Another dialog that opened as this one closed keeps the focus it took.
      const holder = document.activeElement?.closest("[role='dialog']");
      if (opener?.isConnected && (!holder || holder === panel)) opener.focus();
    };
    // Once per opening: the refs are stable.
  }, []);

  return (e: KeyboardEvent<HTMLElement>) => {
    const panel = panelRef.current;
    if (e.key !== "Tab" || !panel || (e.target as HTMLElement).closest("[role='dialog']") !== panel) return;
    const items = focusables(panel);
    e.preventDefault();
    if (items.length === 0) return;
    const at = items.indexOf(document.activeElement as HTMLElement);
    const next = e.shiftKey ? (at <= 0 ? items.length - 1 : at - 1) : at === -1 || at === items.length - 1 ? 0 : at + 1;
    items[next].focus();
  };
}

/**
 * Escape closes the dialog on top and nothing under it. `onEscape` null: this
 * dialog does not close that way, and still keeps the key from the ones below.
 * The last one in the document is on top, as all share one z-index.
 */
export function useEscape(panelRef: RefObject<HTMLElement | null>, onEscape: (() => void) | null) {
  const latest = useRef(onEscape);
  latest.current = onEscape;
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      // Handled already: that dialog may be gone by now, with this one on top.
      if (e.key !== "Escape" || e.defaultPrevented || e.isComposing) return;
      const open = document.querySelectorAll('[aria-modal="true"]');
      if (open[open.length - 1] !== panelRef.current || !latest.current) return;
      e.preventDefault();
      latest.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [panelRef]);
}
