import { expect, test } from "bun:test";
import { vpnErrorMessage } from "../src/vpnError";

const translate = (key: string, values: Record<string, string>) => `${key}:${JSON.stringify(values)}`;

test("revoked plugin reason is translated with its identity", () => {
  expect(vpnErrorMessage("plugin Demo 0.2.0 was revoked: withdrawn", translate))
    .toBe('plugins.revokedError:{"name":"Demo","version":"0.2.0","reason":"withdrawn"}');
});

test("integrity failure is translated and unrelated errors pass through", () => {
  expect(vpnErrorMessage("plugin Demo failed its installed-file check: hash mismatch", translate))
    .toBe('plugins.integrityError:{"name":"Demo","reason":"hash mismatch"}');
  expect(vpnErrorMessage("other error", translate)).toBe("other error");
});
