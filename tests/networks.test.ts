import { expect, test } from "bun:test";
import { NAMES_MANAGED, networksById, networksOf, splitNetworks } from "../src/networks";
import type { NetworkEntry } from "../src/types";

test("networks are split on anything people put between them, each once", () => {
  expect(splitNetworks(" 10.0.0.0/8, corp.example\n10.0.0.0/8;git.example ")).toEqual(["10.0.0.0/8", "corp.example", "git.example"]);
  expect(splitNetworks(" \n")).toEqual([]);
});

test("each connection gets its own networks", () => {
  const entries: NetworkEntry[] = [
    { network: "10.0.0.0/8", route: { kind: "tunnel", id: "a" } },
    { network: "corp.example", route: { kind: "vpn", id: "a" } },
    { network: "files.corp.example", route: { kind: "direct" } },
    { network: "10.1.0.0/16", route: { kind: "tunnel", id: "b" } },
  ];
  expect(networksOf(entries, { kind: "tunnel", id: "a" })).toEqual(["10.0.0.0/8"]);
  expect(networksOf(entries, { kind: "direct" })).toEqual(["files.corp.example"]);
  expect(networksById(entries).b).toEqual(["10.1.0.0/16"]);
});

test("the service still words an administrator's DNS rules the way the page looks for", async () => {
  expect(await Bun.file("crates/protunel-tun/src/helper/names.rs").text()).toContain(NAMES_MANAGED);
});
