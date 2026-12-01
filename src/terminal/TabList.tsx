import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { useDialogFocus } from "../dialogFocus";
import { icons, PHASE_DOT } from "./PaneLayer";
import { matchesTab } from "./tabTitle";
import type { SessionPhase } from "./TerminalView";

export interface TabRow {
  key: string;
  title: string;
  /** One line per pane: where its shell really is. */
  where: string;
  phase: SessionPhase;
  /** What needs attention in it, in words. */
  alert: string | null;
  /** Panes with new output. */
  unread: number;
  broadcast: boolean;
}

interface Props {
  rows: TabRow[];
  activeKey: string | null;
  onPick: (key: string) => void;
  onCloseTab: (key: string) => void;
  onClose: () => void;
}

/** Every open tab, filterable; drops down from the end of the tab strip. */
export function TabList({ rows, activeKey, onPick, onCloseTab, onClose }: Props) {
  const { t } = useTranslation("terminal");
  const [query, setQuery] = useState("");
  const [highlight, setHighlight] = useState(activeKey);
  const panelRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const highlightRef = useRef<HTMLDivElement>(null);
  const listId = useId();
  const onTrap = useDialogFocus(panelRef);

  const shown = rows.filter((row) => matchesTab(query, row.title, row.where));
  const at = shown.findIndex((row) => row.key === highlight);
  const current = shown[at] ?? shown[0];

  useEffect(() => {
    highlightRef.current?.scrollIntoView({ block: "nearest" });
  }, [current?.key]);

  // Like a menu: gone once the window is left.
  useEffect(() => {
    window.addEventListener("blur", onClose);
    return () => window.removeEventListener("blur", onClose);
  }, [onClose]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    onTrap(e);
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const from = current ? shown.indexOf(current) : 0;
      const next = shown[Math.min(shown.length - 1, Math.max(0, from + (e.key === "ArrowDown" ? 1 : -1)))];
      if (next) setHighlight(next.key);
    } else if (e.key === "Enter" && e.target === inputRef.current) {
      e.preventDefault();
      if (current) onPick(current.key);
    }
  };

  return (
    <>
      <div className="fixed inset-0 z-50" onMouseDown={onClose} />
      <div
        ref={panelRef}
        role="dialog"
        aria-label={t("tabList.title")}
        tabIndex={-1}
        onKeyDown={onKeyDown}
        className="absolute right-0 top-full z-50 mt-1 flex max-h-[min(28rem,calc(100vh-4rem))] w-80 max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-md border border-border bg-surface text-xs shadow-xl"
      >
        <input
          ref={inputRef}
          autoFocus
          role="combobox"
          aria-expanded
          aria-autocomplete="list"
          aria-controls={listId}
          aria-activedescendant={current ? `${listId}-${current.key}` : undefined}
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setHighlight(null);
          }}
          placeholder={t("tabList.filter")}
          aria-label={t("tabList.filter")}
          className="shrink-0 border-b border-border bg-transparent px-3 py-2 text-text outline-none placeholder:text-muted"
        />
        <div id={listId} role="listbox" aria-label={t("tabList.title")} className="min-h-0 flex-1 overflow-y-auto py-1">
          {shown.length === 0 && <p role="status" className="px-3 py-2 text-muted">{t("tabList.none")}</p>}
          {shown.map((row) => (
            <div
              key={row.key}
              role="presentation"
              ref={row === current ? highlightRef : undefined}
              onMouseMove={() => setHighlight(row.key)}
              className={`flex items-center pr-1.5 ${row === current ? "bg-surface-hover" : ""}`}
            >
              {/* The filter keeps the focus; arrows move `aria-activedescendant`. */}
              <div
                id={`${listId}-${row.key}`}
                role="option"
                aria-selected={row === current}
                aria-label={[
                  row.title,
                  row.where.split("\n").join(", "),
                  t(`phase.${row.phase}`),
                  row.alert,
                  row.unread > 0 && t("watch.newOutputTab", { count: row.unread }),
                  row.broadcast && t("broadcastOn"),
                ]
                  .filter(Boolean)
                  .join(", ")}
                onClick={() => onPick(row.key)}
                className="flex min-w-0 cursor-pointer flex-1 items-center gap-2 py-1.5 pl-3 text-left"
              >
                <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${PHASE_DOT[row.phase]}`} />
                <span className="min-w-0 flex-1">
                  <span className={`block truncate ${row.key === activeKey ? "font-medium text-accent" : "text-text"}`}>
                    {row.title}
                  </span>
                  <span className="block truncate font-mono text-[10px] text-muted">
                    {row.where.split("\n").join(" · ")}
                  </span>
                </span>
                {row.alert ? (
                  <span className="shrink-0 text-amber">{icons.bell}</span>
                ) : (
                  row.unread > 0 && <span className="h-2 w-2 shrink-0 rounded-full border-[1.5px] border-accent" />
                )}
                {row.broadcast && <span className="shrink-0 text-amber">{icons.broadcast}</span>}
              </div>
              <button
                onClick={() => {
                  // The pressed button goes with its row; keep the keyboard here.
                  inputRef.current?.focus();
                  onCloseTab(row.key);
                }}
                aria-label={`${t("closeTab")}: ${row.title}`}
                title={t("closeTab")}
                className="ml-1 rounded p-1 text-muted hover:bg-bg hover:text-text"
              >
                {icons.close}
              </button>
            </div>
          ))}
        </div>
      </div>
    </>
  );
}
