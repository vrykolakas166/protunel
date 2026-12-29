# All apps (TUN) and the always-on router (design)

Status: proposal, 2026-12-25, revised the same day: Windows first, since nearly
all users are on Windows.
Step 1 (the always-on router, Full mode) is implemented, step 2 (the Windows
spike) is done, and step 3 (All apps on Windows) is written. The rest is not.

## Problem

protunel's VPNs and SSH tunnels live inside its own process, so the system has
no route to the networks behind them. Only programs that speak SOCKS to the
router port (`127.0.0.1:1090`) get there. A browser can. DBeaver and most other
programs need per-connection settings, or, on Windows before All apps, had to be
started through process capture.

With an ordinary VPN client those programs simply work. The goal is the same
here: write the rule once, turn on one switch, and every program reaches the
networks the rules name.

## Summary

- The router always runs. Its on/off switch goes away.
- Two independent switches decide what is sent to it: **System proxy** (Windows,
  as today) and **All apps (TUN)** (new).
- All apps creates a network card, `protunel0`, and routes the networks named by
  the router's rules into it. An engine turns that traffic into SOCKS
  connections to the router port. The rules then pick the VPN, the SSH tunnel or
  a direct connection, exactly as they do for a browser.
- protunel itself never runs as administrator or root. A small helper owns the
  card and its routes and does nothing else.

```
browser ── system proxy / PAC ───────────────┐
                                             ├─ router :1090 ─ rules ─┬─ VPN
any app ── system route ─ protunel0 ─ engine ┘                        ├─ SSH tunnel
                                                                      └─ direct
```

## What was tested

By hand on the owner's machine (Arch), with an unmodified protunel 0.14.6 and
`tun2socks` 2.7.0 as the engine:

- Web, SSH, Postgres and ClickHouse servers behind a VPN and behind an SSH
  tunnel were reached. DBeaver needed neither its SSH nor its Proxy tab.

In a separate network namespace, with `hev-socks5-tunnel` 2.21.0 built from its
release source and a stand-in SOCKS server:

| Question | Result |
|---|---|
| Can the engine run without privileges on a card someone else created? | Yes, as a library given the card's file descriptor (`CapEff` 0). The prebuilt program cannot: it opens and configures the card itself |
| Is anything left after the processes are killed with SIGKILL? | No. The card and its routes were gone |
| Can protunel's own connections avoid the card? | Yes. A socket bound to the LAN card with `SO_BINDTODEVICE` did not enter the TUN, although a TUN route matched. No privilege needed |
| Can names reach the router, not only addresses? | Yes, with the engine's `mapdns`: a lookup got a placeholder address, and connecting to it reached the SOCKS server as `app.noibo1` |

**On Windows, without a card** (2026-12-25, Windows 11, first part of the
spike in step 2). The engine 2.21.0 was built with clang for MSVC with one file
replaced, so that packets come from a named pipe instead of Wintun. protunel's
own userspace stack stood in for the card, and a small server for the router, all
on loopback:

| Question | Result |
|---|---|
| Can the engine run without administrator rights over a pipe? | Yes. 509 KB, at most 20 MB of memory |
| Do addresses and data arrive intact? | Yes, with 200 connections at once and after a half close |
| Speed at MTU 1500 | 5 to 6 Gbit/s down and over 6 up on one connection, close to what the test itself can do. One full core at that speed, 0.03% when idle |
| Added round trip | About 65 µs |
| Is anything left when the other side is killed? | No. The engine exits within 40 ms |

**On Windows, with a real card** (2026-12-25, second part). An elevated helper
made `protunel0` with Wintun 0.14.1 and two routes, and copied packets to the
same engine, which ran as an ordinary user. The SOCKS server was still the
stand-in, not the router. Tailscale and WSL were running:

| Question | Result |
|---|---|
| Does it work through Windows' own network stack? | Yes. The card was up about 0.25 s after the helper was ready, and ordinary programs connected with no settings |
| Can an ordinary user's engine use a pipe made by an elevated process? | Yes, with an access list that names the logged-in user |
| Speed at MTU 1500 | One connection 2.5 Gbit/s down and 1.6 up; eight connections 2.9 and 8.0. One run |
| Does `IP_UNICAST_IF` avoid the card? | Yes. To an address routed into the card, a bound socket left from the Wi-Fi address and reached the real server; an ordinary one went into the card |
| Is anything left when the engine is killed, or the helper is killed mid-transfer? | No card, address, route or process, checked within 0.3 s. Routes, DNS servers and adapters were the same as before |
| What does stay? | One inactive device record (`SWD\WINTUN\{guid}`), reused because the card has a fixed GUID. Uninstalling should remove it |

**On Windows, step 3 as built** (2026-12-25, development build, real router,
service, engine and a VPN; one server behind the VPN):

| Question | Result |
|---|---|
| Does a program with no proxy settings get there? | Yes, HTTP 200 in 0.11 to 0.15 s; the same address timed out before. 60 requests, 30 at once, all succeeded |
| Is other traffic left alone? | Yes. It still left from the Wi-Fi address |
| What if the engine is killed? | The card went and All apps came back by itself in about 2 s |
| What if protunel is killed with the card up? | Card and service gone; routes, DNS servers and adapters the same as before |

**On Windows, a wider network around the local one** (2026-12-28, real card and
service, a stand-in for the engine, so no traffic through a tunnel). Wi-Fi was
`192.168.1.0/24` with its router as the name server, and the network asked for was
`192.168.0.0/16`:

| Asked for | Routes inside the local network | Another machine on it |
|---|---|---|
| The routes planned before `2b3856e` | 15, those Windows adds included | Led to the card, ping lost |
| The routes planned since | None | Wi-Fi, ping answered |
| The whole `/16`, service with `plan::guard` | None | Wi-Fi, ping answered |
| Routes inside the local network and its name server, same service | None | Wi-Fi, ping answered |

The rest of the `/16` led to the card, other addresses and lookups did not, and nothing
was left afterwards.

**On Linux, the whole app with the same kind of network** (2026-12-28). The `.deb`'s
files in an Arch virtual machine (kernel 7.3.10, a logged-in user without a password
prompt, Xvfb), a made-up local network `192.168.1.0/24`, and an SSH server whose tunnel
leads to `192.168.0.0/16` and a domain only that server knows. Once with a plain
`/etc/resolv.conf` and once with systemd-resolved; both gave the same:

- The neighbour and the router stay on the local card, and the neighbour answers. The
  rest of the `/16` goes to `protunel0`.
- `curl` without a proxy opens the internal page by address and by name.
- On another network (`192.168.5.0/24`) with the switch on, its machines are reached at
  once and the old network's address goes to the card. The internal page took 66 s to
  come back: the SSH session is only given up after its keepalives fail. Since then a
  tunnel notices the move itself (`network::Way`): 11 s, also through a jump host. Offline
  for 20 s and back on the same address, the session survives.
- Closed, or killed with `kill -9`: no card, helper or engine left, and names work.

**So the patched engine is the choice; no Rust rewrite.** The helper stays small:
card, routes and copying packets.

Two details for step 3. Windows gave the card an automatic interface metric of 5,
ahead of Wi-Fi's 30, so the helper should set a high one, and it should turn IPv6
off on the card. Still untested on Windows: an account without administrator rights, sleep and wake,
changing Wi-Fi, a machine that never had Wintun, and antivirus.

Not tested on Linux: `pkexec` passing the socket through, and other distributions. The engine and names were tried later, see
"Names, later".

## 1. The router always runs

The router alone changes nothing on the machine: it opens a loopback port and
waits. Today one switch both starts it and sets the system proxy. After this
change the listener starts with the app and stops with it.

```
Send traffic through protunel
  System proxy        [on]    Windows only. Follows domain rules
  All apps (TUN)      [off]   DBeaver, terminals, any program. 5 networks  [View]
SOCKS5 port 127.0.0.1:1090    listening
```

Both switches can be on together, and on Windows that will be the best setup:
the browser sends names, so domain rules work, and other programs go by address.
On Linux there is no system proxy switch today, and none is added.

**Port in use.** With no switch to toggle, a failed bind needs its own way out:
the panel shows the error with **Retry**, and the port stays editable. A failure
no longer rewrites the saved config, as `update_router_config` does today.

**VPNs connecting by themselves.** `router::start` calls `connect_routed_vpns`.
Left there, every launch would bring up every routed VPN. Instead:

- Turning on either switch connects them, and so does launching with one on. (Until
  2026-12-28: with several VPNs it brought up ones nobody needed. The switch now only
  opens the way.)
- A new option, **Connect routed VPNs when protunel starts** (off by default),
  covers people who pointed a browser at the port by hand.
- Otherwise a VPN connects when traffic first needs it, as `ensure_stack` does.

### Config and migration

`RouterConfig` gains, all with `#[serde(default)]`:

| Field | Meaning |
|---|---|
| `tun` | All apps is on |
| `connect_vpns_on_start` | The option above |
| `always_on` | This file has been migrated |

In Full mode, when `always_on` is false, once at load, and also for a router config imported
from an older export:

- `enabled == false`: set `set_system_proxy` to false. The file defaults to true
  even when the router was never used, so without this an update would turn on
  someone's system proxy.
- `enabled == true`: keep `set_system_proxy`, and set `connect_vpns_on_start`,
  so nothing changes for them.

**Simple mode does not change in this step.** There the router keeps running only
when `enabled` says so, and `access.rs` keeps its rules. Someone who later
switches to Full mode is migrated then. See section 7.

**Tray.** The Router item becomes one item per available switch, as plain items
with a "✓ " label on Linux (`tray::check_item`).

## 2. Which networks are routed

A pure function, `tun::plan`, takes the rules, the VPNs and the machine's own
networks, and returns the routes plus the networks it skipped and why.

Included:

- the CIDR of every enabled IP rule whose target is a VPN or a tunnel
- each ready VPN's own network (`own_network_vpn` uses the same list)

Left out:

- **Domain rules.** A route only knows addresses. See "Names" below.
- **"Everything" rules and the default action.** Routing the whole internet is a
  different feature, with different failure modes.
- **A network equal to, or inside, one this machine is attached to.** It would
  cut off the local network. The panel names it as skipped. A wider rule such as
  `10.0.0.0/8` is fine: the kernel prefers the narrower local route.
  Hyper-V's Default Switch takes a random `172.x.x.x/20` that can change at each
  start of Windows, so a VPN network can be skipped one day and not the next. The
  message has to say which card is in the way.
- **This machine's DNS servers**, for the same reason in another form: lookups are
  UDP, which the card does not carry. The network is split around them.
- **The address of a VPN server** that falls inside a routed network. The VPN
  plugin is a separate process whose connection would loop, so the network is
  split around that address.

The plan is recomputed in `router::apply_change`, when a VPN reports its
networks, and when the machine's own networks change. Only the difference is sent
to the helper. Overlapping rules need no care here: the first matching rule still
decides, in the router.

## 3. No loops

A route cannot see ports or rule order. If a rule covers only port 5432, the
whole address still enters the card, and the router may decide `direct` for
another port. That connection would match the route again and never leave.

So protunel's own direct connections to a routed address are bound to the
network card that would carry them without the TUN: `IP_UNICAST_IF` on Windows
(tested), `SO_BINDTODEVICE` on Linux (tested). This applies in two places:

- `serve_direct` in `router/listener.rs`
- the plain connection in `ssh/mod.rs` `connect_and_authenticate`. This one is
  easy to miss: a bastion inside the network its own rule describes would
  otherwise wait for itself forever.

Both use one new function, `net::connect_direct`. Outside routed networks it is
an ordinary connect, so nothing changes while the switch is off.

Process capture (a hook DLL injected into programs started from protunel) was
removed when All apps arrived.

## 4. Processes

| | Runs as | Does |
|---|---|---|
| `protunel` | user | Plans routes, starts and watches the others |
| helper | Windows: a service. Linux: root, via `pkexec` | Owns the card, its address and routes |
| engine | user | Turns packets into SOCKS connections to the router port |

Packets are parsed only by the engine, without privileges. Running the prebuilt
engine as administrator would be less work, but then a privileged process would
parse traffic from every program.

The helper trusts nothing it is sent, on both systems:

- It accepts two requests: open the card, and replace the list of routes.
- The card name and address are constants (`protunel0`, `198.18.0.1/32`).
- Routes must be IPv4, `/8` or narrower, and not loopback, link-local or
  multicast. At most 256. This machine's own networks, name servers and gateways are
  left out. It never touches a route on another card.
- It takes no paths, runs no other program, and reads no config file.
- When the connection to protunel closes, for any reason, it removes the card.
  So a crash leaves nothing behind and no recovery file is needed.

If the helper or the engine dies, All apps goes off with an error. protunel tries
the engine again a few times, but never repeats a permission prompt by itself.

### Windows

The helper is a service, "protunel Network Service" (`ProtunelNetwork`,
`protunel-network-service.exe`), called the helper here. It is installed once, when
All apps is first turned on, through the normal Windows permission prompt (UAC).
After that nobody is prompted, and people without administrator rights can use
the switch.

- **It lives in `Program Files`.** The `.exe` installer puts protunel in the
  user's own `%LOCALAPPDATA%`, which any program of that user can change. A
  service running from there would hand out administrator rights. So the helper
  and `wintun.dll` are copied to `Program Files\protunel\network`, which only
  administrators can write to.
- **It runs only while All apps is on.** protunel starts it, and it stops when
  protunel disconnects. One client at a time, over a named pipe that only the
  person logged in at the machine can open.
- **It passes packets along.** Wintun gives no descriptor to hand over as Linux
  does, so the service copies packets between the card and the pipe without
  looking inside them. The engine needs a small patch to read from the pipe.
- **Updates.** The app updates itself without administrator rights, but the
  service cannot. The two agree on a protocol version. When the service is too
  old, the switch says so and offers to update it, with one more prompt. The
  service is kept small so that this is rare.
- **Uninstalling** protunel removes the service too, an update does not. The `.exe`
  uninstaller asks for permission (`installer/hooks.nsh`); the `.msi` already has it
  (`installer/network-service.wxs`) and runs the installed copy, never a path from
  the user's registry. Both removals left no service, files or device record.
- **Managed machines** can have the `.msi` install the service for everyone.

`wintun.dll` is signed by its authors and may be shipped unmodified with software
that uses its public API. It is not open source in that form, so it has to be
checked against SignPath's terms if that route is taken for signing. Without a
signature of our own, the prompt will say "Unknown publisher", which is a poor
way to ask for administrator rights. It was decided to live with that (section 9).

### Linux

protunel creates a socket pair and gives one end to the helper as its standard
input, through `pkexec`. The helper creates the card and passes its file
descriptor back. protunel starts the engine with the descriptor. The card is not
persistent, so the kernel removes it with its routes once nobody holds it.

**Built** (2026-12-25): `crates/protunel-tun/src/helper/linux`, the same messages as
on Windows, `src-tauri/src/tun/helper_linux.rs` on protunel's side.

- Installed from a package, the switch needs no password: the polkit action allows
  the active local user (decided 2026-12-26; asking at every turn of the switch was
  too much). The price is that any program of that user can start the helper, as with
  the Windows service. It still takes only checked networks and names; "Approving names
  and public ranges" below proposes to narrow this. Somebody
  logged in over SSH is asked, and an administrator can ask everyone (README).
- Any other copy is asked for the password, only right after the person turns the
  switch on or presses the button (`Tun::may_ask`), never at launch or by a retry.
  While the switch is on the helper is kept, so a new port or a crashed engine needs
  no new question.
- The engine ends when its standard input (protunel) or its lifeline (the helper)
  closes. The helper ends when protunel hangs up. So whoever is killed, card, routes
  and name rules are gone; there is nothing to repair at the next start.
- Routes and the nftables table are made over netlink. The only program the helper
  runs is `/usr/bin/resolvectl`.
- The action holds for the packages' path only. At launch `pkcheck` tells whether a
  saved switch can come back on without a prompt.
- An AppImage has no switch: root may not read the place it is mounted at.

`pkexec` needs a running polkit agent, which a bare Hyprland session may lack.
Its exit codes separate "dismissed" (126) from "not authorised" (127). The second
gets a hint about the agent.

### Who sees the password

The operating system asks for it: UAC on Windows, polkit on Linux. protunel never
sees it, never stores it, and it is unrelated to protunel's own vault of SSH and
VPN passwords.

### Approving names and public ranges

**Built 2026-12-28.** Any program of the logged-in user can talk to the helper. Without
this, it could lead any domain, or any range up to `/8`, to itself, for everyone on the
machine. TLS still protects most of what follows, but nobody is asked. Other clients
either accept this (Mullvad's `security.md` puts it outside its threat model) or
separate two things: turning on is free, and changing *what* is redirected needs an
administrator (NetworkManager, WireGuard and OpenVPN on Windows). This does the second.

| What protunel asks for | Needs approval |
|---|---|
| On, off, fewer networks, exceptions | No |
| Ranges inside `10/8`, `172.16/12`, `192.168/16`, `100.64/10` | No |
| Domains under `.internal` and `.home.arpa`, which are never public | No |
| Any other domain | Once |
| Any other range | Once |

An approved domain or range covers everything under or inside it.

**The helper decides, not protunel.** It applies what is allowed and answers with the
rest, so one new domain never closes the card. `Up`, `Routed` and `Named` carry the rest as
`pending`. The switch stays on and the page lists what waits, with an **Approve**
button. Nothing prompts at launch or by a retry. Turning the switch on, or saving a
network while it is on, asks for what is pending in one question, up to 30 items.
Simple mode asks on Linux only: on Windows browsers have the proxy.

**The list** belongs to one account and only administrators can write it:

- Linux: `/var/lib/protunel/approved/<uid>`. The helper takes the uid from
  `PKEXEC_UID`, never from protunel.
- Windows: `approved\<SID>` beside the service in `Program Files\protunel\network`. Not
  `ProgramData`, where ordinary users may create folders. The service already learns
  the caller's SID from the pipe.

**Approving** runs a program with rights that checks each item as strictly as the helper
does; one bad item and nothing is approved. The items come as arguments, not in a file
that could be changed after the prompt.

- Windows: `protunel-network-service approve <SID> <items>` through UAC, the copy in
  `Program Files`. UAC names only the program, so the elevated copy shows the items in a
  window of its own and waits for a yes. A bare top-level domain, such as `com`, gets a
  warning. `install <SID> <items>` does both in one prompt.
- Linux: `protunel-network-approve <items>` through a second polkit action,
  `com.admin.protunel.network.approve`, with `auth_admin`; its message shows the
  arguments. A program of its own, because `pkexec` may take the action that asks for
  nothing when two actions name one program.

**The helper also guards the machine's own DNS** (built 2026-12-28, `plan::guard`), or
approval of names would be worth little: a program could take `192.168.1.1/32`, a
private range, and answer every lookup. Whatever it is asked for, the helper leaves out
routes inside an attached network and cuts out name servers and gateways, as protunel's
own plan does. It looks again every 2 s, so a server that is new on a changed network
can be exposed that long. A local DNS program (dnsmasq, for example) hides its servers:
those are not known, so not guarded.

**Existing setups.** After the update, listed domains stay closed until they are approved,
once. An administrator can put the file in place beforehand. Uninstalling removes the
lists; an update keeps them.

**What remains.** A program of the same user can still redirect private ranges, can use
what was approved, and holds the card on Linux, so it can also send made-up packets to
this machine. Closing that would mean a helper that only talks to a verified protunel,
which on Linux an ordinary user's programs can always imitate.

**Tried on Windows** (2026-12-28, the real service and card, a small client in the place
of protunel and its engine):

- Installing with a domain and a public range: UAC, then the window. Nothing was installed
  before the answer; yes installed the service and wrote the list, which the person's own
  programs cannot change.
- Only what was approved, private ranges and `.internal` led to the card. The other range
  and domain came back as `pending`.
- `.com` showed the warning, with No as the default. No left everything as it was.
- Updating kept the list, uninstalling removed it with the folder and the service.
- The window came to the front once out of three times; twice the Start menu lay over it.
  The client ran in the background; asked for by protunel itself, it came to the front.
- Then from protunel, by the owner with the complete `.exe` installer (`80abe83`): a domain
  added and approved, another one refused, which left the amber box and the other networks
  working, no question at the next launch, and the card gone with the switch off. DBeaver
  reached a real server through it.

**Not tried yet:** the dialogs of GNOME and KDE with many domains. A VPN that reports other public ranges at each connection would need a new
approval for each.

### Engine

`hev-socks5-tunnel` (MIT), built from a pinned release source with its SHA-256
checked, and linked into a small program of our own. The Linux test program was
420 KB. `tun2socks` works too but is about ten times larger. The licences of the
engine and of the libraries inside it (lwIP, libyaml) go into the package.

If the pipe patch turns out badly on Windows, the fallback is to do this part in
Rust on `protunel-netstack`, which protunel already uses for VPNs. That is more
work, but it is one codebase for both systems.

## 5. Packaging

| Install | How the helper gets there |
|---|---|
| Windows `.exe` | Shipped with the app, installed as a service on first use (one prompt) |
| Windows `.msi` | The same, or installed for everyone by the administrator |
| `.deb`, `.rpm` | Files in the package: both programs in `/usr/lib/protunel/`, a polkit action in `/usr/share/polkit-1/actions/` |
| Arch | The same files, since `PKGBUILD` repackages the `.deb`. `polkit` becomes an optional dependency |
| AppImage | Not in the first version. The switch explains why and names the packages |

An AppImage cannot install a polkit action, and root cannot read files inside
its mount. Copying the helper out and running it as root from a folder the user
can write to is not acceptable.

`tun_snapshot` says whether All apps is supported, whether the helper is installed
or too old, and which networks are covered. Not `platform_status`, which the UI
reads once per run: installing the helper changes the answer.

## 6. Limits to tell people about

- **TCP only.** The router has no UDP. `ping` proves nothing either way.
- **A closed port looks open for a moment.** The engine accepts the connection
  before the router dials, so a program sees a reset instead of "refused". The
  router's log has the real reason.
- **IPv4 only** in the first version.
- **Names.** A name works only if this machine can already resolve it.

### Names, later

`mapdns` answers a lookup with a placeholder address and hands the name to the
router, so domain rules and VPN-only names would work for every program. The hard
part is asking it only about the domains in the rules:

- **Windows** has a built-in way, the Name Resolution Policy Table: rules that
  send chosen domains to a chosen DNS server. The service has the rights to set
  them. This looks workable and is worth doing soon after the first version.
  Unlike routes, these rules survive a crash, so they need cleaning up at start.
- **Linux** can do it per card with systemd-resolved, but that is not always
  running (it is not on the owner's machine).

**Tried on Windows** (2026-12-25, spike card, a stand-in SOCKS server, one policy
rule for `.pt-test.example` naming the engine's `mapdns` address):

| Question | Result |
|---|---|
| Do names reach the router? | Yes, as names, from curl, Python, Chrome and Edge, including the bare domain and deeper subdomains |
| How long does a lookup take? | 3 to 7 ms. Other names still went to the usual DNS servers, in 8 to 10 ms |
| When does it start working? | Right away; adding the rule took 0.2 s |
| Do other rules survive? | Yes. Tailscale keeps two policy rules of its own; they were the same afterwards |
| What if the service is killed? | The rule stays. Names under it fail after about 12 s, all others work. Removing the rule clears it, so the service must do that when it starts |

A browser can ask its own DNS server over HTTPS (DoH) and never see the policy
rule. Firefox 162, with a broken DoH server as the control:

| Firefox DNS over HTTPS | Internal name |
|---|---|
| Default settings, or off | Works |
| On, may fall back to the system | Works |
| On, never falls back | Fails, "server not found" |
| The same, with the domain in Firefox's exceptions | Works |

So only people who chose the strictest setting are affected, and the way out is an
exception in the browser. Chrome and Edge are not settled: the setting never took
effect in them on that machine, probably because it has browser policy keys.

`nslookup` ignores policy rules, so it is no way to check. Policy rules match
domains and their subdomains only, not regular expressions.

**Built for Windows** (2026-12-25, protocol 2). Host rules `*.x` and plain names
that lead to a tunnel or VPN become policy rules. The service writes them
(`helper/names.rs`) and always adds the routes to the name server 198.18.0.2 and
the placeholders 198.19.0.0/16.

- The rules live in volatile registry keys with fixed ids: a restart of the machine
  clears them, and nothing of another program is touched.
- A killed service is started again by Windows, once, clears them and stops.
- The VPN servers, and SSH servers dialled from this machine, are exceptions (a policy
  rule without a server), or a domain would hold the way in to itself. A Direct rule
  above a wider one is an exception too. If a name still comes back as a
  placeholder, `connect_direct` refuses it instead of looping.
- Rules with a port, regular expressions and other wildcards are left out.
- With policy rules set by an administrator, Windows ignores these. The page says so;
  addresses go on working. They are looked for when the rules are written: ones that
  come or go later count from the next time the switch is turned on.

Tried with the real app, a stand-in SSH server and `*.localtest.me`, whose SSH server
was itself `bastion.localtest.me`:

| Question | Result |
|---|---|
| Do names reach the SSH server as names? | Yes: a host, a deeper one, the bare domain, and 40 at once |
| Does the server's own name stay out? | Yes, it kept its real address |
| What if the service is killed? | Rules gone after 0.5 s; everything worked again after 3.2 s |
| What if protunel is killed? | Card and rules gone within 1 s |
| Anything left? | No: routes, DNS servers and Tailscale's two rules as before |

An administrator's rule (2026-12-26, a made-up one in the policy key): the switch says
so, addresses and the internet work, and names work again after the rule is gone and the
switch is turned off and on. A rule put in the registry while the switch was on changed
nothing, as Windows had not read it; a real policy refresh was not tried.

With a real FortiGate VPN (2026-12-26), on a copy of a real configuration: a domain
added to the VPN led programs without a proxy to the card, the VPN's own name servers
answered (the internal one is asked first and has 2 s; the whole connection took 35 ms),
and the connection went through the VPN. The name was one that public DNS knows too.

Not tried: a name that only a VPN's DNS knows.

**Tried on Linux** (2026-12-25, Arch, kernel 7.3). Everything ran in private network,
mount and user namespaces: a made-up LAN with a name server, an SSH server with an
internal site behind it, the real protunel (debug build) as an ordinary user, and
stand-in scripts for the helper. Nothing was built into protunel, and the network of
the machine itself was not used for these.

| Question | Result |
|---|---|
| Does the engine work with the real router? | Yes, with no rights at all: it is only handed the card's descriptor |
| Speed through one SSH connection | 2.8 Gbit/s through the card, 3.0 with SOCKS alone (`ssh -D`). With the debug build of the router 0.5 both ways, so the engine is not what limits it |
| Many connections | 300 requests, 100 at a time, all answered |
| Can protunel go around the card without rights? | Yes, `SO_BINDTODEVICE`, but not with a strict `rp_filter`: at 1 the answers are dropped, at 0 or 2 they arrive. The kernel uses the higher of `all` and the link's own value |
| Names with systemd-resolved | Work: `~domain` and the server 198.18.0.2 on the card, no default route. Other names never reached the card |
| An SSH server inside such a domain | Needs an exception: its own, longer `~name` on the usual link |
| Names without systemd-resolved | Work with an nftables rule that sends DNS (UDP 53) to a small forwarder, which passes on only the listed domains to 198.18.0.2. `resolv.conf` is not touched, and programs that read it themselves work too |
| What if the engine is killed? | Card, routes and the settings in systemd-resolved are gone at once |
| What if the forwarder or its helper is killed? | The kernel drops the rule (`flags owner`, checked within 20 ms), other names go on working |
| What if only the owner of the card is killed? | The card **stays** while the engine holds the descriptor, so the engine has to end with the helper |

What this means for the design:

- One helper holds all of it (card, forwarder, nftables table), and it must take the
  engine down with it. Then nothing needs cleaning up after a crash.
- With systemd-resolved in use, take that way; otherwise nftables. A program that asks
  a LAN server directly, past systemd-resolved, does not get internal names.
- An ordinary table instead of an owned one would leave the machine without DNS after
  a crash. If the kernel has no owned tables, leave names off.
- The forwarder's own questions must skip the rule (a mark, which needs rights). It
  listens on the card's address: one on loopback would need `route_localnet`.
- The page has to say so when `rp_filter` comes out as 1.

**Then on the machine's own network** (same day, Wi-Fi, no systemd-resolved, Tailscale
installed but not logged in): a script started through `pkexec`, for 6 seconds, with a
documentation range and a made-up domain that lead to an SSH server in a namespace.

- The prompt appeared on Hyprland (with polkit-gnome's agent) and the script got its rights.
- By name, bare domain and address, from curl and Python: all reached the internal
  site; 60 requests, 30 at a time, all answered. Internet and other names worked as before.
- NetworkManager listed the card as "connected (externally)" and left it alone.
- The forwarder listened on the card's own address, 198.18.0.1, so `route_localnet` is
  not needed.
- Afterwards addresses, routes, policy rules, `resolv.conf` and sysctl were the same.
- The script ended itself unless a file was touched every 2 minutes, with a second
  process to kill it if it hung. Both were checked in a namespace first.

What this left open is in the trials below.

**Then with the real helper and app** (same day, in a private network, with a stand-in
for `pkexec`): prompt dismissed, refused and answered late; the switch turned off during
the prompt; a new port; Simple mode and back; engine, helper and protunel killed in
turn; the next launch; all of it without systemd-resolved, and names and killing the
helper also with it. `tests/linux.rs` in the crate repeats the helper's part.

**Then the packages, in virtual machines** (2026-12-26): Ubuntu 24.04 (kernel 6.8,
systemd-networkd) and Fedora 45 (kernel 7.2, NetworkManager, SELinux enforcing), a local
session on the first terminal, no polkit agent, and an SSH server elsewhere with an
internal site.

| Question | Result |
|---|---|
| Install, turn on from the tray | No password. By name, bare domain and address from curl; other sites as before |
| Engine, helper, protunel killed | Nothing left within half a second; the first two come back by themselves |
| Port taken at launch, then freed | One press of Retry opens the card |
| Another network card becomes the way out | The card stays and the internet works. The tunnel noticed after 70 s (its keepalive was 17 s, three misses), and worked again from then |
| Sleep, 60 s | Worked at once after waking. The virtual network kept its connections; a real one may drop them, and then the keepalive decides |
| Docker | Its rules are untouched and published ports work. From a container internal sites open by address, not by name: Docker gives containers the real name servers |
| systemd-resolved stopped, and started again | The switch works with nftables; after starting it again while on, the helper moved back to it |
| Firefox with DNS over HTTPS | Reaches internal names with the usual fallback (`network.trr.mode` 2), not when set to never fall back (3) |
| Update from 0.14.6 | See one-switch.md, step 5. The running old version keeps working until it is closed |
| Package removed while on | The running protunel keeps the card until it is closed; then nothing is left. On Fedora two empty folders stay in `/usr/lib/protunel` |

It also showed that protunel, 0.14.6 included, did not start on a desktop without a tray.

Not tried on Linux: a real VPN and names only its DNS knows, a real change of Wi-Fi,
Tailscale logged in, a firewall with rules of its own, name servers over TCP.

The PAC address stays for the AppImage and for browsers already set up.

## 7. Simple mode: research first (done: [simple-mode.md](simple-mode.md))

Simple mode is for testers and others who only open internal sites, usually on
Windows and often without administrator rights. It has one switch, and its state
is tangled with the router's: `enabled` means "Internal network is on, or a VPN
was left on", and `tunnels_allowed` tells the two apart. A careless change breaks
people who cannot fix it themselves. So steps 1 to 3 leave it alone.

To find out before designing anything:

1. **Every state that exists today**: Internal network on or off, each VPN on or
   off, at launch, after a crash, after an import, and when switching between
   Simple and Full. Written down as a table, then turned into tests that pin the
   current behaviour before it is touched.
2. **What these people use besides a browser.** If it is only the browser, the
   system proxy is enough and Simple mode may never need the TUN.
3. **Who installs the helper.** Once an administrator has installed the service,
   testers are not prompted. Is that realistic, or do they install it alone?
4. **What an administrator's exported config should carry**, and what an older or
   newer protunel does with it.
5. **What to show** when the helper is missing: most likely nothing, and the
   system proxy as today.

The result is a section of its own here, with a migration table, approved
separately.

## 8. Work plan

Each step is approved and released on its own.

1. **Always-on router**, Full mode only. Config, migration, panel, tray, port
   error with Retry, VPN start option. No TUN yet.
2. **Windows spike.** Not shipped. A card, routes, the engine over a pipe, and
   `IP_UNICAST_IF`, checked for speed and for leftovers after a crash. It decides
   between the patched engine and Rust.
3. **All apps on Windows.** `tun::plan`, `net::connect_direct`, the service, its
   install, update and removal, and the switch with its states.
4. **All apps on Linux.** The same planning and UI, with the `pkexec` helper, for
   `.deb`, `.rpm` and Arch.
5. **Simple mode**: the research in section 7, then its own design.
6. **Later.** Names (Windows first), AppImage, IPv6, UDP.

### Tests

- Unit: migration (every combination of the old fields, and an old export),
  switches in effect per mode, `tun::plan` (overlap, inside the LAN, splitting
  around a server), and the helper's checks on bad input.
- Pinned behaviour: Simple mode's states, before step 1 touches the router.
- Windows integration on the GitHub Windows runner, which has administrator
  rights: real service, card and router; a direct rule inside a routed network
  does not loop; killing protunel leaves no card or route.
- Linux integration, the same checks in a network namespace, so the host is
  untouched.
- By hand on a real Windows machine before release: install and first prompt, an
  account without administrator rights, update and uninstall, DBeaver with
  Postgres and ClickHouse, a bastion inside its own rule's network, sleep and
  wake, switching Wi-Fi, another VPN client running, antivirus reactions, and
  throughput compared with the SOCKS port.

## 9. Decisions needed

1. **Permission.** Recommended: on Windows, one prompt when the service is
   installed and none after. On Linux, a prompt when All apps is turned on
   (`auth_admin_keep`), so one per launch if it was left on. The cost on Windows:
   once the service is installed, any program running as that user could ask it to
   redirect networks, within the helper's limits.
   Since then Linux packages do not prompt either (2026-12-26), and domains and public
   ranges need approval once (section 4, 2026-12-28).
2. **Release order.** Recommended: ship step 1 by itself first. It changes a
   switch everyone uses, and is easier to check without the TUN.
3. **Code signing.** Decided 2026-12-28: none, the app is for personal use.
4. **A Windows machine** for the checks by hand in step 3. The runner cannot cover
   installing, sleep, Wi-Fi or antivirus.
