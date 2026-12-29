#!/usr/bin/env node
// Builds what All apps (docs/tun-mode.md) needs next to protunel and puts it in
// src-tauri/resources: the network helper, the engine (hev-socks5-tunnel, on
// Windows with one file replaced), their licences, and on Windows wintun.dll as
// its authors publish it. Runs before `vite`, not from
// src-tauri/build.rs: a nested `cargo build` there would wait on the outer one.
//
// On Linux the engine needs gcc, make and tar. On Windows it needs Visual Studio's C++ tools, Git, and clang, llvm-ar and make.
// Set LLVM_BIN when they are not on PATH. A dev run goes on without the engine;
// a release build does not.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { delimiter, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const windows = process.platform === "win32";
if (!windows && process.platform !== "linux") {
  console.log("tun: skipped (Windows and Linux only)");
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

const system32 = windows && join(process.env.SystemRoot, "System32");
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
  execFileSync(windows ? join(system32, "tar.exe") : "tar", ["-xf", file, "-C", work], { stdio: "inherit" });
}

/** Replaces the file rather than writing into one that may be running. */
function program(from, to) {
  rmSync(to, { force: true });
  copyFileSync(from, to);
  chmodSync(to, 0o755);
}

function buildHelper() {
  execFileSync("cargo", ["build", "--release", "--locked", "--features", "helper"], { cwd: crate, stdio: "inherit" });
  const release = join(crate, "target", "release");
  if (windows) copyFileSync(join(release, "protunel-network-service.exe"), join(resources, "protunel-network-service.exe"));
  else {
    program(join(release, "protunel-network-service"), join(resources, "protunel-network-helper"));
    program(join(release, "protunel-network-approve"), join(resources, "protunel-network-approve"));
  }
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

const licenses = (list) =>
  writeFileSync(
    join(work, "tun-licenses.txt"),
    list.map(([what, file]) => `${what}\n${"=".repeat(what.length)}\n\n${readFileSync(join(work, file), "utf8").trim()}\n`).join("\n\n"),
  );
const engineLicenses = (name, note) => [
  [`hev-socks5-tunnel ${HEV.version}${note}`, join(name, "LICENSE")],
  ["hev-task-system", join(name, "third-part", "hev-task-system", "LICENSE")],
  ["lwIP", join(name, "third-part", "lwip", "LICENSE")],
  ["libyaml", join(name, "third-part", "yaml", "LICENSE")],
];

/** The engine as its authors publish it, started by a small program of ours. */
async function buildLinuxEngine() {
  const main = join(crate, "engine", "main-linux.c");
  const stamp = sha256(Buffer.concat([readFileSync(main), readFileSync(fileURLToPath(import.meta.url))]));
  const stampFile = join(work, "engine.stamp");
  const built = join(work, "protunel-tun-engine");
  if (!existsSync(built) || !existsSync(stampFile) || readFileSync(stampFile, "utf8") !== stamp) {
    const name = `hev-socks5-tunnel-${HEV.version}`;
    await fetchArchive(`${name}.tar.xz`, `https://github.com/heiher/hev-socks5-tunnel/releases/download/${HEV.version}/${name}.tar.xz`, HEV.sha256);
    const source = join(work, name);
    execFileSync("make", ["-C", source, "-j4", "static"], { stdio: ["ignore", "ignore", "inherit"] });
    const libs = ["yaml", "lwip", "hev-task-system"].map((l) => `-L${join(source, "third-part", l, "bin")}`);
    execFileSync(
      "gcc",
      ["-O2", "-Wall", "-Werror", "-D_FORTIFY_SOURCE=2", "-fstack-protector-strong", "-fPIE", "-pie", "-Wl,-z,relro,-z,now", "-s",
        `-I${join(source, "src")}`, main, join(source, "bin", "libhev-socks5-tunnel.a"),
        ...libs, "-lyaml", "-llwip", "-lhev-task-system", "-lpthread", "-o", built],
      { stdio: "inherit" },
    );
    licenses(engineLicenses(name, ""));
    writeFileSync(stampFile, stamp);
  }
  program(built, join(resources, "protunel-tun-engine"));
  copyFileSync(join(work, "tun-licenses.txt"), join(resources, "tun-licenses.txt"));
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
    licenses([
      ...engineLicenses(name, ", with src/hev-tunnel-windows.c replaced"),
      [`Wintun ${WINTUN.version} (wintun.dll)`, join("wintun", "LICENSE.txt")],
    ]);
    writeFileSync(stampFile, stamp);
  }
  copyFileSync(built, target);
  copyFileSync(join(work, "tun-licenses.txt"), join(resources, "tun-licenses.txt"));
}

if (windows) {
  await fetchArchive(`wintun-${WINTUN.version}.zip`, `https://www.wintun.net/builds/wintun-${WINTUN.version}.zip`, WINTUN.sha256);
  copyFileSync(join(work, "wintun", "bin", "amd64", "wintun.dll"), join(resources, "wintun.dll"));
}
buildHelper();
try {
  await (windows ? buildEngine() : buildLinuxEngine());
} catch (e) {
  if (!dev) throw e;
  console.warn(`tun: no engine, so All apps will not start in this run: ${e.message}`);
}
console.log("tun: ready in src-tauri/resources");
