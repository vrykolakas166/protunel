# VPN plugins (plan)

Status: proposal, revised after review. Spike code: `spikes/ovpn-spike/`.
Fortinet status: sidecar v0.3.0 has a self-contained Linux release build with static OpenConnect v9.21 and a Windows build with patched OpenConnect v9.21; Windows packet traffic awaits integration verification (see `plugins/fortinet/README.md`).

## Goal

Form-only VPN plugins declare `configFields` without `import` or a parser. The Add VPN dialog collects those fields, stores non-secret configuration in the VPN row and secrets in the vault, and offers the same name-clash choices as profile import. For TLS gateways, a certificate that fails system trust prompts for its SHA-256 pin; a changed saved pin requires forgetting it before a fresh trust prompt. See [the protocol's server identity flow](vpn-plugin-protocol.md#64-server-identity).

The Fortinet manifest uses id `fortinet`, name `FortiGate SSL VPN`, and kind `vpn`. It has no `import` or parser. Its fields are `gateway` (required shared text, placeholder `vpn.example.com`), `port` (optional shared text, placeholder `443`), `username` (required personal text), `password` (optional personal secret password), and `serverCert` (optional shared text labeled “Server certificate pin”, placeholder `pin-sha256:...`). An empty password triggers a password prompt. Gateway challenges are relayed as an OTP prompt for token codes and a text prompt for other codes. Gateway split routes in `CISCO_SPLIT_INC` style become `network.routes`; gateway DNS servers and MTU become `network.dnsServers` and `network.mtu`.

protunel reads a VPN profile (first `.ovpn`, later Fortinet, GlobalProtect,
Check Point) and replaces the system VPN client. Several VPNs can be up at
once, overlapping subnets included. protunel keeps running without admin
rights and never touches system routes, DNS or firewall.

## What the spike proved

- OpenVPN 3 core built with `USE_TUN_BUILDER`: `tun_builder_establish()`
  returns an inherited socket instead of a tun device. No root, no tun.
- smoltcp (medium-ip) on the protunel side: ICMP and TCP to hosts behind the
  VPN, both "VPN as transport to an SSH bastion" and "VPN straight to internal
  hosts", two VPNs concurrently, an old `cipher AES-256-CBC` profile.
- A dial made before the VPN finished connecting lost its first SYN (620 ms
  instead of 60 ms): dials must wait for `connected` + `network`.

It did **not** prove bulk throughput, SAML logins, Windows, or reconnects.

## Architecture

A plugin is a separate process that speaks one VPN protocol and exchanges IP
packets. protunel owns everything else.

| Plugin | protunel |
|---|---|
| VPN protocol, login, reconnect inside its session | Netstack (smoltcp), router, rules, SOCKS, SSH |
| Reports addresses, routes, DNS servers **and domains**, MTU | Forms, prompts, auth webview, secret storage |
| Never opens windows, stores secrets or touches routes | Supervision, backoff, restart on crash |

Rejected: plugin-side netstack + SOCKS (kept only as an escape hatch for closed
binaries), WASM (VPN engines need real sockets, threads, OpenSSL), in-process
dynamic libraries (a crash takes the app down; ABI; licensing).

## Protocol v1

### Control channel: JSON lines on stdin/stdout

```
-> hello {minProtocol, maxProtocol}
<- hello {protocol, id, version, features}
-> start {config, secrets}
<- state {phase: connecting|connected|reconnecting|disconnected,
          error?: {code, message, retryable, interactive}}
<- prompt {id, fields:[{name, kind: password|otp|text|choice, label}]}
-> answer {id, values}
<- auth_webview {id, url, finish: {urlPrefix?|cookie?|header?|scheme?}}
-> auth_result {id, url?, cookies?, headers?}
<- session {token}          # RAM only, offered back on reconnect, never persisted
<- network {addresses, routes, excludedRoutes, dnsServers, dnsDomains, mtu}
<- stats {bytesIn, bytesOut}
<- log {level, message}
-> stop                      # or stdin EOF
```

- `interactive: true` errors (bad OTP, SAML expired) are never retried
  unattended: protunel asks the user. Unattended retries of a bad password lock
  directory accounts.
- `session.token` lets a brief drop reconnect without a new SAML login.
- `prompt`/`auth_webview` carry ids so answers cannot be crossed.
- Secrets travel only on stdin, never argv or environment.

### Data channel: IP packets

- Frame = big-endian `u16` length + one IP packet. Length 0 or above the MTU
  + 64 is a protocol error (the plugin is killed and restarted).
- Unix: fd 3, `SOCK_SEQPACKET`/stream socketpair. Windows: an overlapped named
  pipe with an owner-only DACL and `PIPE_REJECT_REMOTE_CLIENTS`, handle passed
  by value (no CRT fd numbers: Go and Rust plugins cannot use them).
- **No backpressure across the channel.** Both sides keep a bounded queue and
  tail-drop packets when it is full; the inner TCP slows down by itself. A
  blocked write must never stall the plugin's loop, or VPN keepalives die.

### Lifetime

- Linux: stdin EOF ends the plugin. Do not use `PR_SET_PDEATHSIG`: it fires
  when the spawning thread exits, and tokio retires worker threads.
- Windows: Job Object with kill-on-close, plus stdin EOF.

## Netstack (protunel side)

- One smoltcp interface per VPN; MTU from `network.mtu`, MSS clamped to
  `mtu - 40` (IPv4) / `mtu - 60` (IPv6).
- Dials wait for `state connected` + `network`. On VPN drop or a new address,
  every socket on that interface is aborted (no 60 s hang on SSH keepalive).
- Buffers by use: 512 KiB-1 MiB with window scaling for `via_vpn_id` SSH
  streams (SFTP), 64-128 KiB for router sockets, fast `TIME_WAIT` reaping.
- IPv4-only VPN: `AAAA` and IPv6 dials fail fast.
- **Gate before phase 1 ships:** 100 MB SFTP through a VPN at 100 ms RTT and
  1 % loss must reach at least 80 % of the system OpenVPN client. If smoltcp
  cannot, evaluate lwIP before going further.

## DNS and rules

- Plugins report `dnsDomains` (pushed `DOMAIN` / `DOMAIN-SEARCH`). protunel
  suggests wildcard rules for them (`*.corp.internal`) ahead of the CIDR rules
  suggested from routes.
- A name matched by a VPN's rule is resolved over that VPN's DNS servers (UDP,
  TCP fallback on truncation), then dialled by IP over that VPN. Never ask
  other VPNs (leaks names, breaks overlapping subnets); `rules.rs`
  `resolve_first` is skipped for VPN rules.
- Per-VPN DNS setting (spec 7.1): `auto` (default) uses the pushed servers,
  or the OS resolver when the VPN pushed none, as with `route-nopull` on the
  system client; `manual` uses servers the user enters, queried over the VPN;
  `vpn-only` fails closed when nothing was pushed. The connection always
  goes over the VPN, whichever resolver found the address.

## Secrets

Windows Credential Manager caps one secret at 2,560 bytes; an inline RSA key
plus `<tls-crypt>` exceeds it.

- Per VPN connection: one random 32-byte key in the vault, entry
  `vpn-<id>` (`src-tauri/src/vpn_secrets.rs`).
- Secret map (key, tls-crypt, passwords) encrypted with AES-256-GCM under
  that key, stored in SQLite table `vpn_secrets` (format 1, fresh 12-byte
  nonce per save). The VPN id is the associated data, so a row moved to
  another id does not open. A row without its vault key reports "import the
  profile again"; delete removes the row first, then the key.
- Config export seals it like tunnel secrets today.
- Profile parsing never follows file paths from an untrusted profile
  (`ca /etc/...`): referenced files are listed and read by protunel only after
  the user confirms them.

## Decisions (2026-12-09)

- Unsigned plugins run only in developer mode.
- A VPN is its own table, `vpn_connections`, not a kind of tunnel. The UI
  still lists VPNs beside tunnels, with their own icon.
- Simple mode has no VPN controls: the "Internal network" switch connects the
  VPNs that its tunnels and rules need, before those tunnels, and disconnects
  them when turned off. A VPN shows itself only for a prompt (OTP, password)
  or an error the app cannot recover from, worded "ask your administrator".

## Decisions (2026-12-09, after M1)

Credentials are issued per person (an OpenVPN profile with its own
certificate, a Check Point or Forti account, OTP), so an administrator cannot
hand them out. Each side brings its own part:

- The administrator shares what is the same for everyone: which plugin, the
  router rules, and the plugin's `scope: "shared"` config fields. A config
  export lists the plugins used and, per plugin, optionally ("include its
  settings and rules") each VPN as a skeleton: name, shared fields, rules.
  Never a secret, never a `personal` field, never a whole profile.
- Importing installs missing plugins from the library and creates each
  skeleton VPN, with its rules pointing at it, marked "needs your details".
- The person fills in their part through the plugin's UI, which protunel
  draws from the manifest: import their own profile into that VPN (`import`),
  the form from `configFields`, and `prompt` / `auth_webview` while
  connecting. No plugin draws its own UI.
- Simple mode keeps one switch. A VPN card lists the VPNs, with no on/off of
  their own: it shows a VPN only when it needs the person (profile, details,
  a prompt) or failed.
- Prompts are plugin-driven: a dialog appears only when the plugin sends
  `prompt`. An OpenVPN profile with an embedded certificate never prompts.

## Data model

- New table `vpn_connections` (id, plugin_id, name, config JSON, group,
  position). A VPN is not a tunnel: no user@host, TOFU, forwards, SFTP or PTY.
- `tunnels.via_vpn_id`: russh dials through that VPN's netstack. Wired into
  `connect_one` (VPN first, then the jump chain) and `resume.json`.
- Router rule action `vpn` with a VPN id.
- Simple mode: VPNs ride the "Internal network" switch, connected before the
  tunnels and rules that need them, hidden unless a prompt or fatal error needs
  the user.

## Distribution: online plugin library

Decided: every plugin, the official OpenVPN one included, is installed from an
online library. Nothing is bundled in the protunel installer. Anyone may submit
a plugin, through a reviewed pull request. Organizations may host their own
registry.

A plugin runs with the user's rights: it can read `~/.ssh`, `protunel.db` and
the vault entries. Every rule below exists because of that.

**Package (`.ptplugin`).** A zip holding `plugin.json`, the executables for
each platform, `SHA256SUMS` (every file in the package) and
`SHA256SUMS.minisig`, signed by the publisher's minisign key. Installs unpack
to `app_data_dir/plugins/<id>/<version>/`, written beside the old version and
switched atomically.

**Registry.** A separate repository, `protunel-plugins`, holds the listing.
Its CI builds `index.json` and signs it with the registry key (secret in the
repository, like `TAURI_SIGNING_PRIVATE_KEY`); the public key is compiled into
protunel. The index is published as a release asset, as `latest.json` is.
Each entry carries `id`, name, publisher, badge (`official` or `verified`),
the publisher's minisign public key, and per version: protocol range, minimum
protunel version, per platform `{url, sha256, size}`, and `manifest`, the
package's `plugin.json` copied unchanged. A `revoked` list names versions
protunel must disable at once (kill switch).

The listed manifest is what lets protunel show a plugin before it is
installed: its kind, the profile file types it opens (so a dropped file finds
its plugin), its form. After download, the package's `plugin.json` must equal
it, so what was shown is what gets installed. Hosts read it as raw JSON and
ignore fields they do not know, so manifests can grow without breaking older
hosts. The index requires `expires` (45 days after `generatedAt`); the
registry re-signs weekly, and protunel refuses an expired index or one without `expires`, so a stale
copy cannot hide a revocation for long.

**Adding a VPN.** The + button offers "SSH tunnel" or "VPN…". The VPN dialog
lists every VPN plugin in the library, installed or not; one not installed is
installed ("Install and continue") and then imports a profile in the same
step. Dropping a profile file on the main window picks the plugin by file
type (asked when several match). Settings › Plugins only manages plugins.

**Two signatures.** The publisher's key signs the package; it is pinned per
`id` on first install, and an update signed by another key is refused. The
registry key signs the index, which is what admits a plugin to the library
and vouches for its hash. Official plugins are signed by protunel's own keys
on both layers.

**Submission.** A publisher opens a pull request adding an entry (manifest
plus release URLs). CI downloads each package, checks hashes and the
signature, and runs `protunel-plugin-test`. A maintainer reviews it; on merge,
CI rebuilds and signs the index.

**In the app.** Settings › Plugins has Library, Installed and Updates.
Install downloads over HTTPS, checks the size and sha256 from the signed
index, then the publisher signature, then unpacks. Update checks run with the
app's own update check (`updates.rs`, every 6 h). A new version is used from
the next connection; running VPNs keep the old one, which is deleted once no
session uses it. A revoked version stops its VPNs and is disabled.

**Private registries.** Settings and the config bundle hold a list of
registries, each with its URL and its pinned index key. An administrator
hands a private registry to testers through an exported config, the same way
as tunnels. Entries from a private registry are labelled with its name.
An `id` already installed from one registry is never replaced from another.

**Config import.** Each exported VPN records its plugin `id`, version and
registry. Importing a config with a missing plugin offers to install it from
that registry (Simple mode installs it as part of the import). A VPN whose
plugin is absent is kept and shown as "plugin missing".

**Offline.** "Install from file" takes a `.ptplugin` and applies the same
publisher signature check, pinning the key on first install.

**Developer mode** ("load plugin from folder", debug builds or
`PROTUNEL_DEVTOOLS=1`) is the only way to run an unsigned plugin, with a live
log.

**Spawn hardening** is unchanged: scrubbed environment and cwd, Linux
`NO_NEW_PRIVS` (Landlock later), Windows Job Object. Windows deviation:
std's `CreateProcess` has no handle list, so the pipe's client end is made
inheritable only for the spawn, under a lock (`vpn/process.rs` `win`).

**Licensing and signing of the OpenVPN plugin.** openvpn3 is used under
MPL-2.0. The plugin's Windows executables should be Authenticode-signed so
Defender does not quarantine them; there is no certificate yet, so 0.2.0
ships them unsigned (the package itself is minisign-signed).

## Developer story

- Protocol spec + JSON schemas (`plugin.json`, every message).
- One Rust crate `protunel-plugin` (handshake, framing, queues). Other
  languages implement ~100 lines from the spec; no C++/Go SDKs for now.
- `protunel-plugin-test`: conformance CLI (handshake, ping, TCP, throughput,
  stop, reconnect) usable in a plugin's CI.
- Developer mode loader with live log.

## Phases

1. **Core + OpenVPN.** Protocol v1 draft, `protunel-plugin` crate, netstack
   with tokio adapter, OpenVPN plugin, `.ovpn` import, secret store,
   `via_vpn_id`, router `vpn` action, DNS over VPN, conformance CLI,
   throughput gate. The plugin library (registry repository, signed index,
   Settings › Plugins, install from file) ships in this phase too, because
   it is the only way to get the OpenVPN plugin.
2. **Second engine before freezing v1.** openconnect plugin (Fortinet,
   GlobalProtect) with the auth webview and session tokens. Freeze protocol v1.
3. **Third parties.** Open submissions to the library, private registries,
   developer mode, Check Point (snx-rs).

## Phase 1 work items

| # | Item | Depends on | Delegate | Status |
|---|---|---|---|---|
| W1 | Protocol v1 spec + JSON schemas (`docs/vpn-plugin-protocol.md`) | - | agy, carbon-medium | reviewed: host `hello.features` and feature-gated message types, connect/input timeouts, per-VPN DNS setting, manifest `parser`, config compatibility rule; `auth_webview` provisional until phase 2. Schemas valid, all 17 spec examples validate |
| W2 | `crates/protunel-plugin`: frame codec, bounded tail-drop queue, message types, tests | W1 draft | agy, carbon-medium | follows the reviewed W1 spec (host features, `Negotiated` active features, manifest `parser`); 28 tests pass (25 without `tokio`) |
| W3 | smoltcp to tokio `AsyncRead`/`AsyncWrite` adapter + interface driver | - | agy, carbon-medium | draft in `crates/protunel-netstack`, 6 tests pass |
| W4 | `.ovpn` parser: remote/proto/routes/inline blocks, list (never read) external paths, tests | - | agy, neon-medium | draft in `crates/ovpn-profile`, 11 tests pass, checked on two real profiles |
| W5 | Spike: bulk throughput mode (download N MB through the VPN, report Mbit/s) | - | agy, neon-medium | done. Gate passed on 2026-12-09 (real site VPN, 100 MiB random file): spike averaged 8.13 Mbit/s (8.31, 8.19, 7.88), system OpenVPN averaged 8.6 Mbit/s (8.44, 8.64, 8.68), so the spike reached 94%. In 2 of 3 runs the first SYN after CONNECTED was lost (1 s retransmit) |
| W6 | Sidecar: wire the log callback to stderr, wait-for-connected | - | agy, neon-medium | done; logging and SIGTERM checked on a real VPN |
| W7 | Secret store (vault key + AES-GCM in SQLite) | W4 | Claude (touches `secrets.rs`, `db.rs`) | done: `vpn_secrets.rs` + `vpn_secrets` table, 10 unit tests, real OS vault test (ignored) passes on Linux; Windows not run yet. Config export sealing is left to W8 |
| W8 | Integration: `vpn_connections`, `via_vpn_id`, router action, UI | W1-W7 | Claude | not started |
| T1 | OpenVPN sidecar on protocol v1 (`plugins/openvpn/sidecar`, C++, openvpn3) | W1, W2 | agy, neon-medium | builds; conformance 16/16 on a real site VPN. Fixed: `PacketChannel::stop` skipped `join` after a pump error (abort). Open: the first packet sent between `connected` and about 1 s later is lost (TCP connects in ~1.05 s instead of ~55 ms); not inside the sidecar's queues, likely the data channel or the server; still to compare with the system client |
| T2 | `crates/protunel-ovpn-parse`: `--parse` executable for the OpenVPN plugin | W1, W4 | agy, neon-medium (Sonnet run died at 0% quota) | 7 tests pass; config key `publicProfile`, shared with the sidecar |
| T3 | `crates/protunel-plugin-test`: conformance CLI | W1-W3 | agy, neon-medium | 14 tests pass with a fake plugin; fixed: `stop` is sent before the packet channel closes |
| T4 | `crates/protunel-plugin-registry`: index and package verification, version selection, revocation, install, key pinning | W1, W2 | agy, neon-medium | 15 tests pass; checked against the live signed index and a package made by `registry.py pack` |
| T5 | `.github/workflows/openvpn-plugin.yml`: build the Linux sidecar and parser, run `protunel-plugin-test parse`, pack and sign the `.ptplugin` | T1-T3 | agy, neon-medium | not run yet: needs secrets `OFFICIAL_PUBLISHER_KEY` (+ `_PASSWORD`) |

agy output is a draft: Claude reviews, builds and tests it before it lands.

## Phase 1 completion (2026-12-09)

- The OpenVPN sidecar runs its own tun client (`OPENVPN_EXTERNAL_TUN_FACTORY`,
  `ExternTunClient` in `ovpn_client.cpp`) on every platform: no socketpair,
  packets go between OpenVPN's io_context and the host packet channel
  (`packet_channel.cpp`, asio over fd 3 or the Windows pipe handle).
  Conformance 16/16 on a real VPN after the change.
- Windows: control channel over stdin/stdout handles, `--packet-handle`,
  MSVC build with vcpkg `x64-windows-static` (`sidecar/vcpkg.json`) in
  `openvpn-plugin.yml`; host spawn with a named pipe and a Job Object.
- Linux package links OpenSSL and lz4 statically (CI fails otherwise).
- First SYN after `connected` no longer costs a 1 s retransmit: the
  netstack starts a second attempt after 300 ms.
- A VPN's own subnet (from its assigned addresses) routes through it with no
  rule; app log at `logs/protunel.log`.
