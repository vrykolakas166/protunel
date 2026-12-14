/** Translate the structured plugin safety failures surfaced by the VPN supervisor. */
export function vpnErrorMessage(message: string | null | undefined, t: (key: string, values: Record<string, string>) => string): string | null {
  if (!message) return null;
  const revoked = /^plugin (.+) (\d+\.\d+\.\d+) was revoked: (.+)$/.exec(message);
  if (revoked) return t("plugins.revokedError", { name: revoked[1], version: revoked[2], reason: revoked[3] });
  const integrity = /^plugin (.+) failed its installed-file check: (.+)$/.exec(message);
  if (integrity) return t("plugins.integrityError", { name: integrity[1], reason: integrity[2] });
  return message;
}
