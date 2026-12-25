#!/usr/bin/env node
// Builds what All apps (docs/tun-mode.md) needs next to protunel on Windows and
// puts it in src-tauri/resources: the network helper, the engine
// (hev-socks5-tunnel with one file replaced), wintun.dll as its
// authors publish it, and their licences. Runs before `vite`, not from
// src-tauri/build.rs: a nested `cargo build` there would wait on the outer one.
//
// The engine needs Visual Studio's C++ tools, Git, and clang, llvm-ar and make.
// Set LLVM_BIN when they are not on PATH. A dev run goes on without the engine;
// a release build does not.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { delimiter, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

if (process.platform !== "win32") {
  console.log("tun: skipped (Windows-only)");
  process.exit(0);
}

const HEV = {
  version: "2.21.0",
  sha256: "c44024187f71ddcda046e719aae4176db53838601c0b76e92457046ef56c59fc",
};
const WINTUN = {
  version: "0.14.1",
  sha256: "07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51",
};

const dev = process.argv[2] === "dev";
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const crate = join(root, "crates", "protunel-tun");
const work = join(crate, "target", "bundle");
const resources = join(root, "src-tauri", "resources");
mkdirSync(work, { recursive: true });
mkdirSync(resources, { recursive: true });

const system32 = join(process.env.SystemRoot, "System32");
const sha256 = (data) => createHash("sha256").update(data).digest("hex");

/** Downloads into `work` once, and unpacks it only after checking it. */
async function fetchArchive(name, url, expected) {
  const file = join(work, name);
  if (!existsSync(file) || sha256(readFileSync(file)) !== expected) {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`${url}: HTTP ${response.status}`);
    const data = Buffer.from(await response.arrayBuffer());
    if (sha256(data) !== expected) throw new Error(`${url}: SHA-256 does not match`);
    writeFileSync(file, data);
  }
  execFileSync(join(system32, "tar.exe"), ["-xf", file, "-C", work], { stdio: "inherit" });
}

function buildHelper() {
  execFileSync("cargo", ["build", "--release", "--locked", "--features", "helper"], { cwd: crate, stdio: "inherit" });
  copyFileSync(join(crate, "target", "release", "protunel-network-service.exe"), join(resources, "protunel-network-service.exe"));
}

function findTools() {
  const dirs = [process.env.LLVM_BIN, ...process.env.PATH.split(delimiter), "C:\\Program Files\\LLVM\\bin"].filter(Boolean);
  const find = (...names) => {
    for (const name of names) for (const dir of dirs) if (existsSync(join(dir, `${name}.exe`))) return join(dir, `${name}.exe`);
    throw new Error(`${names[0]} not found; set LLVM_BIN to a folder with clang, llvm-ar and make`);
  };
  const vswhere = join(process.env["ProgramFiles(x86)"], "Microsoft Visual Studio", "Installer", "vswhere.exe");
  const vs = execFileSync(vswhere, [
    "-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath",
  ]).toString().trim();
  if (!vs) throw new Error("Visual Studio's C++ tools not found");
  return {
    clang: dirname(find("clang")),
    ar: dirname(find("llvm-ar")),
    make: find("make", "gmake", "mingw32-make"),
    vcvars: join(vs, "VC", "Auxiliary", "Build", "vcvars64.bat"),
    // A POSIX shell for the Makefile. Last on PATH: it has a `link` of its own.
    sh: join(process.env.ProgramFiles, "Git", "usr", "bin"),
  };
}

async function buildEngine() {
  const patch = join(crate, "engine", "hev-tunnel-windows.c");
  const stamp = sha256(Buffer.concat([readFileSync(patch), readFileSync(fileURLToPath(import.meta.url))]));
  const stampFile = join(work, "engine.stamp");
  const target = join(resources, "protunel-tun-engine.exe");
  const built = join(work, "protunel-tun-engine.exe");
  if (!existsSync(built) || !existsSync(stampFile) || readFileSync(stampFile, "utf8") !== stamp) {
    const tools = findTools();
    const name = `hev-socks5-tunnel-${HEV.version}`;
    await fetchArchive(`${name}.tar.xz`, `https://github.com/heiher/hev-socks5-tunnel/releases/download/${HEV.version}/${name}.tar.xz`, HEV.sha256);
    copyFileSync(patch, join(work, name, "src", "hev-tunnel-windows.c"));
    // A file, not `cmd /c "..."`: nested quotes do not survive the trip.
    const script = join(work, "make.cmd");
    writeFileSync(
      script,
      [
        "@echo off",
        `call "${tools.vcvars}" >nul || exit /b 1`,
        `set "PATH=${tools.clang};${tools.ar};%PATH%;${tools.sh}"`,
        `cd /d "${join(work, name)}" || exit /b 1`,
        `"${tools.make}" -j8 ARCH=x64 SHELL=sh.exe`,
      ].join("\r\n"),
    );
    execFileSync(join(system32, "cmd.exe"), ["/d", "/c", script], { stdio: "inherit" });
    copyFileSync(join(work, name, "bin", "hev-socks5-tunnel.exe"), built);
    const licenses = [
      [`hev-socks5-tunnel ${HEV.version}, with src/hev-tunnel-windows.c replaced`, join(name, "LICENSE")],
      ["hev-task-system", join(name, "third-part", "hev-task-system", "LICENSE")],
      ["lwIP", join(name, "third-part", "lwip", "LICENSE")],
      ["libyaml", join(name, "third-part", "yaml", "LICENSE")],
      [`Wintun ${WINTUN.version} (wintun.dll)`, join("wintun", "LICENSE.txt")],
    ];
    writeFileSync(
      join(work, "tun-licenses.txt"),
      licenses.map(([what, file]) => `${what}\n${"=".repeat(what.length)}\n\n${readFileSync(join(work, file), "utf8").trim()}\n`).join("\n\n"),
    );
    writeFileSync(stampFile, stamp);
  }
  copyFileSync(built, target);
  copyFileSync(join(work, "tun-licenses.txt"), join(resources, "tun-licenses.txt"));
}

await fetchArchive(`wintun-${WINTUN.version}.zip`, `https://www.wintun.net/builds/wintun-${WINTUN.version}.zip`, WINTUN.sha256);
copyFileSync(join(work, "wintun", "bin", "amd64", "wintun.dll"), join(resources, "wintun.dll"));
buildHelper();
try {
  await buildEngine();
} catch (e) {
  if (!dev) throw e;
  console.warn(`tun: no engine, so All apps will not start in this run: ${e.message}`);
}
console.log("tun: ready in src-tauri/resources");
