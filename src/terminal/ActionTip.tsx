import { useEffect, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { icons } from "./PaneLayer";

/** A tip that nobody answers goes away by itself (it still counts as seen). */
const AUTO_HIDE_MS = 30_000;

/**
 * A one-time tip about a feature, shown when it becomes useful (`src/tips.ts`).
 * Never takes focus: the shell keeps the keyboard while it is up.
 */
export function ActionTip({
  icon,
  title,
  text,
  actionLabel,
  onAction,
  onDismiss,
}: {
  icon?: ReactNode;
  title: string;
  text: string;
  actionLabel?: string;
  onAction?: () => void;
  onDismiss: () => void;
}) {
  const { t } = useTranslation("terminal");
  useEffect(() => {
    const timer = window.setTimeout(onDismiss, AUTO_HIDE_MS);
    return () => window.clearTimeout(timer);
  }, []); // one timer per tip, whatever the parent re-renders
  return (
    <div
      role="status"
      className="absolute bottom-3 left-1/2 z-30 flex w-[26rem] max-w-[calc(100%-2rem)] -translate-x-1/2 items-start gap-3 rounded-md border border-border bg-surface py-2 pl-3 pr-1.5 text-xs text-text shadow-lg"
    >
      {icon && <span className="mt-0.5 shrink-0 text-accent">{icon}</span>}
      <span className="min-w-0 flex-1">
        <span className="block font-medium">{title}</span>
        <span className="block text-muted">{text}</span>
      </span>
      {actionLabel && onAction && (
        <button
          onClick={onAction}
          className="shrink-0 self-center rounded px-2 py-0.5 font-medium text-accent hover:bg-accent/10"
        >
          {actionLabel}
        </button>
      )}
      <button
        onClick={onDismiss}
        aria-label={t("tip.dismiss")}
        title={t("tip.dismiss")}
        className="shrink-0 rounded p-0.5 text-muted hover:bg-border/50 hover:text-text"
      >
        {icons.close}
      </button>
    </div>
  );
}
