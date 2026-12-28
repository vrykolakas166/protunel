import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { checkNetworks, listTunnels, listVpns, networkState } from "../api";
import { networksOf, splitNetworks } from "../networks";
import type { NetworkRoute, NetworkTaken } from "../types";

export interface NetworksDraft {
  text: string;
  setText: (text: string) => void;
  /** False until the saved list is in `text`: an empty field then means nothing. */
  loaded: boolean;
  /** The saved list is on its way: nothing can be saved for a moment. */
  loading: boolean;
  /** Why the saved list could not be read. */
  loadError: string | null;
  /** Networks that would be taken from another connection, by name. */
  conflicts: { network: string; owner: string }[];
  /**
   * The list to save, or null when some of it belongs to another connection:
   * the field then says so, and submitting again moves them. Throws for text
   * that is not a network, and while the saved list is not loaded: saving would
   * replace it with an empty one.
   */
  commit: () => Promise<string[] | null>;
  /** After something else changed them, such as a VPN profile. */
  reload: () => void;
}

/** The networks of `route` as editable text; `null` is a connection not saved yet. */
export function useNetworksDraft(route: NetworkRoute | null): NetworksDraft {
  const { t } = useTranslation("networks");
  const [text, setTextState] = useState("");
  const [conflicts, setConflicts] = useState<NetworksDraft["conflicts"]>([]);
  const [loads, setLoads] = useState(0);
  const [loaded, setLoaded] = useState(route === null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const kind = route?.kind;
  const id = route && route.kind !== "direct" ? route.id : undefined;

  useEffect(() => {
    setLoaded(!kind);
    setLoadError(null);
    if (!kind) return;
    const own = (id ? { kind, id } : { kind }) as NetworkRoute;
    let live = true;
    networkState()
      .then((state) => {
        if (!live) return;
        setTextState(networksOf(state.entries, own).join("\n"));
        setLoaded(true);
      })
      .catch((e) => live && setLoadError(String(e)));
    return () => {
      live = false;
    };
  }, [kind, id, loads]);

  const ownerOf = async (taken: NetworkTaken[]) => {
    const [tunnels, vpns] = await Promise.all([listTunnels(), listVpns()]);
    const names = new Map([...tunnels, ...vpns].map((c) => [c.id, c.name]));
    return taken.map(({ network, route: other }) => ({
      network,
      owner: other.kind === "direct" ? t("direct.title") : (names.get(other.id) ?? "?"),
    }));
  };

  return {
    text,
    setText: (next) => {
      setTextState(next);
      setConflicts([]);
    },
    loaded,
    loading: !loaded && loadError === null,
    loadError,
    conflicts,
    reload: () => setLoads((n) => n + 1),
    commit: async () => {
      if (!loaded) throw t("notLoaded", { message: loadError ?? "" }).trim();
      const list = splitNetworks(text);
      const taken = await checkNetworks(route, list);
      // Told once already: submitting again is the answer.
      if (taken.length === 0 || conflicts.length > 0) return list;
      setConflicts(await ownerOf(taken));
      return null;
    },
  };
}

interface Props {
  draft: NetworksDraft;
  label: string;
  hint: string;
  disabled?: boolean;
}

export function NetworksField({ draft, label, hint, disabled }: Props) {
  const { t } = useTranslation("networks");
  return (
    <div data-tour="add-networks">
      <label className="block text-xs font-medium text-muted">
        {label}
        <textarea
          rows={Math.min(6, Math.max(2, draft.text.split("\n").length))}
          spellCheck={false}
          className="mt-0.5 block w-full resize-y rounded border border-border bg-bg px-2 py-1.5 font-mono text-sm text-text placeholder:text-muted focus:border-accent focus:outline-none disabled:opacity-50"
          value={draft.text}
          disabled={disabled || !draft.loaded}
          placeholder={"10.20.0.0/16\ncorp.example"}
          onChange={(e) => draft.setText(e.target.value)}
        />
      </label>
      <p className="mt-0.5 text-[11px] text-muted">{hint}</p>
      {draft.loadError && (
        <div role="alert" className="mt-1.5 flex items-start gap-2 text-[11px] text-coral">
          <p className="min-w-0 flex-1 break-words">{t("notLoaded", { message: draft.loadError })}</p>
          <button type="button" className="shrink-0 font-medium text-accent hover:underline" onClick={draft.reload}>
            {t("loadAgain")}
          </button>
        </div>
      )}
      {draft.conflicts.length > 0 && (
        <div role="alert" className="mt-1.5 rounded-lg border border-amber/40 bg-amber/10 px-2.5 py-2 text-[11px] text-text">
          {draft.conflicts.map((c) => (
            <p key={c.network} className="break-words">
              {t("taken.item", c)}
            </p>
          ))}
          <p className="mt-1 text-muted">{t("taken.hint")}</p>
        </div>
      )}
    </div>
  );
}
