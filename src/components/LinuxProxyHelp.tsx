import { useEffect, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { hyprlandLines, type HyprlandLines } from "../hyprland";
import { getPlatformStatus } from "../platform";
import { CopyLine } from "./CopyLine";

interface Props {
  port: number;
  /** There is no switch, so this is how programs get in, and the tour shows it. */
  needed: boolean;
}

/**
 * For copies without the switch, and for programs the card does not serve. There is no one
 * system-wide proxy store to write on Linux — least of all on a compositor
 * like Hyprland — so instead of pretending, this hands over the exact lines to
 * paste, already filled in with the router's port. `socks5h` (not `socks5`) so
 * hostnames reach the router's rules instead of being resolved locally.
 *
 * The PAC URL comes first: the router port serves it itself, so a browser
 * pointed at it uses the router while protunel runs and connects directly once
 * it is closed — nothing on the machine needs restoring.
 */
export function LinuxProxyHelp({ port, needed }: Props) {
  const { t } = useTranslation("networks");
  const [hyprland, setHyprland] = useState<HyprlandLines | null>(null);

  useEffect(() => {
    getPlatformStatus()
      .then((s) => setHyprland(hyprlandLines(s)))
      .catch(() => setHyprland(null));
  }, []);

  const proxy = `socks5h://127.0.0.1:${port}`;
  const pacUrl = `http://127.0.0.1:${port}/protunel.pac`;
  const code = <code className="font-mono text-text" />;

  return (
    <details className="col-span-2 rounded border border-border bg-surface p-2 text-[11px] text-muted">
      <summary data-tour={needed ? "router-pac" : undefined} className="cursor-pointer text-sm text-text">{t(needed ? "linuxProxy.title" : "linuxProxy.titleOptional")}</summary>
      <div className="mt-2 space-y-3">
        <section className="space-y-1">
          <p className="text-text">{t("linuxProxy.pacHeading")}</p>
          <CopyLine text={pacUrl} />
          <p>
            <Trans t={t} i18nKey="linuxProxy.pacFirefox" components={{ code }} />
          </p>
          <p>{t("linuxProxy.pacChromium")}</p>
          <CopyLine text={`--proxy-pac-url="${pacUrl}"`} />
          <p>{t("linuxProxy.pacNote")}</p>
        </section>

        <section className="space-y-1">
          <p className="text-text">
            {hyprland ? t("linuxProxy.hyprlandHeading", { file: hyprland.file }) : t("linuxProxy.sessionHeading")}
          </p>
          {hyprland ? (
            <>
              <CopyLine text={hyprland.env("all_proxy", proxy)} />
              <CopyLine text={hyprland.env("no_proxy", "localhost,127.0.0.1,::1")} />
            </>
          ) : (
            <>
              <CopyLine text={`export all_proxy=${proxy}`} />
              <CopyLine text="export no_proxy=localhost,127.0.0.1,::1" />
            </>
          )}
          <p>
            <Trans t={t} i18nKey="linuxProxy.sessionNote" components={{ code }} />
          </p>
        </section>

        <section className="space-y-1">
          <p className="text-text">{t("linuxProxy.chromiumHeading")}</p>
          <CopyLine text={`--proxy-server="socks5://127.0.0.1:${port}"`} />
        </section>

        <section className="space-y-1">
          <p className="text-text">{t("linuxProxy.firefoxHeading")}</p>
          <p>
            <Trans t={t} i18nKey="linuxProxy.firefoxSteps" values={{ port }} components={{ code }} />
          </p>
        </section>

        <p className="text-coral">{t("linuxProxy.failClosed")}</p>
      </div>
    </details>
  );
}
