# Handover between the Windows and Linux sessions

Where the work on 0.15.0 stands, for whichever session goes on next. Branch:
`all-apps-windows`. Remove this file before 0.15.0 is released.

**How to use it**

1. Before starting: `git pull --rebase`, then read this file.
2. Before stopping: update "Now", tick or add tasks, add a line to the log, and push
   it together with the work. Work that is not pushed does not exist for the other side.
3. Keep results and designs in their own documents (`tun-mode.md`, `one-switch.md`,
   `simple-mode.md`) and only point to them here.
4. The repository is public: no server names, addresses or passwords.

## Now

Updated 2026-12-29 by the Linux session.

- A review of wording and UX of the whole app led to a round of fixes (log, 2026-12-29).
  They passed the tests; nobody has looked at them in the running app yet. See "After the
  review" below for what to try on Windows.

- The full trial on Linux passed, in a virtual machine (`tun-mode.md`, `simple-mode.md`).
- The Windows trials before 1.0.0 are over: what was tried passed, with three fixes on the
  way (log, 2026-12-29). What was not tried is listed under "Left to the user test"; the
  owner accepts it for 1.0.0, and a group of users tests the app next.
- Domains and public ranges now need an administrator's approval once (`tun-mode.md`,
  section 4). Tried on both systems, on Windows with the complete installer.
- Simple and Full mode changed on 2026-12-28 (`f054bb2` to `da1a773`): what the switches do,
  the VPN rows, "Reconnect now". Tried on Windows; on Linux nobody has looked at them.
- What a switch does now. Simple mode: a VPN's own switch connects it and opens its
  networks; the big switch is for tunnels and is not shown with VPNs only. Full mode: the
  switch only opens the way, and a VPN connects with the first connection that needs it.

## To do

### Linux

- [x] The ignored tests, with and without systemd-resolved.
- [x] Full trial with a tunnel whose network holds the local one, Full and Simple mode
      (`tun-mode.md`, `simple-mode.md`, 2026-12-28).
- [ ] A real VPN with names only its DNS knows; Tailscale logged in.
- [ ] Once on a real desktop: Wi-Fi, a tray, a browser.
- [ ] Both windows after the changes of 2026-12-28 (see "Now"), the tray's items included:
      with VPNs only, Simple mode has no "Internal network" item.

### Windows

- [x] The local network stays out of the card (`tun-mode.md`, 2026-12-28).
- [x] Approval by the service program itself (`tun-mode.md`, section 4, 2026-12-28).
- [x] Approval from the app, with the complete `.exe` installer and engine (`tun-mode.md`,
      section 4, 2026-12-28). DBeaver reached a real server. Ping does not work, as designed.
- [x] A start that failed does not ask for approval later (2026-12-29): protunel's port taken,
      a domain waiting. Nothing opened by itself, only after the switch was turned on again.
- [x] Both installers built as 1.0.0 (2026-12-29). `.exe` over 0.14.6: connections and
      passwords kept, the enabled rule became a network, a backup was made, browser and
      DBeaver worked; uninstalled clean. `.msi`: installed, card up and down, then uninstalled
      with the card up: no service, card, folder or proxy left. Browser and DBeaver were not
      repeated with the `.msi`. To build here: clang, llvm-ar and make are in conda's `pkgs`
      folder; put them on `PATH`, set `LLVM_BIN`, and turn `createUpdaterArtifacts` off, which
      needs the signing key.
- [x] Simple and Full mode with real VPNs, and "Reconnect now" (the owner, dev mode,
      2026-12-28).
- [x] A VPN with a wrong password, Full mode, switch on (2026-12-29, a test server that counts
      and refuses): one sign-in, none more for 40 calls into its network and an SSH tunnel
      that kept trying; "Reconnect now" and a newly saved password one each. Not tried: the
      right password after a wrong one.
- [x] A proxy and a PAC address of the computer's own (2026-12-29, made-up ones, Full mode
      without the network service): back as they were after the switch was turned off and
      after quitting.

### After the review of 2026-12-29 (Windows)

- [ ] Uninstall the `.exe` and answer "No" to UAC: a box offers Retry, Ignore and Abort. Abort
      keeps protunel whole, Retry asks again, Ignore uninstalls and leaves the service. The
      service is now removed before `--clean-up` runs. Only compiled so far.
- [ ] protunel in the tray, switch on, a program calls into the network of a VPN that needs a
      password or one-time code: the main window comes up with the question.
- [ ] Exit in the tray with an unsaved file in the terminal's editor: the terminal window
      comes up and asks; protunel keeps running until Exit is chosen again.

### Left to the user test

Not tried on Windows. The owner accepts them for 1.0.0.

- [ ] Change of network with a tunnel on. Windows reads its cards with code of its own; if
      that fails, a tunnel comes back after a minute, as before.
- [ ] Sleep and wake with the switch, a tunnel and a VPN on: all of them and the Internet
      should be back within a minute or so.
- [ ] An account without administrator rights: approve with an administrator's password, and
      cancel, which the app should take as a no.
- [ ] "No" in the approval window, in the app. The fix (`3d648c4`) was tried with the service
      program alone.

### Release

- [x] Pull request into `master` (#14, 2026-12-29).
- [ ] Try "After the review" above, then `bun run bump 0.15.0`, tag, publish the draft.

## For the owner to decide

Nothing open.

Decided 2026-12-29: this release is 0.15.0, not 1.0.0. Older entries here still say 1.0.

Decided 2026-12-28:

- No code signing, the app is for personal use.
- VPNs do not notice a change of network as fast as tunnels do, and stay so for 1.0. The
  plugin holds the connection, so protunel could only restart it: a new sign-in (a one-time
  code each time), every connection through it cut, and only a guess at the address it left
  from. "Reconnect now" is there instead. Later perhaps: tell the plugin to reconnect and
  keep its session, which changes the protocol and both plugins.

## Log

Newest first, one line each.

- 2026-12-29, Linux: PR #14 merged. README says what 0.15.0 does (VPNs, installer, export).
- 2026-12-29, Linux: fixes after the wording and UX review: questions raised in the tray open
  the window, unsaved edits are asked about before quitting, an import never replaces with a
  part the file does not hold, Simple mode with VPNs only has the address check, Escape closes
  only the top dialog, and wording. The installer stays in English (the owner).
- 2026-12-29, Windows: the trials before 1.0.0, done with the owner. Fixed on the way: a new
  VPN takes its networks in the same form (`59005cc`), the sign-in window says when the
  password was refused (`5fd0d95`), and "No" in the Windows approval window is no longer
  reported as a failed installer (`3d648c4`).
- 2026-12-28, Linux: `docs/faq.md` and `docs/faq.vi.md`: keep both in step with what the
  app does and with its button names. The test in `3f9640e` did not compile on Windows,
  fixed.
- 2026-12-28, Linux: reviewed the Windows session's work. An SSH tunnel through a refused
  VPN still signed in again at every try; the check is now in `vpn::ensure_stack`, for
  programs and tunnels alike. New settings, a new profile or the missing plugin clear the
  error, and so does Simple mode's switch, whose "Reconnect now" did nothing once off.
- 2026-12-28, Windows: reviewed the switches. A VPN that ended with an error (a refused
  password) signed in again for every connection to its networks; it now waits for the
  person. Simple mode's big switch no longer stays on where it is not shown. The tour has a
  VPN step and says what the switch does now.
- 2026-12-28, Windows: a VPN that is down or waiting for its next try has "Reconnect now", in
  both modes (`741d025`). Fast reconnecting after a change of network decided against.
- 2026-12-28, Windows: Full mode's switch no longer connects every VPN; one connects when a
  program needs it, or at launch if chosen in Settings > Network (the owner's wish).
- 2026-12-28, Windows: Simple mode lists and adds VPNs as Full mode does, under its own big
  card, then the routed tunnels. With VPNs only there is no big switch: each VPN's own does
  it all (the owner's wish).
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
