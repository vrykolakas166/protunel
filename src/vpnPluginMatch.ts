import type { PluginInfo } from "./types";

export function profileFileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

export function matchingVpnPlugins(path: string, plugins: PluginInfo[]): PluginInfo[] {
  const name = profileFileName(path);
  const dot = name.lastIndexOf(".");
  if (dot <= 0 || dot === name.length - 1) return [];
  const extension = name.slice(dot + 1).toLowerCase();
  return plugins.filter((plugin) => plugin.kind === "vpn" && plugin.extensions.includes(extension));
}
