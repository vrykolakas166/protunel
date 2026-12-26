# Simple mode in 1.0

Status: **proposed** (2026-12-26), nothing built. Answers the questions in
[tun-mode.md](tun-mode.md), section 7. Read from the code; what still has to be
tried is marked.

## Goal

The people using Simple mode see the same window: one switch, their VPNs, the
servers. What changes is what the switch reaches. Where the network service is
installed, it opens the internal sites to every program instead of only to those that
follow the Windows proxy. They are never asked anything, and nobody who works today
may stop working after an update.

## Today

| | Simple | Full |
|---|---|---|
| The switch | Router, Windows proxy, connects every routed tunnel at once | Card or Windows proxy; tunnels connect on demand |
| VPNs | A switch each, independent of Internal network | Come up with the switch or on demand |
| Rules | The old ordered list, unless Full mode converted them | Networks |
| Linux | An address to paste into the browser | The card (packages) |

`enabled` means "the router runs", `tunnels_allowed` means "Internal network is on":

| Internal network | A VPN on | `enabled` | `tunnels_allowed` | Router and proxy | Tunnel rules | Rules to a VPN that is off |
|---|---|---|---|---|---|---|
| off | no | false | false | stopped, proxy put back | - | - |
| off | yes | true | false | run | skipped | refused |
| on | no | true | true | run | used | refused |
| on | yes | true | true | run | used | refused |

At launch the saved state comes back, and a VPN row written without `router.json` is
put right (`reconcile_on_launch`). Pinned by tests: what the two switches save. Not
pinned: launch, import, changing modes, and what each state routes.

## Design

**1. The switch picks the card or the proxy by itself.** The card when all of these
hold, else the Windows proxy exactly as today:

1. The network service (Windows) or the helper (Linux packages) is there.
2. The rules convert to networks with nothing lost (below).
3. The computer has no proxy of its own.

Simple mode never offers to install the service and never raises an administrator
prompt. The `.msi` brings the service, also when it updates; with the `.exe` it is on
the Options page, and an update does not add it. If the card fails, protunel falls
back to the proxy for that run, because these people cannot repair it.

**2. Rules convert only when nothing is lost.** `convert` already says what is
dropped or changes route. For Simple mode, anything on that list means the old rules
and the proxy stay, silently:

- a regular expression, port condition, block, or a default through a tunnel;
- a target that would take another way;
- a VPN reached by address range only. Through the proxy the router looks a name up in
  the VPN's DNS; through the card the program asks Windows, which cannot know it.

The administrator's way out is a new file exported from 1.0, with the domains listed.

**3. The VPN switches stay independent.** They are the person's own accounts. The
card's networks follow the switches: tunnel networks only while Internal network is
on, a VPN's only while that VPN is on. Full mode takes every ready VPN's networks;
doing so here would cut off an address the person reaches in another way.

**4. The window** keeps its layout. The line under the switch says "every program" or
"browsers and programs that use the Windows proxy". On Linux with the helper, the
address to paste goes away; the AppImage keeps it.

**5. The administrator's file** keeps its format. The import in Simple mode runs the
same check, so a good file moves its reader to networks. Export with "Open in Simple
mode" warns about a VPN without domains.

## A finding for Full mode too

With the card on, protunel leaves the Windows proxy alone. If the computer already has
a proxy or a PAC address, a browser hands every site to that, internal ones
included, and never reaches the card. So far this is read from the code, not seen in a
browser. If it holds, condition 3 belongs in Full mode as well, and before 1.0 is
released.

## Steps

| Step | What | Done when |
|---|---|---|
| 0 | Try the finding above in Edge with a stand-in proxy; fix Full mode if it holds | Internal and ordinary sites open, and the proxy comes back afterwards |
| 1 | Tests that pin today's states: the table, launch, import, changing modes | They pass on the code as it is |
| 2 | The check for a conversion without loss | Tested on every kind of rule; no change yet for anyone |
| 3 | The card in Simple mode, its networks following the switches, fallback to the proxy | Every state tried on Windows with and without the service |
| 4 | Wording, tray, export warning, both changelogs | Seen in both languages |
| 5 | Updates from 0.10, 0.13 and 0.14.6 in Simple mode by `.exe` and `.msi`, and with rules that do not convert; Linux packages | Nobody loses a site that opened before |

Steps 0 to 2 change nothing in Simple mode.

## Decisions needed

1. What testers use besides a browser. The design holds either way, but if it is only
   the browser, steps 3 to 5 can wait until after 1.0.
2. Whether this goes into 1.0 or a version after it.
