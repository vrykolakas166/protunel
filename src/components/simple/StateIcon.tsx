import type { SimpleState } from "../../simpleMode";

const TONE: Record<SimpleState, string> = {
  off: "bg-slate/15 text-muted",
  connecting: "bg-amber/15 text-amber",
  ready: "bg-accent text-on-accent",
  partly: "bg-amber text-on-amber",
  down: "bg-coral text-on-coral",
};

/** A shape per state, so colour is never the only sign. */
export function StateIcon({ state }: { state: SimpleState }) {
  return (
    <span aria-hidden="true" className={`flex h-12 w-12 shrink-0 items-center justify-center rounded-full transition-colors ${TONE[state]}`}>
      <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className={state === "connecting" ? "motion-safe:animate-spin" : ""}>
        {state === "off" && <path d="M12 3v8M6.3 6.8a8 8 0 1 0 11.4 0" />}
        {state === "connecting" && <path d="M12 4a8 8 0 1 1-8 8" />}
        {state === "ready" && <path d="M5 12.5l4.5 4.5L19 7.5" />}
        {state === "partly" && <path d="M12 6v7M12 17.5v.1" />}
        {state === "down" && <path d="M7 7l10 10M17 7L7 17" />}
      </svg>
    </span>
  );
}
