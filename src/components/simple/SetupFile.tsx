import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { applyImport } from "../../api";
import type { ImportPreview, ImportResult } from "../../types";
import { Modal } from "../Modal";
import { basename, isPassphraseError, PasswordInput, primaryButton, ghostButton } from "../config/parts";

interface Props {
  path: string;
  preview: ImportPreview;
  /** Not the first file: say what stays. */
  again: boolean;
  /** There are servers, so the switch goes on after it. A VPN has its own switch. */
  turnsOn: boolean;
  onDone: (result: ImportResult) => void;
  onClose: () => void;
}

/**
 * The administrator's file, in one step. The full import screen asks which parts to
 * take; here the answer is always the connections and where they lead. The person's
 * own theme and language stay.
 */
export function SetupFile({ path, preview, again, turnsOn, onDone, onClose }: Props) {
  const { t } = useTranslation("simple");
  const { t: tc } = useTranslation("common");
  const [passphrase, setPassphrase] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const field = useRef<HTMLInputElement>(null);
  const vpns = preview.plugins.reduce((n, p) => n + p.vpnNames.length, 0);

  const apply = async () => {
    setBusy(true);
    setError(null);
    try {
      onDone(
        await applyImport(path, preview.hasSecrets ? passphrase : undefined, {
          tunnels: true,
          router: true,
          knownHosts: true,
          plugins: true,
          settings: false,
          uiMode: false,
          secrets: preview.hasSecrets,
          // A newer file from the administrator replaces the older one's servers.
          overwriteNameConflicts: true,
        }),
      );
    } catch (e) {
      const wrong = isPassphraseError(String(e));
      setError(wrong ? t("setup.wrongPassphrase") : t("setup.failed", { error: String(e) }));
      setBusy(false);
      if (wrong) requestAnimationFrame(() => field.current?.select());
    }
  };

  return (
    <Modal title={t("setup.title")} onClose={onClose} size="sm" dismissible={!busy}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void apply();
        }}
        className="space-y-4"
      >
        <div>
          <p className="truncate text-sm font-medium text-text" title={path}>{basename(path)}</p>
          <p className="mt-0.5 text-xs text-muted">
            {[t("setup.servers", { count: preview.tunnels.length }), vpns > 0 && t("setup.vpns", { count: vpns })].filter(Boolean).join(" · ")}
          </p>
          {again && <p className="mt-2 text-xs text-muted">{t("setup.keeps")}</p>}
        </div>
        {preview.hasSecrets && (
          <label className="block space-y-1 text-xs text-muted">
            <span>{t("setup.passphrase")}</span>
            <PasswordInput inputRef={field} value={passphrase} onChange={setPassphrase} placeholder="" disabled={busy} invalid={!!error} autoFocus />
          </label>
        )}
        {error && <p role="alert" className="break-words text-xs text-coral">{error}</p>}
        <div className="flex justify-end gap-2">
          <button type="button" onClick={onClose} disabled={busy} className={ghostButton}>{tc("cancel")}</button>
          <button type="submit" disabled={busy || (preview.hasSecrets && !passphrase)} className={primaryButton}>
            {t(busy ? "setup.busy" : turnsOn ? "setup.apply" : "setup.applyOnly")}
          </button>
        </div>
      </form>
    </Modal>
  );
}
