# Changelog

What changed in each release of protunel, for the people using it. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions
follow [Semantic Versioning](https://semver.org/). Vietnamese:
[CHANGELOG.vi.md](CHANGELOG.vi.md). Releases before 0.10.0 are described on the
[GitHub releases page](https://github.com/vrykolakas166/protunel/releases).

## [Unreleased]

## [0.15.1] - 2026-12-30

### Fixes

- Terminal: with several shells in one tab, a shell whose pane was resized while it was still connecting drew the cursor and long commands in the wrong place.
- Terminal: while broadcasting, a program's question to one pane's terminal (such as the cursor position) was answered to every shell, which could type stray characters into the others. Mouse clicks inside a program now also stay in their own pane.

## [0.15.0] - 2026-12-29

### Highlights

- One switch, "Internal network access", replaces the Router panel in Full mode. Each SSH or VPN connection now lists the networks it leads to: address ranges and domains, which include their subdomains. The narrowest network wins, so there is no rule order to keep.
- On Windows the switch opens those networks to every program, with no setup in the program (TCP over IPv4). This needs the protunel network service, installed once with administrator permission. Without it, browsers and programs that use the Windows proxy still work, and protunel offers to open the networks to all programs.
- On Linux the same switch opens your internal networks to every program (.deb, .rpm and Arch packages). It needs no password beyond the one for installing the package, except once for each domain or public range, and nothing keeps running once it is off. The AppImage has no switch: programs use the address in the main window, as before.
- Simple mode has a new window. It says whether internal sites really open: connecting, ready, some won't open, or none, instead of staying green while every server is down. When something fails it says what to do and copies the details for your administrator.
- In Simple mode, "A page won't open?" checks an address you paste: whether it is part of the internal network, whether its server is connected, and whether the site answers.

### Improvements

- Router rules are moved to your connections the first time this version starts. protunel shows once what could not be moved: regular expressions, wildcards inside a name, rules for one port, blocking, turned-off rules and a default route through a connection. A copy of the old configuration is kept in the backups folder.
- Settings has a new Network page: networks that always go direct, the SOCKS5 address for programs with their own proxy setting, and recent connections with the way they took.
- With the switch open to every program, domains and public address ranges need an administrator's approval once. protunel lists the ones that wait and asks for them together. Private ranges such as 10.0.0.0/8 need none.
- Saving a network that already belongs to another connection asks before moving it.
- The tunnel form no longer offers a SOCKS5 port per tunnel. Tunnels that have one keep it until you turn it off.
- The Windows installer (.exe) has a new Options page: install the network service, and pick the OpenVPN and FortiGate plugins, which protunel downloads when it first starts. The .msi installs the network service for everyone on the computer.
- After moving to another network, such as from Ethernet to Wi-Fi, tunnels reconnect in about 10 seconds instead of a minute.
- Process capture has been removed; the new switch replaces it.
- When protunel's local port is in use, the main window says so and offers Retry, and keeps the port you chose.
- On Hyprland, the lines protunel gives you to paste follow the config you have: hyprland.lua or hyprland.conf.
- Settings › Backup has "Remove all data": it deletes every connection, saved password and setting on the computer and starts protunel as if newly installed.
- In Full mode, turning on internal network access no longer connects every VPN. Each one connects when a program first needs its networks. To have them ready beforehand, turn on "Connect VPNs when protunel starts" in Settings › Network.
- A VPN that is down or still trying has a button to reconnect at once, without waiting for the next try.
- Simple mode lists and adds VPNs the way Full mode does. If your networks are reached only through VPNs, the main switch is gone: each VPN's own switch is all you need.
- In Simple mode the switch also opens the internal network to programs other than the browser, where the protunel network service is installed. Internal domains need administrator permission once, asked for when you turn the switch on.
- In Simple mode, setting up from the administrator's file is one step: open it or drop it on the window, enter the passphrase, and the internal network turns on. Your own theme and language stay.
- The Windows uninstaller now says what its checkbox deletes: connections, passwords, settings and plugins.

- Deleting a workspace, or replacing it with the open tabs, asks first.
- Esc closes the dialog on top, and only that one.
- Exporting takes your VPNs' networks and shared settings along unless you choose "Plugin only".

### Fixes

- A VPN's sign-in or an unknown host key now brings the window up when protunel is in the tray. Before, the question waited unseen until it timed out.
- After you cancelled a VPN's certificate question, it did not come back until protunel was restarted.
- Quitting or updating protunel no longer drops unsaved edits in the file editor: it asks about them first.
- Importing a file that was exported without router rules or settings no longer replaces yours with empty ones.
- When a VPN server refuses your password, the sign-in window that opens again now says so.
- A VPN whose sign-in was refused no longer signs in again for every connection to its networks, or for each try of an SSH tunnel through it, which could lock the account. It waits until you reconnect it or change its settings.
- Uninstalling the .exe version with "Delete the application data" ticked left saved passwords in Windows' credential store. They are removed now. With the .msi, use "Remove all data" before uninstalling.
- Uninstalling after protunel had been killed could leave the Windows proxy pointing at it, which cut browsers off.
- protunel's local port could stay closed with "Address already in use" after switching between Simple and Full mode or importing a configuration.
- On Linux desktops without a system tray, such as GNOME without the AppIndicator extension, protunel did not start at all. It also failed at login when it was faster than the desktop's panel. It now starts, and the tray icon appears once there is a tray.

## [0.14.6] - 2026-12-21

### Fixes

- Websites on a VPN's network could not be opened by IP address in some browsers (they went direct and timed out), although SSH to the same server worked.

## [0.14.5] - 2026-12-17

### Improvements

- VPN plugin installs and updates now continue in the background, with progress in the main window footer.

### Fixes

- Installed VPN plugins (OpenVPN, FortiGate SSL VPN) failed to start with a file-check error.

## [0.14.4] - 2026-12-16

### Fixes

- Re-importing a VPN profile that fails part-way no longer leaves the VPN stopped or its routes half-changed.

## [0.14.3] - 2026-12-14

### Fixes

- The dimmed command suggestion in the terminal is no longer cut off: a long one continues on the next line, and one that still does not fit ends in "…".

## [0.14.2] - 2026-12-14

### Improvements
- The Windows installer has its own icon and artwork, and the uninstaller its own icon.

## [0.14.1] - 2026-12-14

### Fixes
- Block as the default router action now also blocks addresses on a VPN’s own network when no rule matches.
- Names sent through a VPN now use only that VPN’s name servers. If lookup fails, the connection stops instead of using your computer’s DNS.
- VPN network rules now check names with that VPN’s name servers, so an unrelated public DNS answer cannot bypass the rule.
- Revoked or changed VPN plugins are stopped before they run, with a reason shown in the app.

## [0.14.0] - 2026-12-14

### Highlights
- Connect to FortiGate SSL VPN: install the FortiGate plugin from Settings › Plugins, then add a VPN with the gateway, port and your account. Works on Windows and Linux.
- The VPN password prompt can show the password and remembers it unless you untick it.

### Improvements
- When turning off a VPN used by SSH tunnels, see which connections will stop and confirm before disconnecting them all.
- Create a VPN by entering its details when the plugin does not need a profile file. Review and trust an unfamiliar server certificate, or inspect a changed certificate before forgetting its saved pin.

## [0.13.0] - 2026-12-09

### Highlights
- **VPN plugins.** Connect to an OpenVPN network from protunel itself, without installing an OpenVPN client: choose New › New VPN… (or drop your `.ovpn` file on the window): the plugin installs from the protunel plugin library in the same step. Each VPN gets its own switch above the tunnel list, several can run at once, and router rules (added from the profile's networks on import) decide which traffic goes through which VPN. Servers on the VPN's own network are reached through it without any rule. Works on Windows and Linux, and nothing changes on the rest of the system: no network adapter, no admin rights.
- **VPN sign-in and team configs.** A VPN that asks for a password or one-time code shows a sign-in box, and can remember the password. Internal names resolve through the VPN's own name servers (or ones you set in the VPN's settings). An exported config can carry its plugins and VPNs without anyone's profile or password: whoever imports it gets the plugin installed and adds their own profile with "Set up", also in Simple mode. SSH tunnels to a server on a VPN's network (a router rule sending it to that VPN) connect through the VPN too, even with the router off.

### Improvements
- Simple mode lists your VPNs with a switch each, separate from Internal network: add one with New VPN, import your own profile, and the VPNs you left on reconnect when protunel starts.
- The Add button is now **New**: a new SSH tunnel or a new VPN (its plugin is installed from the library in the same step). A VPN profile file dropped onto the window is imported too. A VPN takes its profile file's name; if the name is in use, you can replace the existing profile or keep both VPNs. You can also rename a VPN.
- protunel now keeps a log of tunnel, VPN and router activity (`logs/protunel.log` in the app's data folder, never with passwords or keys), so a connection problem can be looked into after the fact.

### Fixes
- Terminal (Linux): middle-clicking a tab to close it no longer pastes into the running shell. A middle click on a shell pastes like a right-click, and still asks before sending several lines to every shell.

## [0.12.2] - 2026-12-02

### Highlights
- Terminal: **Focus enlarge**. In a tab with several shells, the one you are typing into grows (50% by default) and the others make room, gliding smoothly as you move between them. Broadcast keeps every shell at its size. Turn it on and pick the size in Settings › Terminal.
- New features now introduce themselves once, at the moment they would help, with a short tip you can act on or dismiss. Settings › About shows them again.

### Fixes
- Windows: installing an update no longer freezes the app with the installer never starting. If something still goes wrong, the app stays usable and shows the error.

## [0.12.0] - 2026-12-01

### Improvements
- Terminal: many tabs at once are easier to handle. Tabs shrink before the strip scrolls, the active tab always scrolls into view, the mouse wheel scrolls the strip, and the edges fade when there are more tabs.
- Terminal: a button at the end of the tab strip lists every open tab, with a filter, each shell's address, the state of the focused one, and a bell when a tab out of view needs attention.
- Terminal: several tabs on one host are numbered (“web”, “web (2)”), and a tab's tooltip shows user@host of every pane.
- Terminal: the active tab runs into its panes as one block; the other tabs are dimmed and outlined.

### Fixes
- Terminal: with many shells open, a pane could switch to a different text renderer for good, or show characters in the wrong colours until redrawn.
- Dialogs give the keyboard back to whatever had it when they close, and keystrokes no longer slip into a shell behind one that just opened.

## [0.11.0] - 2026-11-26

### Improvements
- Terminal: with no tab open, a host dragged from the sidebar can be dropped anywhere in the empty area to open it. The tab strip's + button, which only jumped to the host search, is gone (Ctrl+Shift+K still does that).
- **Name already taken?** Uploading or copying between servers now lists every name that is already there, each set to **Skip** until you change it: pick **Overwrite** or **Keep both** (saved as “name (1)”) per name, or set them all at once. A skipped row in the transfer list offers Overwrite and Keep both too.
- **Folder transfers go on past a failed file**: the row says how many files made it and lists the ones that failed (copy the list to fix them). Fix the cause (reconnect the shell if the connection dropped), then press **Retry** on the row, also on a cancelled transfer: finished files are kept, the rest is sent again to the same server, and a file cut off midway starts over. The panel's transfer button counts failed transfers until you clear them.
- The file panel has **Back / Forward** (Alt+← / Alt+→, for the folders you opened since the panel opened) and a **bookmark** button: bookmark folders per host (saved with the host, they come along in config export) and jump back to the host's recent folders, which are kept even after the terminal window was closed.
- **Ctrl+T** in the main window opens the terminal and hides the main window, in one step.
- Right-click a host in the terminal's sidebar, or a shell's pane, and choose **Edit host…** to change it without going back to the main window. Changing the connection of a host that is in use reconnects its shells.
- A **status bar** at the bottom of the main window: live traffic of every connected tunnel, and your version or a waiting update.
- **Close to tray** (Settings › General, on by default): turn it off and closing the main window quits protunel, after asking.
- The **tray menu** stays short with many tunnels: running tunnels first, then the 5 you used last, then **All tunnels** with one submenu per group. It also gets Open terminal, a Router switch and Disconnect all.
- **Rebuilt guided tours**: shorter, in the order you set things up (add a tunnel, sign in, jump host, groups, port forwards, then the Router). The terminal tour shows what to do first when no shell is open, and offers the part about panes and files once your first shell is open.
- Simple mode says what to do when the switch is off; on Linux it mentions the one-time browser setting from the start.
- The terminal's host sidebar can be **resized**: drag its right edge (double-click it to go back to the default width).

### Fixes
- File panel: delete, rename, new file/folder and save only act on the server the panel shows; a rename typed in one folder is dropped when you move to another; a file that isn't valid UTF-8 opens read-only instead of being corrupted on save; files being uploaded, copied or saved are private until finished; the transfer list fits small panels; missing error messages added.
- Linux: the app no longer crashes when several tunnels connect or disconnect at once (for example opening several shells together). Tray items that show on/off now mark it with a ✓ in their name.
- A file panel's transfer list and progress show only that server's transfers, and its Clear only clears those; before, every open panel showed (and cleared) all of them.
- A file panel stops working on the old server's files once its host is edited to reach another server, and offers to reload on the new one; transfers queued before the edit no longer run against the new server.
- Saving a file is refused when someone changed it meanwhile even if size and time look the same, two editors on one file can no longer overwrite each other, and a file that can't be replaced safely asks before being written in place.
- Safer overwrites, downloads and cancels: an overwrite keeps the old file until the new one is complete, a download never takes over a name that appeared while it ran, and a cancelled download leaves nothing behind.
- Panels on the same server refresh each other after a delete, rename, new item or paste; a finished upload no longer pulls a panel back to the folder it just left, and keeps its filter and scroll.
- Files dropped from the system land only on the panel list under the pointer, never through a dialog or into the folder behind an open file.
- Opening a ninth panel closes only the one it asked about, a slow file no longer takes the keyboard from another panel, and Retry on a panel opened while disconnected finds the home folder.
- Server-to-server copies ignore the source server's ssh config, two copies to one name no longer mix, a copy through this computer can't copy a folder into itself, and skipped symlinks are reported instead of shown as done.

## [0.10.0] - 2026-11-24

### Highlights

#### Files of the server you are in
- **File panel per shell**: the folder icon on a pane's header (or **Ctrl+Shift+O**) opens that shell's server over SFTP, on the same connection. It starts in the shell's current folder when the prompt or the shell reports it.
- A floating panel you can keep open while you type: drag it anywhere or let it **snap to a corner** of its shell, resize from any edge, **maximize** with a double-click on its header. One panel per shell, and its header always says `user@host`.
- Browse, create, rename, delete (it counts what goes; large deletes ask for the name), copy, cut and paste, properties, filter.
- **Edit text files** up to 2 MB right there (Ctrl+S; if someone changed the file meanwhile you are asked first), view the end of big logs, preview images.
- **Upload** by dropping files or folders on the panel, **download** to Downloads, or **Download to folder…** (the arrow next to Download) which remembers where you saved last. Nothing is overwritten without asking; transfers keep running when the panel is closed.

#### Copy between servers
- **Drag rows** from one panel to another panel, or onto a folder. On the same server a drop moves (hold **Ctrl** to copy); onto another server it always copies. **Copy** in one panel and **Paste** in another works too.
- When server A can log in to server B with a key, the copy goes **straight from A to B** (rsync, or scp for a single file), checked against the host key protunel already trusts for B. Otherwise it passes through this computer, and the panel offers to type `ssh-copy-id` into A's shell for you (you press Enter) so the next copy is direct.

#### Drag files out to Windows
- On Windows, drag rows out of the window onto Explorer, the Desktop or any app that accepts files. The download starts at the drop, shows in Explorer's progress dialog and in the panel's queue, has no size limit, and can be cancelled from either side without leaving partial files.

#### Groups
- Put hosts in **groups**: the tunnel list and the terminal's host list show them as sections. Rename or ungroup from the section menu; open a whole group in one tiled tab. **Ctrl+click** a group header to collapse or expand every group.
- **Import from WinSCP** (Settings › Backup): pick `WinSCP.ini`, preview, import. Folders become groups, saved passwords go straight into the system vault, jump hosts are matched or created once. Host keys are not imported: you confirm each one on first connect, as always.

### Improvements
- Closing a pane, a tab or the terminal window while a file panel holds unsaved edits now asks first.
- The guided tours cover groups, WinSCP import and the file panel.
- Vietnamese text now uses the app's own fonts for every letter (accented letters used to fall back to a system font mid-word).
- File dialogs, the "not a protunel config" import error and the reconnect notification follow the app's language.
- Settings, known hosts and other app files are written atomically, so a crash mid-save can no longer leave them truncated.

### Fixes
- Importing a config where a jump host came in as a copy left its hosts pointing at the original jump host.
- Connecting the same tunnel from two places at once (router, tray, terminal) could start it twice.
- Saving settings from the main and terminal windows at nearly the same time could undo one of the changes.
- An unknown "Simple / Full" mode in a settings file or imported config is ignored instead of breaking the mode choice.
- SSH library updated for a security advisory (RUSTSEC-2026-0492).
