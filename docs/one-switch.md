# protunel 0.15: one switch

Status: **approved, being built** (2026-12-25; see the work plan). Builds on
[tun-mode.md](tun-mode.md), which holds the trials it relies on.

## Goal

protunel gathered six ways into the same networks: a SOCKS port per tunnel, port
forwards, the router port, PAC, the system proxy and All apps. People have to
combine a connection, a rule and the right switch. Version 0.15 leaves three
things to understand, the same on Windows and Linux:

1. **Connections.** SSH or VPN. Each lists the networks it leads to: IPv4 ranges
   and domains (a domain includes its subdomains).
2. **One switch**, "Internal network access". All programs, through the TUN.
3. **Servers.** Terminal and files, as today.

The router stays as the engine behind the switch. Its panel goes.

## Choosing a connection

- The narrowest match wins: the longer prefix, or the domain with more labels.
- "Always direct" is one list for the whole app, under the same rule, and wins a tie.
- The same network on two connections is refused when saving, with a choice.
- A host name is matched by domain first. Through the proxy, one that matches no
  domain is still resolved to test it against ranges (`resolve_for_ip_rules`, now
  without a switch). Through the card the program itself resolves it, so a name only
  the VPN's DNS knows needs its domain listed; the conversion report names such VPNs.

## What goes

| Today | 0.15 |
|---|---|
| System proxy, PAC, bypass list | No switch of their own. The one switch uses them where the network service is not installed, and the PAC address stays for the AppImage |
| Router panel, rule order, regex, port conditions, block | Removed; networks belong to connections |
| SOCKS port per tunnel | Not offered any more; one shared SOCKS5 address in Settings. A tunnel that has one keeps it until it is turned off |
| Port forwards | Kept: the TUN cannot reach a server's own `127.0.0.1` |
| Simple mode | Its own switch and rules stay; the card comes on top of the proxy ([simple-mode.md](simple-mode.md)) |

## Migration

| Old rule | Becomes |
|---|---|
| CIDR or `*.domain` to a tunnel or VPN | A network of that connection |
| Direct | An "Always direct" entry |
| Disabled | Kept in the backup and listed |
| Regex, port condition, block, other wildcards | Dropped and listed |
| Everything, or a default other than direct | Dropped and listed; the TUN takes no default route |

Before switching, both matchers run over sample targets taken from every rule.
Any target whose route changes, for example because a wide rule stood above a
narrow one, joins that list. The export format is unchanged: networks are written as
rules, narrowest first, and an import converts them back, older files included.

Decided (2026-12-25): rules that cannot be converted stop working in 0.15. The first
launch lists them once, with what each one did, and the backup keeps them.

## Cleaning up after older versions

**What they leave today** (read from the installer and the code):

- The `.exe` installer copies over an existing install in update mode without
  removing files. `resources\capture_hook.dll` stays, and later keeps the
  uninstaller from removing the folder. MSI, deb, rpm and Arch packages drop files
  of their own that a new version no longer has.
- `capture.json` and `capture_tracking.json` in the data folder.
- Uninstalling 0.14.6 and older, even with "delete app data", leaves passwords in the OS vault
  (service `com.admin.protunel`: one entry per tunnel, `vpn-<id>` per VPN).
- Not the system proxy. Tried on Windows with the released 0.14.6 (2026-12-25):
  uninstalled silently while running with the proxy on, it closed cleanly,
  put `AutoConfigURL` back and removed its backup.

**On update** (new installer, so it covers every old version):

- Done: a post-install hook deletes `capture_hook.dll` (`installer/hooks.nsh`). If a
  program started through capture still holds it, the next update or the
  uninstaller does.
- The service, shortcuts and autostart entry stay.

**On first launch of 0.15**, in this order, each step safe to repeat:

1. Restore the system proxy from its backup.
2. Copy the database (SQLite's own backup, not a file copy), `router.json` and
   `settings.json` to `backups/<version>-<date>/`. Keep the last two.
3. Migrate in one transaction. On failure restore the copy and say so.
4. Only then delete the capture files.

`/protunel.pac` keeps answering through 1.x for browsers set up by hand, with a
note on how to undo that setting.

**On uninstall**

- Done (`erase.rs`, `installer/hooks.nsh`): the `.exe` uninstaller closes protunel
  and runs `protunel.exe --clean-up`, which puts back a proxy that a killed protunel
  left behind. With "delete app data" it also deletes the vault entries, before the
  database that lists them. The service clears its own DNS rules when removed.
- Done: Settings › Backup has "Remove all data": the vault entries first, asking
  whether to go on without them if the vault refuses, then a restart that removes the folders before opening anything.
- The `.msi` has no such checkbox and runs as LocalSystem, which cannot see the
  user's vault or proxy setting, and Linux packages must not touch home folders.
  There, "Remove all data" before uninstalling is the way.

**Going back**: Settings offers to restore a backup. Passwords are not in it; they
stay in the vault, so migration never deletes vault entries.

## Installers

- `.exe`: an Options page before the files are copied (`installer/hooks.nsh`). The
  network service is ticked; the plugins, OpenVPN and FortiGate, are not. The
  chosen plugin ids go to `setup-plugins.txt` in the data folder, and protunel
  installs them at its next launch through the library, with the usual signature
  checks. Silent installs and updates show and do nothing of this.
- `.msi`: always installs the service, for everyone on the machine. It has no
  plugin choice: plugins belong to a user, the package to the machine.
- A plugin added to the library later needs a line in `hooks.nsh`.

## Work plan

1. Uninstall and leftover files. Done.
2. Data model, matcher and migration, with old against new comparison tests. Done
   (`networks.rs`). It runs the first time Full mode is in use; an install only ever
   used in Simple mode keeps its rules.
3. DNS in the Windows service. Done (tun-mode.md).
4. The new screens. Done. Tried on Linux on Arch with Hyprland (2026-12-25), with a
   made-up 0.14.6 configuration and SSH servers in containers; no real VPN.
   Tried again on Windows after the Linux work (2026-12-26), with a stand-in SSH
   server: the switch, a port change, both modes, a taken port, killing the engine,
   the service and protunel, and the proxy way without the service. The tray's item
   too, on and off, and Exit with the switch on.
5. Linux: the card and names. Built (tun-mode.md, "Linux"), for the packages; the
   AppImage keeps the address. The packages tried on Ubuntu 24.04 and Fedora 45 in
   virtual machines (2026-12-26): install, update from the released 0.14.6 (connections,
   passwords, settings and trusted servers stay, rules convert), the switch, removal.
   "Remove all data" tried on Arch in a home of its own, with the vault open and
   locked. Left to do: a real VPN with names only its DNS knows, a real change of
   Wi-Fi, Tailscale logged in.
6. Update tests on Windows, done (2026-12-26): released 0.10.0, 0.13.0 and 0.14.6 in
   Full mode, 0.10.0 and 0.13.0 in Simple mode, each running with its proxy on and
   replaced by the new installer with the updater's own arguments. Connections,
   passwords, trusted servers and autostart stay, rules convert (not in Simple
   mode), `capture_hook.dll` goes, and the person's own proxy setting comes back on
   exit. Made-up data on a developer's machine, without VPNs, not a clean Windows;
   the download inside the app was not part of it. The released 0.14.6 `.msi` to a new
   one, in Full mode: the same, and the update installs the network service, so the
   switch moves from the proxy to the card by itself. Uninstalling the `.msi` leaves a
   person's start-with-Windows entry, pointing at nothing. Left: release 0.15.

## Decisions needed

1. Settled: rules that cannot be converted are dropped at 0.15.
2. Settled: without the service the switch uses the system proxy, for browsers and
   apps that follow it, and offers "Open to all apps", which installs the service.
3. Settled: no separate patch. The proxy problem it was for does not happen.
