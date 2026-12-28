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

- Both sides are merged and pushed: Simple mode's new window (Windows), the review
  fixes and the helper's own guard (Linux), and the fixes in `2b3856e`.
- Next: the Linux session, with the full trial below.
- Nobody is in the middle of anything.

## To do

### Linux

- [ ] The ignored tests, in `crates/protunel-tun`:
      `cargo test --features helper --test linux -- --ignored`. Not run since `2b3856e`.
- [ ] Full trial with a tunnel whose network is wider than the local one and holds it,
      such as `192.168.0.0/16` around `192.168.1.0/24`:
  - `ip route get` for a machine on the local network names the Wi-Fi or Ethernet card,
    and it still answers a ping; an address elsewhere in the `/16` names `protunel0`.
  - A program without proxy settings reaches a service behind the tunnel.
  - The same after changing to another Wi-Fi with the switch on.
  - With the switch off, `protunel0` is gone.
- [ ] A real VPN with names only its DNS knows; Tailscale logged in.
- [ ] Simple mode, never tried on Linux.

### Windows

- [x] The local network stays out of the card (`tun-mode.md`, 2026-12-28).
- [ ] Once more with a complete installer, engine included, before the release. The
      Windows machine has no clang, llvm-ar or make, so its engine is an empty stand-in.
- [ ] An account without administrator rights; sleep and wake.
- [ ] Simple mode with a real VPN.
- [ ] Full mode on a computer with a proxy or PAC address of its own
      (`simple-mode.md`, "Open question for Full mode").

### Release

- [ ] Pull request into `master`, then `bun run bump 1.0.0`, tag, publish the draft.

## For the owner to decide

- Approving names and public ranges for the helper before 1.0 (`tun-mode.md`,
  section 4)? Proposed, not built: today no password is asked when a name or range is
  added. What is built is `plan::guard`, which only keeps local networks, name servers
  and gateways out.
- Code signing for the Windows installers before 1.0?

## Log

Newest first, one line each.

- 2026-12-28, Windows: reviewed and merged the Linux commits, fixed four findings
  (`2b3856e`), tried the real card.
- 2026-12-28, Linux: review fixes (`77edfaa`), the approval proposal (`4ee2bb9`),
  `plan::guard` (`850b08e`).
- 2026-12-26, Windows: Simple mode's new window (`ae63dde` to `9f7f021`).
