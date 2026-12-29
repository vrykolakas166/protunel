import type { PlatformStatus } from "./types";

/**
 * Lines to paste into Hyprland's own config. Since 0.55 that is
 * `hyprland.lua`; an older `hyprland.conf` is ignored once the Lua file exists,
 * and neither understands the other's syntax.
 */
export interface HyprlandLines {
  file: string;
  /** How the lines start, to tell them from shell commands beside them. */
  starts: string;
  env: (name: string, value: string) => string;
  /** Runs a command once, when Hyprland starts. */
  start: (command: string) => string;
}

const conf: HyprlandLines = {
  file: "~/.config/hypr/hyprland.conf",
  starts: "exec-once / env",
  env: (name, value) => `env = ${name},${value}`,
  start: (command) => `exec-once = ${command}`,
};

const lua: HyprlandLines = {
  file: "~/.config/hypr/hyprland.lua",
  starts: "hl.on / hl.env",
  // Lua does not expand variables in a string.
  env: (name, value) => {
    const [, variable, rest] = /^\$(\w+)(.*)$/.exec(value) ?? [];
    return variable
      ? `hl.env("${name}", os.getenv("${variable}") .. ${JSON.stringify(rest)})`
      : `hl.env("${name}", ${JSON.stringify(value)})`;
  },
  start: (command) => `hl.on("hyprland.start", function() hl.exec_cmd(${JSON.stringify(command)}) end)`,
};

/** What replaces the autostart entry, which Hyprland ignores. */
export interface HyprlandLaunch {
  file: string;
  line: string;
}

/** Null on any other desktop. */
export const hyprlandLines = (status: Pick<PlatformStatus, "desktop" | "hyprlandLua"> | null): HyprlandLines | null =>
  status?.desktop.includes("hyprland") ? (status.hyprlandLua ? lua : conf) : null;
