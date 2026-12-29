# Simple mode in 0.15

Status: **built** (2026-12-26). Answers the questions in [tun-mode.md](tun-mode.md),
section 7.

## Goal

For testers and others who open internal sites through connections an administrator
set up. The window answers three things: do the sites open, if not whose turn it is,
and how to start. Nobody who works today may stop working after an update.

## What the switch does

As before: the router, the Windows proxy, and every routed tunnel at once. New: where
the network service (Windows) or the helper (Linux packages) is there, the card comes
up **as well**, so programs that ignore the proxy reach the same networks.

Unlike Full mode, both run together on purpose:

- Browsers keep the way they have. Through the proxy the router looks a name up in a
  VPN's own DNS, and rules with a regular expression, a port or a block still count.
  Through the card alone some of that is lost, and these people cannot repair it.
- So nothing has to be converted: Simple mode keeps its rules list as it is, and the
  card takes what it can from it (ranges and plain domains).
- If the card fails, the browser does not notice. The window then only stops saying
  "or any other app".

Simple mode never offers to install the service. The `.msi` brings the service, also when it updates; the `.exe` has it on its
Options page. On Linux the switch may ask for a password where the package's policy
does not already allow it.

Domains and public ranges need an administrator's yes once (`tun-mode.md`, section 4).
Turning on Internal network or a VPN asks for it at once, on Windows too (decided
2026-12-28; before, it took a visit to Full mode). After a no, those stay with the
browser on Windows, and the next time a switch is turned on asks again. Nothing asks at
launch.

The card serves only what is switched on (`tun::switched`): tunnel networks while
Internal network is on, a VPN's while that VPN is on. An address behind a VPN that is
off is left to the machine, which may have a way of its own.

| Internal network | A VPN on | Router and proxy | Tunnel rules | Card |
|---|---|---|---|---|
| off | no | stopped, proxy put back | - | none |
| off | yes | run | skipped | that VPN's networks |
| on | no | run | used | tunnel networks |
| on | yes | run | used | both |

## The window

- One state for the whole (`simpleMode.ts` `simpleState`): off, connecting, ready,
  partly, down. Until now the card stayed green with every server down, because a
  server that cannot be reached is retried for ever as "reconnecting". From the second
  try on it counts as a problem (`serverHealth`).
- One big card with the switch on top, Simple mode's own. Below it, as in Full mode, the
  toolbar (`TunnelToolbar`, which counts VPNs here and has "Add a VPN") and the VPNs
  (`VpnSection`).
- The tunnels that networks lead to are listed below, always in sight, with no switch of
  their own: they connect with the big one, or by themselves when a page needs them.
- The big switch opens the way to the tunnels. With VPNs only it is not there, nor in the
  tray (`access::has_switch`): a VPN's own switch connects it and opens its networks. The
  card then appears only when this computer keeps them from opening, such as a port in use.
- A shape and a sentence per state, never colour alone. Addresses are one
  line until asked for.
- A problem says what to do, with "Try again" and "Copy details for your
  administrator" (`adminReport`: raw errors, no secrets).
- "A page won't open?" takes an address and tries it through the router's own port
  (`check_address`), so the answer is about the real way there: opens, server down,
  VPN off, site silent, or not on the list.
- The administrator's file is one step (`SetupFile`): passphrase, then set up and turn
  on. It takes the connections, rules, trusted servers and plugins, never the
  exporter's theme or language. It can be dropped on the window; once there are tunnels,
  that or Settings › Backup is how a newer file gets in.

## Open question for Full mode

With the card on, Full mode leaves the Windows proxy alone. If the computer has a proxy
or a PAC address of its own, a browser hands it every site, internal ones included, and
never reaches the card. Read from the code, not tried.

## Tried

On Windows, in the release build with made-up data (2026-12-26): card and proxy
together, by address and by name; no service; a dead server beside a working one; every
server gone; a changed host key; the port taken at launch; the person's own PAC setting
put back; a file dropped on the window; quitting, restarting and changing the mode.
On Linux, in the virtual machine of `tun-mode.md` (2026-12-28): on, off and on again
with the window's switch, an internal page by address and by name in a program without
a proxy, and what the window says when the server is gone or refuses the sign-in.
Not tried: a real VPN in this mode, a refused proxy setting, a passphrase in the
real app.
