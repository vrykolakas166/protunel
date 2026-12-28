# Handover between the Windows and Linux sessions

Where the work on 1.0 stands, for whichever session goes on next. Branch:
`all-apps-windows`. Remove this file before 1.0 is released.

**How to use it**

1. Before starting: `git pull --rebase`, then read this file.
2. Before stopping: update "Now", tick or add tasks, add a line to the log, and push
   it together with the work. Work that is not pushed does not exist for the other side.
3. Keep results and designs in their own documents (`tun-mode.md`, `one-switch.md`,
   `simple-mode.md`) and only point to them here.
4. The repository is public: no server names, addresses or passwords.

## Now

Updated 2026-12-28 by the Windows session.

- The full trial on Linux passed, in a virtual machine (`tun-mode.md`, `simple-mode.md`).
- Next: what is left needs real machines and accounts, or the owner's decision (below).
- Domains and public ranges now need an administrator's approval once (`tun-mode.md`,
  section 4). Tried on both systems, on Windows with the complete installer.
- Nobody is in the middle of anything.

## To do

### Linux

- [x] The ignored tests, with and without systemd-resolved.
- [x] Full trial with a tunnel whose network holds the local one, Full and Simple mode
      (`tun-mode.md`, `simple-mode.md`, 2026-12-28).
- [ ] A real VPN with names only its DNS knows; Tailscale logged in.
- [ ] Once on a real desktop: Wi-Fi, a tray, a browser.

### Windows

- [x] The local network stays out of the card (`tun-mode.md`, 2026-12-28).
- [x] Approval by the service program itself (`tun-mode.md`, section 4, 2026-12-28).
- [x] Approval from the app, with the complete `.exe` installer and engine (`tun-mode.md`,
      section 4, 2026-12-28). DBeaver reached a real server. Ping does not work, as designed.
- [ ] A start that failed must not ask for approval later (`91b7b59`, no test of its own):
      with a domain waiting and protunel's port taken by another program, turn the switch
      on, then free the port. No dialog may open by itself.
- [ ] Change of network with a tunnel on: only tried on Linux. The owner skipped it here,
      since it cuts their own connection. Windows reads its cards with code of its own; if
      that failed, a tunnel would come back after a minute, as before.
- [ ] The same installer once more after the version bump, and the `.msi`. To build it here:
      clang, llvm-ar and make are in conda's `pkgs` folder; put them on `PATH`, set
      `LLVM_BIN`, and turn `createUpdaterArtifacts` off, which needs the signing key.
- [ ] An account without administrator rights; sleep and wake.
- [ ] Simple mode with a real VPN. Also new there: turning a switch on asks to approve
      domains. Not tried in the app yet.
- [ ] Full mode on a computer with a proxy or PAC address of its own
      (`simple-mode.md`, "Open question for Full mode").

### Release

- [ ] Pull request into `master`, then `bun run bump 1.0.0`, tag, publish the draft.

## For the owner to decide

Nothing open.

Decided 2026-12-28: no code signing, the app is for personal use.

## Log

Newest first, one line each.

- 2026-12-28, Windows: Full mode's switch no longer connects every VPN; one connects when a
  program needs it, or at launch if chosen in Settings > Network (the owner's wish).
- 2026-12-28, Windows: Simple mode lists and adds VPNs as Full mode does, under its own big card, then the routed
  tunnels. With VPNs only there is no big switch: each VPN's own does it all (the owner's wish).
- 2026-12-28, Windows: with networks behind a VPN only, Simple mode stayed at "Connecting"
  for the terminal's tunnels; found by the owner, fixed. WinSCP import hidden there.
- 2026-12-28, Windows: Simple mode asks for approval by itself when a switch is turned on;
  looked at every Settings page with made-up data, two small layout fixes.
- 2026-12-28, Windows: the owner tried the complete installer, approval and DBeaver included:
  all as expected.
- 2026-12-28, Windows: reviewed the approval and reconnecting, tried approval with the real
  service, and stopped a failed start from asking later by itself (`91b7b59`).
- 2026-12-28, Linux: tunnels reconnect about 10 s after a move to another network.
- 2026-12-28, Linux: approval of domains and public ranges, tried in the virtual machine.
- 2026-12-28, Linux: tried the whole app in a virtual machine, all passed; the helper's
  test now has a network around the local one.
- 2026-12-28, Windows: reviewed and merged the Linux commits, fixed four findings
  (`2b3856e`), tried the real card.
- 2026-12-28, Linux: review fixes (`77edfaa`), the approval proposal (`4ee2bb9`),
  `plan::guard` (`850b08e`).
- 2026-12-26, Windows: Simple mode's new window (`ae63dde` to `9f7f021`).
