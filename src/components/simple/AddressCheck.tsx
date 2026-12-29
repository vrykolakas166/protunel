import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { openUrl } from "@tauri-apps/plugin-opener";
import { checkAddress } from "../../api";
import type { AddressCheck as Result, VpnConnection } from "../../types";
import { verdict } from "./verdict";

interface Props {
  vpns: VpnConnection[];
  /** Connections that are not up right now. */
  notUp: string[];
}

/** "This page does not open": says whose problem it is. */
export function AddressCheck({ vpns, notUp }: Props) {
  const { t } = useTranslation("simple");
  const [address, setAddress] = useState("");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Result | null>(null);
  const [error, setError] = useState(false);
  const id = useId();
  // An answer about an address that was edited meanwhile says nothing about this one.
  const latest = useRef(0);

  const check = async () => {
    if (!address.trim() || busy) return;
    const mine = ++latest.current;
    setBusy(true);
    setResult(null);
    setError(false);
    try {
      const answer = await checkAddress(address.trim());
      if (mine === latest.current) setResult(answer);
    } catch {
      if (mine === latest.current) setError(true);
    } finally {
      if (mine === latest.current) setBusy(false);
    }
  };

  const found = result && verdict(result, vpns, notUp);
  // Only a whole address: with a bare name, http or https would be a guess.
  const url = /^https?:\/\//i.test(address.trim()) ? address.trim() : null;
  const tone = error || (found && !found.good) ? "text-amber" : "text-text";

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        void check();
      }}
    >
      <label htmlFor={id} className="text-xs text-muted">
        {t("check.label")}
      </label>
      <div className="mt-1 flex gap-2">
        <input
          id={id}
          autoFocus
          value={address}
          onChange={(e) => {
            latest.current++;
            setBusy(false);
            setAddress(e.target.value);
            setResult(null);
            setError(false);
          }}
          placeholder="https://"
          spellCheck={false}
          autoComplete="off"
          className="min-w-0 flex-1 rounded-lg border border-border bg-bg px-2.5 py-1.5 text-sm text-text placeholder:text-muted focus:border-accent focus:outline-none focus:ring-1 focus:ring-accent"
        />
        <button type="submit" disabled={busy || !address.trim()} className="shrink-0 rounded-lg border border-border bg-surface px-3 text-xs font-medium text-text hover:bg-surface-hover focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60 disabled:opacity-50">
          {t(busy ? "check.busy" : "check.run")}
        </button>
      </div>
      <div role="status" className={`text-xs ${tone}`}>
        {error && <p className="mt-2">{t("check.notAnAddress")}</p>}
        {found && result && (
          <p className="mt-2">
            {t(`check.${found.key}`, { host: result.host, name: result.connection })}{" "}
            {found.good && url && (
              <button type="button" onClick={() => void openUrl(url)} className="font-medium text-accent hover:underline">
                {t("check.open")}
              </button>
            )}
          </p>
        )}
      </div>
    </form>
  );
}
