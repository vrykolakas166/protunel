// Which networks a connection leads to: text in the forms, lists on the rows.
import type { NetworkEntry, NetworkRoute } from "./types";

/** What people type: separated by spaces, commas, semicolons or new lines. */
/** How the Windows service says that Windows ignores its name rules (`helper/names.rs`). */
export const NAMES_MANAGED = "managed by its administrator";

export const splitNetworks = (text: string): string[] => [...new Set(text.split(/[\s,;]+/).filter(Boolean))];

export const sameRoute = (a: NetworkRoute, b: NetworkRoute): boolean =>
  a.kind === b.kind && (a.kind === "direct" || b.kind === "direct" || a.id === b.id);

export const networksOf = (entries: NetworkEntry[], route: NetworkRoute): string[] =>
  entries.filter((e) => sameRoute(e.route, route)).map((e) => e.network);

/** Connection id to its networks, for the rows. */
export function networksById(entries: NetworkEntry[]): Record<string, string[]> {
  const out: Record<string, string[]> = {};
  for (const { network, route } of entries) if (route.kind !== "direct") (out[route.id] ??= []).push(network);
  return out;
}
