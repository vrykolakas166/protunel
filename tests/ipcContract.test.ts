import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";

const rustPath = new URL("../src-tauri/src/lib.rs", import.meta.url);
const apiPath = new URL("../src/api.ts", import.meta.url);

function registeredCommands(source: string): Set<string> {
  const handler = source.match(/\bgenerate_handler!\s*\[([\s\S]*?)\]/);
  if (!handler) throw new Error("Cannot find generate_handler![...] in src-tauri/src/lib.rs");

  const commands = new Set<string>();
  for (const entry of handler[1].replace(/\/\/[^\n]*/g, "").split(",")) {
    const path = entry.trim();
    if (!path) continue;
    if (!/^(?:[a-z_][a-z_0-9]*::)*[a-z_][a-z_0-9]*$/.test(path)) {
      throw new Error(`Cannot parse registered command: ${path}`);
    }
    const name = path.split("::").at(-1)!;
    if (commands.has(name)) throw new Error(`Duplicate registered command: ${name}`);
    commands.add(name);
  }
  return commands;
}

function invokedCommands(source: string): Set<string> {
  const commands = new Set<string>();
  for (const match of source.matchAll(/\binvoke\b/g)) {
    let position = match.index + match[0].length;
    const space = () => { while (/\s/.test(source[position] ?? "")) position++; };
    space();
    if (source[position] === "<") {
      let depth = 0;
      do {
        if (source[position] === "<") depth++;
        if (source[position] === ">") depth--;
        position++;
      } while (depth > 0 && position < source.length);
      if (depth !== 0) throw new Error("Unclosed invoke type argument in src/api.ts");
      space();
    }
    if (source[position] !== "(") continue;
    position++;
    space();
    const quote = source[position];
    if (quote !== '"' && quote !== "'") {
      const line = source.slice(0, match.index).split("\n").length;
      throw new Error(`invoke command must be a string literal at line ${line}`);
    }
    const end = source.indexOf(quote, position + 1);
    if (end < 0) throw new Error("Unclosed invoke command string in src/api.ts");
    commands.add(source.slice(position + 1, end));
  }
  return commands;
}

function drift(registered: Set<string>, invoked: Set<string>): string[] {
  // Tauri camel-cases Rust argument keys, but command names stay snake_case.
  return [
    ...[...registered].filter((name) => !invoked.has(name)).map((name) => `registered but not invoked: ${name}`),
    ...[...invoked].filter((name) => !registered.has(name)).map((name) => `invoked but not registered: ${name}`),
  ].sort();
}

describe("Tauri IPC command contract", () => {
  test("Rust registrations match src/api.ts invocations", () => {
    expect(drift(
      registeredCommands(readFileSync(rustPath, "utf8")),
      invokedCommands(readFileSync(apiPath, "utf8")),
    )).toEqual([]);
  });

  test("detects missing commands in either direction and rejects camelCase command names", () => {
    const registered = registeredCommands("generate_handler![commands::list_tunnels, commands::add_tunnel]");
    const invoked = invokedCommands('invoke<Tunnel[]>("listTunnels"); invoke("delete_tunnel");');
    expect(drift(registered, invoked)).toEqual([
      "invoked but not registered: delete_tunnel",
      "invoked but not registered: listTunnels",
      "registered but not invoked: add_tunnel",
      "registered but not invoked: list_tunnels",
    ]);
  });
});
