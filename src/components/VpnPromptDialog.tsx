// A VPN plugin's question while connecting (password, one-time code…). The
// fields are whatever the plugin asked for; protunel draws them.

import { useState } from "react";
import { useTranslation } from "react-i18next";
import { answerVpnPrompt } from "../api";
import type { VpnPrompt } from "../types";
import { Modal } from "./Modal";
import { PasswordInput, ghostButton, inputClass, primaryButton } from "./config/parts";

interface Props {
  prompt: VpnPrompt;
  onDone: () => void;
  onError: (text: string) => void;
}

export function VpnPromptDialog({ prompt, onDone, onError }: Props) {
  const { t } = useTranslation("vpn");
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(prompt.fields.map((f) => [f.name, f.default ?? (f.kind === "choice" ? (f.options?.[0]?.value ?? "") : "")])),
  );
  // Like a tunnel's password, a VPN password is kept unless the user unticks it.
  const [remember, setRemember] = useState(true);
  const [busy, setBusy] = useState(false);
  // One-time codes are never remembered; offer the box only when something else is asked.
  const canRemember = prompt.fields.some((f) => f.kind !== "otp");
  const missing = prompt.fields.some((f) => f.required !== false && !values[f.name]);

  const send = async (answer: Record<string, string> | null) => {
    setBusy(true);
    try {
      await answerVpnPrompt(prompt.vpnId, prompt.promptId, answer, answer !== null && remember);
    } catch (e) {
      onError(String(e));
    } finally {
      onDone();
    }
  };

  return (
    <Modal title={t("prompt.title", { name: prompt.vpnName })} size="sm" onClose={() => void send(null)}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (!missing) void send(values);
        }}
      >
        {prompt.refused && <p role="alert" className="text-sm text-coral">{t("prompt.refused")}</p>}
        {prompt.message && <p className="text-sm text-text">{prompt.message}</p>}
        {prompt.fields.map((f, i) => (
          <label key={f.name} className="flex flex-col gap-1 text-xs text-muted">
            {f.label}
            {f.kind === "choice" ? (
              <select
                className={inputClass}
                value={values[f.name]}
                onChange={(e) => setValues({ ...values, [f.name]: e.target.value })}
              >
                {(f.options ?? []).map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </select>
            ) : f.kind === "password" ? (
              <PasswordInput
                autoFocus={i === 0}
                placeholder=""
                value={values[f.name]}
                onChange={(v) => setValues({ ...values, [f.name]: v })}
              />
            ) : (
              <input
                className={inputClass}
                autoFocus={i === 0}
                type="text"
                inputMode={f.kind === "otp" ? "numeric" : undefined}
                autoComplete={f.kind === "otp" ? "one-time-code" : "off"}
                value={values[f.name]}
                onChange={(e) => setValues({ ...values, [f.name]: e.target.value })}
              />
            )}
          </label>
        ))}
        {canRemember && (
          <label className="flex items-center gap-2 text-xs text-muted">
            <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
            {t("prompt.remember")}
          </label>
        )}
        <div className="flex justify-end gap-2">
          <button type="button" className={ghostButton} disabled={busy} onClick={() => void send(null)}>
            {t("prompt.cancel")}
          </button>
          <button type="submit" className={primaryButton} disabled={busy || missing}>
            {t("prompt.submit")}
          </button>
        </div>
      </form>
    </Modal>
  );
}
