import { expect, test } from "bun:test";
import { hyprlandLines } from "../src/hyprland";

test("only on Hyprland", () => {
  expect(hyprlandLines(null)).toBeNull();
  expect(hyprlandLines({ desktop: "kde", hyprlandLua: false })).toBeNull();
});

test("hyprland.conf syntax", () => {
  const lines = hyprlandLines({ desktop: "hyprland", hyprlandLua: false })!;
  expect(lines.env("all_proxy", "socks5h://127.0.0.1:1090")).toBe("env = all_proxy,socks5h://127.0.0.1:1090");
  expect(lines.start("protunel --autostart")).toBe("exec-once = protunel --autostart");
});

test("hyprland.lua syntax, with variables read by Lua", () => {
  const lines = hyprlandLines({ desktop: "hyprland", hyprlandLua: true })!;
  expect(lines.env("all_proxy", "socks5h://127.0.0.1:1090")).toBe('hl.env("all_proxy", "socks5h://127.0.0.1:1090")');
  expect(lines.env("SSH_AUTH_SOCK", "$XDG_RUNTIME_DIR/gcr/ssh")).toBe(
    'hl.env("SSH_AUTH_SOCK", os.getenv("XDG_RUNTIME_DIR") .. "/gcr/ssh")',
  );
  expect(lines.start("protunel --autostart")).toBe(
    'hl.on("hyprland.start", function() hl.exec_cmd("protunel --autostart") end)',
  );
});
