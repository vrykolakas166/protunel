import { describe, expect, test } from "bun:test";
import { verdict } from "../src/components/simple/verdict";
import { adminReport, classifyError, openNetworks, routedTunnels, serverHealth, simpleState, switchVpns, vpnHealth } from "../src/simpleMode";
import type { RouterConfig, RouterRule, Tunnel, VpnConnection } from "../src/types";

describe("classifyError", () => {
  test.each([
    ["password authentication failed: simulated", "auth"],
    ["authentication failed", "auth"],
    ["no password stored for this tunnel", "auth"],
    ["Unknown server key", "hostKey"],
    ["failed to connect to 10.0.0.1:22: Connection timed out (os error 110)", "unreachable"],
    ["Connection refused (os error 111)", "unreachable"],
    ["failed to lookup address information: Name or service not known", "unreachable"],
    ["something else entirely", "other"],
  ])("%s → %s", (message, expected) => expect(classifyError(message)).toBe(expected));
});

const tunnel = (id: string, jumpTunnelId: string | null = null): Tunnel => ({
  id,
  name: id,
  host: `${id}.example`,
  port: 22,
  username: "u",
  auth: { type: "password" } as Tunnel["auth"],
  localSocksPort: 1080,
  autoConnect: false,
  forwards: [],
  jumpTunnelId,
  socksEnabled: true,
});

const rule = (target: string, enabled = true): RouterRule => ({
  id: `r-${target}`,
  position: 0,
  enabled,
  kind: "domain" as RouterRule["kind"],
  pattern: "*.internal",
  port: null,
  action: "tunnel",
  targetTunnelId: target,
});

const config = (defaultTunnelId: string | null): RouterConfig => ({
  enabled: true,
  port: 1090,
  defaultAction: defaultTunnelId ? "tunnel" : "direct",
  defaultTunnelId,
  setSystemProxy: true,
  connectVpnsOnStart: false,
  alwaysOn: false,
  bypassList: "",
  resolveForIpRules: false,
});

describe("routedTunnels", () => {
  const all = [tunnel("bastion"), tunnel("app", "bastion"), tunnel("db"), tunnel("shell")];

  test("no tunnel rules: none, since the switch connects none", () => expect(routedTunnels(all, [], config(null))).toEqual([]));
  test("rule targets plus the hop they jump through, in list order", () =>
    expect(routedTunnels(all, [rule("app")], config(null)).map((t) => t.id)).toEqual(["bastion", "app"]));
  test("default tunnel counts; disabled rules don't", () =>
    expect(routedTunnels(all, [rule("shell", false)], config("db")).map((t) => t.id)).toEqual(["db"]));
  test("a jump cycle terminates", () => {
    const cyclic = [tunnel("a", "b"), tunnel("b", "a")];
    expect(routedTunnels(cyclic, [rule("a")], config(null)).map((t) => t.id)).toEqual(["a", "b"]);
  });
});

describe("without tunnels the switch stands for the VPNs", () => {
  const vpn = (id: string, ready = true) => ({ id, ready }) as VpnConnection;
  const toVpn = (id: string) => ({ ...rule("x"), action: "vpn", targetTunnelId: null, targetVpnId: id }) as RouterRule;
  const ids = (list: VpnConnection[]) => list.map((v) => v.id);
  const all = [vpn("a"), vpn("b"), vpn("new", false)];

  test("those that networks lead to, else all that are ready", () => {
    expect(ids(switchVpns(all, [toVpn("a")], config(null)))).toEqual(["a"]);
    expect(ids(switchVpns(all, [], config(null)))).toEqual(["a", "b"]);
  });
  test("none once a network leads to a tunnel", () => {
    expect(switchVpns(all, [toVpn("a"), rule("app")], config(null))).toEqual([]);
    expect(switchVpns(all, [], config("db"))).toEqual([]);
  });
  test("one that ended by itself is not waited for", () => {
    expect([undefined, "connecting", "connected", "error", "disconnected"].map((s) => vpnHealth(s as never))).toEqual(["waiting", "waiting", "ok", "bad", "bad"]);
  });
});

import { plainSshError } from "../src/simpleMode";

describe("plainSshError", () => {
  test("sign-in and unreachable errors get plain words", () => {
    expect(plainSshError("Authentication failed: invalid password")).toContain("Sign-in failed");
    expect(plainSshError("Connection refused (os error 111)")).toContain("Can't reach the server");
  });
  test("anything else is left to the raw text", () => {
    expect(plainSshError("channel closed")).toBeNull();
  });
});

describe("the one state the window shows", () => {
  test("a server retried for ever is a problem, a single drop is not", () => {
    const retrying = (n: number) => ({ status: "reconnecting" as const, message: `attempt ${n}: Connection timed out` });
    expect(serverHealth(undefined, false)).toBe("waiting");
    expect(serverHealth({ status: "connecting", message: null }, false)).toBe("waiting");
    expect(serverHealth(retrying(1), false)).toBe("waiting");
    expect(serverHealth(retrying(2), false)).toBe("bad");
    expect(serverHealth(retrying(12), false)).toBe("bad");
    expect(serverHealth({ status: "error", message: "authentication failed" }, false)).toBe("bad");
    expect(serverHealth({ status: "reconnecting", message: null }, true)).toBe("bad");
    // The new key was accepted: the old warning says nothing any more.
    expect(serverHealth({ status: "connected", message: null }, true)).toBe("ok");
  });

  test("Rust still words a retry the way serverHealth reads it", async () => {
    expect(await Bun.file("src-tauri/src/ssh/mod.rs").text()).toContain('"attempt {attempt}: {}"');
  });

  test.each([
    [false, true, ["bad"], "off"],
    [true, true, ["ok", "ok"], "ready"],
    [true, true, ["ok", "waiting"], "connecting"],
    [true, true, [], "down"],
    [true, true, ["waiting", "waiting"], "connecting"],
    [true, true, ["ok", "bad"], "partly"],
    [true, true, ["waiting", "bad"], "partly"],
    [true, true, ["bad", "bad"], "down"],
    // Every server is up, but no program is pointed at them.
    [true, false, ["ok"], "down"],
  ] as const)("on=%p reaches=%p %p: %s", (on, reaches, servers, expected) => {
    expect(simpleState(on, reaches, [...servers])).toBe(expected);
  });

  test("lists what is switched on, each address once", () => {
    const r = (pattern: string, action: RouterRule["action"], more: Partial<RouterRule> = {}) =>
      ({ id: pattern, position: 0, enabled: true, kind: "hostWildcard", pattern, port: null, action, targetTunnelId: null, targetVpnId: null, ...more }) as RouterRule;
    const rules = [
      r("*.corp.example", "tunnel"),
      r("corp.example", "tunnel"),
      r("10.0.0.0/8", "vpn", { kind: "ipCidr", targetVpnId: "v" }),
      r("public.example", "direct"),
      r("off.example", "tunnel", { enabled: false }),
      r("^db", "tunnel", { kind: "hostRegex" }),
    ];
    const vpn = (manualOn: boolean) => [{ id: "v", manualOn }] as never;
    expect(openNetworks(rules, true, vpn(true))).toEqual(["corp.example", "10.0.0.0/8"]);
    expect(openNetworks(rules, true, vpn(false))).toEqual(["corp.example"]);
    expect(openNetworks(rules, false, vpn(true))).toEqual(["10.0.0.0/8"]);
  });

  test("the details for the administrator hold the raw error", () => {
    const text = adminReport({ version: "1.0.0", state: "down", servers: [{ tunnel: tunnel("gate"), health: "bad", message: "authentication failed" }], router: null, card: null, open: ["corp.example"] });
    expect(text).toContain("gate (u@gate.example:22): bad, authentication failed");
    expect(text).toContain("Opens: corp.example");
    expect(text).not.toContain("null");
  });
});

test("an address check says whose problem it is", () => {
  const base = { host: "h", port: 443, action: "tunnel", connection: "Gate", connectionId: "a", reached: false, message: null } as const;
  const key = (r: object, vpns: { id: string; manualOn: boolean }[] = [], bad: string[] = []) => verdict({ ...base, ...r } as never, vpns, bad).key;
  expect(key({ reached: true })).toBe("opens");
  expect(key({})).toBe("silent");
  expect(key({}, [], ["a"])).toBe("serverDown");
  expect(key({ action: "vpn" }, [{ id: "a", manualOn: false }])).toBe("vpnOff");
  expect(key({ action: "direct", connection: null, connectionId: null, reached: true })).toBe("outside");
  expect(key({ action: "direct", connection: null, connectionId: null })).toBe("unknown");
  expect(key({ action: "block", connection: null })).toBe("blocked");
});
