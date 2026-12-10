import { useTranslation } from "react-i18next";
import type { VpnConfigField } from "../types";
import { PasswordInput, ghostButton, inputClass } from "./config/parts";

interface Props {
  fields: VpnConfigField[];
  values: Record<string, unknown>;
  onValues: (values: Record<string, unknown>) => void;
  secrets: Record<string, string>;
  onSecrets: (secrets: Record<string, string>) => void;
  secretsSet?: string[];
  cleared?: string[];
  onCleared?: (names: string[]) => void;
}

export function VpnConfigFields({ fields, values, onValues, secrets, onSecrets, secretsSet = [], cleared = [], onCleared }: Props) {
  const { t } = useTranslation("vpn");
  return <>{fields.map((f) => {
    const saved = secretsSet.includes(f.name) && !cleared.includes(f.name);
    const secret = f.target === "secrets";
    const value = secret ? secrets[f.name] ?? "" : values[f.name] ?? f.default ?? "";
    const setValue = (next: unknown) => secret
      ? onSecrets({ ...secrets, [f.name]: String(next) })
      : onValues({ ...values, [f.name]: next });
    return <label key={f.name} className="flex flex-col gap-1 text-xs text-muted">
      <span>{f.label}{f.scope === "shared" && <span className="ml-1 text-[10px]">· {t("settings.shared")}</span>}</span>
      {f.kind === "boolean" ? <input type="checkbox" className="self-start" checked={value === true}
        onChange={(e) => setValue(e.target.checked)} />
        : f.kind === "select" ? <select className={inputClass} required={f.required} value={String(value)}
          onChange={(e) => setValue(e.target.value)}>
          <option value="" />{(f.options ?? []).map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>
        : secret ? <span className="flex gap-2">
          {f.kind === "pem" ? <textarea className={`${inputClass} h-20`} required={f.required && !saved}
            placeholder={saved ? t("settings.secretKept") : f.placeholder} value={String(value)}
            onChange={(e) => setValue(e.target.value)} />
            : <span className="flex-1"><PasswordInput required={f.required && !saved}
                placeholder={saved ? t("settings.secretKept") : (f.placeholder ?? "")} value={String(value)}
                onChange={setValue} /></span>}
          {saved && onCleared && <button type="button" className={ghostButton}
            onClick={() => onCleared([...cleared, f.name])}>{t("settings.clear")}</button>}
        </span>
        : <input type={f.kind === "number" ? "number" : "text"} className={inputClass} required={f.required}
            placeholder={f.placeholder} value={String(value)}
            onChange={(e) => setValue(e.target.value === "" ? null : f.kind === "number" ? Number(e.target.value) : e.target.value)} />}
      {f.help && <span className="text-[11px]">{f.help}</span>}
    </label>;
  })}</>;
}
