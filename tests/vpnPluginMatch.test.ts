import { expect, test } from "bun:test";
import type { PluginInfo } from "../src/types";
import { matchingVpnPlugins, profileFileName } from "../src/vpnPluginMatch";

const plugin = (id: string, kind: string, extensions: string[], installed: string | null = null) =>
  ({ id, kind, extensions, installed }) as PluginInfo;

test("matches declared VPN profile extensions for installed and library plugins", () => {
  const plugins = [
    plugin("installed", "vpn", ["ovpn"], "1.0"),
    plugin("library", "vpn", ["ovpn"]),
    plugin("other-kind", "tool", ["ovpn"]),
    plugin("other-extension", "vpn", ["conf"]),
  ];
  expect(matchingVpnPlugins("C:\\fake\\demo.OVPN", plugins).map((p) => p.id)).toEqual(["installed", "library"]);
  expect(matchingVpnPlugins("/fake/demo.txt", plugins)).toEqual([]);
  expect(matchingVpnPlugins("/fake/.ovpn", plugins)).toEqual([]);
  expect(profileFileName("C:\\fake\\demo.ovpn")).toBe("demo.ovpn");
});
