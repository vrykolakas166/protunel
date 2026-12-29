<p align="center">
  <img src="src-tauri/icons/128x128.png" alt="protunel icon" width="96">
</p>

<h1 align="center">protunel</h1>

<p align="center">
  Desktop SSH tunnel manager, VPN client and terminal for Windows and Linux.
</p>

<p align="center">
  <a href="https://github.com/vrykolakas166/protunel/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/vrykolakas166/protunel?style=flat"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/github/license/vrykolakas166/protunel?style=flat"></a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20x86__64-lightgrey?style=flat">
</p>

protunel manages SSH tunnels and VPN connections (OpenVPN, FortiGate SSL VPN) for Windows and Linux (x86_64). Add a connection, switch it on, and reach internal sites through it: each connection lists the networks it leads to, and one switch opens them to the programs on your computer. No PuTTY or plink. The same hosts open in a tabbed, split-pane SSH terminal with broadcast typing.

Contents: [Download](#download) | [Features](#features) | [Installation](#installation) | [Linux notes](#linux-notes) | [Internal networks](#internal-networks) | [SSH terminal](#ssh-terminal) | [Export and import](#export-and-import) | [FAQ](docs/faq.md) ([Tiếng Việt](docs/faq.vi.md)) | [License](#license)

## Download

Get the latest build from the [Releases page](https://github.com/vrykolakas166/protunel/releases/latest).

| Platform | Package | Updates |
| --- | --- | --- |
| Windows | `.exe` installer or `.msi` | In-app |
| Arch Linux and derivatives | Signed pacman repo (one-line installer) | `pacman -Syu` |
| Debian / Ubuntu | `.deb` | Manual |
| Fedora / openSUSE | `.rpm` | Manual |
| Other Linux | AppImage | In-app |

## Features

### Tunnels

- Password, private-key or SSH-agent authentication (Pageant on Windows, `$SSH_AUTH_SOCK` on Linux).
- Static local port forwards (`-L`). One [local SOCKS5 address](#the-local-address) serves all connections.
- Jump tunnels: a tunnel connects through another tunnel's live session. Connecting the inner one dials the whole chain.
- Auto-reconnect with backoff, keepalive dead-peer detection, and local ports held across outages.
- Live per-tunnel stats, connect/disconnect all, search, clone and drag to reorder.
- Host groups, shown as sections in the tunnel list and the terminal; import sessions, folders and saved passwords from WinSCP.

### VPN

- OpenVPN and FortiGate SSL VPN, through plugins that protunel downloads and checks. No separate VPN program to install.
- Several VPNs and SSH tunnels at the same time, each carrying only its own networks. An SSH tunnel can go through a VPN.
- A VPN connects by itself when a program needs its networks, and asks for a password or one-time code when the server wants one.

### Internal networks

- Each SSH or VPN connection lists the address ranges and domains it leads to. The narrowest one wins.
- One switch. A virtual network card opens those networks to every program, with no setup in the program.
- One local SOCKS5 address for command-line tools and programs with their own proxy setting.
- Simple mode, for people who only open internal sites: import the administrator's file, turn on one switch.

### Terminal

- Separate window with tabs and drag-to-split panes.
- Broadcast typing to many servers at once.
- Watch many servers in one tab: tile evenly, sync scroll, new-output markers and output/silence alerts.
- File panel (SFTP) for the server of the shell you are in: browse, edit, upload and download.
- Reuses the tunnel's live session.

### Security

- TOFU host-key verification. Unknown keys prompt with the fingerprint, and mismatches are rejected rather than silently trusted. A known-hosts manager lets you review and revoke keys.
- Secrets (passwords, key passphrases) live in your OS vault, never in the app's own database. This is Windows Credential Manager, or the Secret Service (GNOME Keyring, KWallet) on Linux.
- Encrypted config export and import.
- Signed auto-updater.

### Interface

- 189 colour themes with hover preview, or follow Windows with your own light/dark pair.
- System tray toggles, hide-to-tray, single-instance and OS notifications.
- Guided tour.

## Installation

### Windows

Download `protunel_<version>_x64-setup.exe` (or the `.msi`) from [Releases](https://github.com/vrykolakas166/protunel/releases/latest) and run it. New versions are offered inside the app.

The `.exe` has an Options page: install the network service, which opens your internal networks to every program (see [On Windows](#on-windows)), and choose the OpenVPN and FortiGate plugins, which protunel downloads when it first starts. The `.msi` always installs the service.

To uninstall, remove protunel like any other program, and answer **Yes** when Windows asks for administrator permission: that removes the network service too. A checkbox in the `.exe` uninstaller also deletes your connections, passwords, settings and plugins. With the `.msi`, use Settings › Backup › **Remove all data** first.

### Arch Linux and derivatives

```sh
curl -fsSL https://raw.githubusercontent.com/vrykolakas166/protunel/master/packaging/arch/install.sh | sudo bash
```

This adds protunel's signed package repo and installs the app. Find it in your app launcher. Updates arrive with your normal `sudo pacman -Syu`.

<details>
<summary>Install by hand</summary>

Packages and the repo database are signed with the repo key `017C5997B8FE5A79784BA2C29A38E414ECE95901` ([`packaging/arch/protunel-repo.asc`](packaging/arch/protunel-repo.asc)).

1. Trust the key:

   ```sh
   curl -fsSL https://raw.githubusercontent.com/vrykolakas166/protunel/master/packaging/arch/protunel-repo.asc \
     | sudo pacman-key --add -
   sudo pacman-key --lsign-key 017C5997B8FE5A79784BA2C29A38E414ECE95901
   ```

2. Create `/etc/pacman.d/protunel.conf`:

   ```ini
   [protunel]
   SigLevel = Required
   Server = https://github.com/vrykolakas166/protunel/releases/download/pacman-repo
   ```

   Then add this line at the end of `/etc/pacman.conf`:

   ```ini
   Include = /etc/pacman.d/protunel.conf
   ```

3. Install the package:

   ```sh
   sudo pacman -Syu protunel-bin
   ```

</details>

<details>
<summary>Uninstall</summary>

This removes the app, the repo entry and the key.

```sh
curl -fsSL https://raw.githubusercontent.com/vrykolakas166/protunel/master/packaging/arch/install.sh | sudo bash -s -- --uninstall
```

</details>

<details>
<summary>If the repo blocks pacman -Syu</summary>

If the repo is unreachable and blocks `sudo pacman -Syu`, switch it off:

```sh
curl -fsSL https://raw.githubusercontent.com/vrykolakas166/protunel/master/packaging/arch/install.sh | sudo bash -s -- --disable
```

Turn it back on with `--enable` instead of `--disable`.

</details>

### Debian, Ubuntu and derivatives

Download `protunel_<version>_amd64.deb` from Releases, then:

```sh
sudo apt install ./protunel_<version>_amd64.deb
```

<details>
<summary>Updates</summary>

There are no automatic updates. Download the new `.deb` to upgrade, or use the AppImage, which updates itself.

</details>

### Fedora, openSUSE and derivatives

Download `protunel-<version>-1.x86_64.rpm` from Releases, then:

```sh
sudo dnf install ./protunel-<version>-1.x86_64.rpm     # Fedora
sudo zypper install ./protunel-<version>-1.x86_64.rpm  # openSUSE
```

<details>
<summary>Updates</summary>

There are no automatic updates. Download the new `.rpm` to upgrade, or use the AppImage.

</details>

### Any Linux: AppImage

Download `protunel_<version>_amd64.AppImage` (needs `fuse2`), then:

```sh
chmod +x protunel_<version>_amd64.AppImage
./protunel_<version>_amd64.AppImage
```

<details>
<summary>Updates and caveats</summary>

The AppImage updates itself from inside the app. It bundles its own WebKit, which can misbehave on rolling distros. On Arch, prefer the package above.

</details>

## Linux notes

- Vault: needs a running Secret Service (`gnome-keyring`, or KeePassXC with Secret Service on). The app checks at startup and shows the fix if it is missing.
- Tray: StatusNotifierItem. Works on KDE, XFCE and waybar's `tray` module. GNOME needs the AppIndicator extension. Without a tray protunel still runs, and closing its window quits it. Left-click toggles the window.
- Internal networks: the switch needs polkit (`pkexec`) and an installed package. The AppImage has no switch.
- Without the switch: there is no system-wide proxy setting to write, so Settings › Network provides ready-to-paste lines instead. These are `env` lines for Hyprland's config (`hyprland.lua` or `hyprland.conf`, or `export` for a shell profile), a Chromium flag, and Firefox steps, all filled in with the router port.
- Browsers: point them at `http://127.0.0.1:1090/protunel.pac` (the router port, which answers this one URL itself). While protunel runs they reach your internal networks; once it is closed they connect directly, so nothing needs switching back. Firefox takes it under Network Settings, Chromium-based browsers via `--proxy-pac-url`. They do not accept a `file://` PAC.
- Hyprland: ignores XDG autostart. Settings shows the line to add to its config when start-at-login is on. On the NVIDIA driver the app disables WebKit's DMA-BUF renderer itself, which otherwise draws a blank window.
- Laggy window on Wayland: if the log shows `Disabled hardware acceleration because GTK failed to initialize GL: No available configurations for the given pixel format`, GTK3 found no usable EGL config, so WebKit draws everything on the CPU. Running through XWayland restores acceleration. Use `exec-once = env GDK_BACKEND=x11 protunel` in `hyprland.conf`, or copy protunel's `.desktop` file to `~/.local/share/applications/` and set `Exec=env GDK_BACKEND=x11 protunel`.

## Internal networks

Edit a connection and list the networks it leads to, one per line:

| Example | Covers |
| --- | --- |
| `10.20.0.0/16` | An IPv4 or IPv6 range |
| `10.20.5.7` | One address |
| `corp.example` | A domain and everything under it |

The narrowest network wins: `10.20.5.0/24` over `10.20.0.0/16`, `git.corp.example` over `corp.example`. A network belongs to one connection; saving it on another asks first. Networks under Settings › Network › "Always direct" never go through a connection. Everything else goes direct.

"Internal network access" in the main window turns it all on. A connection that is needed comes up by itself, and the request waits until it is authenticated.

### On Windows

With the protunel network service installed, every program is covered. protunel creates a network card, `protunel0`, and routes the listed ranges into it. Windows is told to look the listed domains up through protunel, also when only the VPN's or server's own DNS knows them. Other traffic is not touched, and the card, its routes and its DNS rules go away when the switch is turned off or protunel closes. The service runs only while the switch is on. Installing it needs administrator permission once: during setup, or later with "Open to all programs".

Limits: TCP over IPv4 only (no UDP or ping). A browser set to always use its own secure DNS cannot find internal names unless you add an exception there. Networks this computer is already attached to are skipped.

Without the service, the switch uses the Windows proxy setting, which browsers and many programs follow. protunel serves a PAC script and sets only WinINET's `AutoConfigURL`. It restores the setting when the switch is turned off or the app exits, and on the next start after a crash. That script has no `DIRECT` fallback, so a stopped protunel fails closed.

### On Linux

Installing the package needs an administrator password. After that the person at the computer turns the switch on without one, except once for each new domain or public range (see [Approval](#approval)). Over SSH, or in a copy you built yourself, your system asks each time. A small helper creates the card `protunel0`, its routes and its name lookups, and ends when the switch is turned off or protunel closes. Nothing stays installed or running, and no setting of yours is changed. If the switch was on, it comes back on with protunel.

This also means that any program you run can start that helper, and so redirect private ranges and what you already approved, without a password. To be asked each time, put this in `/etc/polkit-1/rules.d/10-protunel.rules`:

```js
polkit.addRule(function (action) {
  if (action.id == "com.admin.protunel.network") return polkit.Result.AUTH_ADMIN;
});
```

Listed domains are looked up through protunel: with systemd-resolved, by telling it which domains belong to the card; otherwise with an nftables rule (Linux 5.12 or later) that covers the servers in `/etc/resolv.conf`.

The limits above apply too. If a connection to an address inside a listed network has to go direct and the log asks for `rp_filter`, your system drops such answers: set the named setting to 2.

### Approval

When the switch opens networks to every program, domains and public ranges need an administrator's yes once per account. protunel asks right after you turn the switch on or save new networks, and lists what is still waiting. Private ranges (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10`) and names under `.internal` and `.home.arpa` need none.

### The local address

`127.0.0.1:1090` (Settings › Network) is a SOCKS5 proxy that follows the same networks and is open whenever protunel runs: `curl --socks5-hostname 127.0.0.1:1090 ...`. It only listens on this computer.

The same port serves a script at `http://127.0.0.1:<port>/protunel.pac`, for browsers configured by hand (mainly on Linux). That copy ends `; DIRECT`: with protunel closed the browser connects directly, as if no proxy were set. Browsers keep a failed proxy marked bad for a while (Firefox: `network.proxy.failover_timeout`, 30 minutes by default), so after starting protunel again, lower that value or restart the browser to reach internal sites right away. While protunel is closed, any local program could bind that port and serve its own PAC; on a machine shared with other users, prefer the manual SOCKS setting.

### DNS

Names are sent unresolved to the SSH server, which resolves them (`ssh -D` behavior), so internal names work. Use `--socks5-hostname`, not `--socks5`. A VPN resolves names with its own DNS servers.

A name that matches no listed domain is looked up once on this computer, only to see whether its address is in a listed range. The connection still carries the name.

## SSH terminal

The Terminal button in the header opens a separate window (**Ctrl+T** opens it and hides the main window). Every tunnel is a host there (leave its networks empty if you only want a shell); right-click a host or a pane for **Edit host…**. Drag the sidebar's right edge to resize it.

A terminal opens a PTY channel on the tunnel's existing session, connecting it and its jump chain if needed. It therefore shares credentials, host-key checks and the connection itself. If the session drops, press Enter to reconnect.

- Tabs and split panes: drag a host from the sidebar tree, a tab, or a pane header onto any edge of a pane to split it (a preview shows where it lands). Drop on the tab bar for a new tab. Moving a pane never restarts its shell. Drag dividers to resize, double-click to even them out.
- Broadcast: type into every pane of a tab at once, with per-pane opt-out. Multi-line pastes to several servers ask first. It pauses while a pane is zoomed.
- Several servers in one tab: pick hosts in the sidebar's select mode (or Ctrl/Shift+click), or right-click a jump host for "open with its children", and they open as one tiled tab with broadcast off.
- Layout menu: tile evenly (Ctrl+Shift+G) or equalize splits, each with a 5 s Undo, and sync scroll, so scrolling one pane scrolls the others to the same place.
- Watching: a pane you are not looking at gets a hollow ring when new output starts after a quiet spell. Right-click a pane header to be notified on output or after 30 s of silence; a fired alert shows as an amber bell. Notifications name the host, never the output.
- Optional dimming of unfocused panes (Settings › Terminal).
- xterm.js with WebGL rendering. Mouse apps (htop, mc, vim) work.
- Echo latency and throughput are shown in the footer.

| Keys | Action |
| --- | --- |
| Ctrl+C | Always SIGINT |
| Select text / Ctrl+Shift+C | Copy |
| Ctrl+Shift+V / right-click | Paste |
| Ctrl+Shift+D / Ctrl+Shift+E | Split right / down with the same host |
| Alt+arrows | Move focus between panes |
| Ctrl+Shift+Z | Zoom pane |
| Ctrl+Shift+G | Tile panes evenly (press again to undo) |
| Ctrl+Shift+B | Toggle broadcast |
| Ctrl+Shift+W | Close pane |
| Ctrl+Shift+O | File panel of this shell (again: back to the shell) |
| Ctrl+Shift+K | Find host |
| Ctrl+Tab, Ctrl+1 to Ctrl+9 | Switch tab |

Shortcuts stay off plain Ctrl+letter, which belongs to the shell.

### File panel

The folder icon on a pane's header (or the toolbar, or Ctrl+Shift+O) opens the files of that shell's server over SFTP on the same session. It opens in the shell's folder when the prompt shows it (`user@host:/path$`) or the shell reports it (OSC 7), otherwise in the login folder.

- A floating panel per shell: keep typing in the shell while it is open. Drag its header anywhere, or let it snap to a corner of its shell; resize from any edge or corner; maximize with its button or a double-click on the header. Each panel stays bound to the shell that opened it, and its header shows `user@host` so files never go to the wrong server.
- Create, rename, delete, copy/cut/paste, properties, and a filter. Deleting a folder says how many files go; large deletes ask for the name. Servers have no trash.
- Text files up to 2 MB open in an editor (Ctrl+S saves; if someone changed the file meanwhile you are asked before overwriting). Bigger logs: view the last 1 MB. Images preview up to 10 MB. Anything else: download, or open a temporary copy with the system app.
- Upload: drop files or folders from your file manager onto the panel (it shows where they will land), or use the upload button. If a name is taken, you choose for each file: skip, replace or keep both.
- Download goes to your Downloads folder and never overwrites a local file; "Download to folder…" (the arrow next to Download, or the right-click menu) asks where and remembers the folder. Transfers keep running when the panel is closed (see the footer).
- Drag rows between panels or onto a folder row. On the same server a drop moves (hold Ctrl to copy). Onto another server it always copies, and Copy in one panel then Paste in another does the same. The copy goes straight from server A to server B when A can log in to B with a key (rsync, or scp); otherwise it passes through this computer, and the panel offers to type `ssh-copy-id` into A's shell (you press Enter) so the next copy is direct.
- Windows: drag rows out of the window onto Explorer, the Desktop or any app that takes files. The copy starts at the drop, shows in Explorer's progress dialog and in the panel's queue, and can be cancelled from either.
- You act as the SSH user: no sudo.

| Keys (in the panel) | Action |
| --- | --- |
| Enter / Backspace | Open / up one folder |
| F2, Del | Rename, delete |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy, cut, paste |
| Ctrl+Shift+N | New folder |
| Alt+Enter | Properties |
| Ctrl+L, Ctrl+F | Type a path, filter |
| Esc | Step back; closes the panel last |

## Export and import

Settings › Backup › **Export** writes one JSON file: tunnels, forwards, networks, settings (including theme), known hosts and, for VPNs, the plugin, its shared settings and the networks. It never holds a VPN profile, user name or password: each person adds their own. Terminal hosts are tunnels, so they are included. Tunnels are written in display order, and new ones are imported in that order.

Secrets are handled separately. With a blank passphrase, passwords and key passphrases are not written. They stay in the OS vault, so the file is safe to share. With a passphrase, they go in a sealed block: Argon2id derives the key, AES-256-GCM seals it, and each export uses a fresh salt and nonce. There is no recovery if the passphrase is forgotten.

Import shows a preview and is section-scoped:

- Tunnels match by id (update in place) or by name. Jump hosts imported under a new id take the hosts that go through them along. On a name conflict you can replace the tunnel or import it alongside as `... (imported)`.
- Networks replace the existing ones rather than merge, and rules from older versions are converted. Their connections are rewritten to follow any re-id'd tunnel.
- Known hosts merge, and your existing entries win (TOFU).

### From WinSCP

Settings › Backup › Import from WinSCP reads a `WinSCP.ini` (WinSCP: Tools › Export/Backup configuration). Session folders become groups and WinSCP tunnels become jump hosts, matched to hosts you already have when the address and user agree. Each session's remote directory is kept as a bookmark. The preview shows which sessions are new, which are already here (skip, or only move them into the folder's group), and names that don't match where they connect. Saved passwords go straight into the OS vault and never reach the window. Host keys are not imported: each server is still confirmed on first connect. A configuration protected by a WinSCP master password can't be read. Delete the exported file afterwards, since anyone holding it can read every saved password.

## License

[GPL-3.0](LICENSE)
