# Frequently asked questions

Written for protunel 0.15. Vietnamese: [faq.vi.md](faq.vi.md).

- [Getting started](#getting-started)
- [Internal networks](#internal-networks)
- [Browsers, databases and command-line tools](#browsers-databases-and-command-line-tools)
- [VPN](#vpn)
- [SSH tunnels](#ssh-tunnels)
- [Simple mode](#simple-mode)
- [For administrators](#for-administrators)
- [Terminal](#terminal)
- [Files on a server](#files-on-a-server)
- [Passwords and security](#passwords-and-security)
- [Backup and moving to another computer](#backup-and-moving-to-another-computer)
- [Updating and uninstalling](#updating-and-uninstalling)
- [Linux](#linux)
- [Troubleshooting](#troubleshooting)

## Getting started

### What is protunel for?

- Opening internal sites, databases and servers through SSH or a VPN, from every program on your computer.
- SSH terminals and file management on those servers.

### Simple mode or Full mode?

- **Simple**: you only open internal sites, and an administrator sent you a config file.
- **Full**: you create connections yourself, or need the terminal, files or port forwards.

Change it at any time under Settings › General › Interface.

### I just installed it in Full mode. What first?

1. Click **New** and choose **New SSH tunnel** or **New VPN…**.
2. In the field for the networks it leads to, put one address range or domain per line, such as `10.20.0.0/16` and `corp.example`.
3. Turn on **Internal network access** in the main window.
4. Open the internal site as usual.

### Do I need administrator rights?

| Task | Windows | Linux (package) |
| --- | --- | --- |
| Installing protunel | Only with the network service, or for the `.msi` | Yes |
| Turning the switch on or off | No | No |
| A new domain or public address range | Once for each | Once for each |

Without the network service on Windows, browsers and programs that use the Windows proxy still reach the internal networks.

### Windows says "Unknown publisher" when it asks for permission. Is that all right?

protunel has no code signature, so Windows cannot show a publisher. Say yes only if you downloaded the installer from the [Releases page](https://github.com/vrykolakas166/protunel/releases/latest) and just did the thing it asks about.

## Internal networks

### What does "Internal network access" do?

It leads the networks you listed through the right tunnel or VPN. Everything else keeps going straight to the Internet. When you turn it off or quit protunel, your computer is as it was.

### How is this different from an ordinary VPN client?

protunel only redirects the networks you list, and several tunnels and VPNs work at once. It does not send all of your Internet traffic through one connection.

### How do I list networks?

| Write | Covers |
| --- | --- |
| `10.20.0.0/16` | The whole range |
| `10.20.5.7` | One address |
| `corp.example` | This domain and everything under it |

Regular expressions, a `*` inside a name and port numbers do not work.

### What if the networks of two connections overlap?

The narrowest one wins: `10.20.5.0/24` over `10.20.0.0/16`, `git.corp.example` over `corp.example`. There is no order to maintain.

### Two companies both use `10.0.0.0/24`. What now?

A network belongs to one connection. You have two ways:

- List narrower networks: put the single addresses you need on the right connection.
- For an SSH server, use a [port forward](#when-do-i-need-a-port-forward) for the other network.

### How do I keep an address from ever using a tunnel or VPN?

Add it under Settings › Network › **Always direct**. A narrower network listed on a connection still wins.

### Why does a network need an administrator's approval?

Domains and public address ranges need a yes from an administrator of this computer, once. Otherwise some other program could quietly redirect, say, your bank's site. Click **Approve** and read the list before you agree. The other networks work meanwhile.

No approval is needed for `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10`, and names ending in `.internal` or `.home.arpa`.

### Why is a network "skipped"?

The line gives the reason:

- This computer is already in that network, for example at the office.
- The network is larger than `/8`.
- The network uses IPv6.
- The range is reserved, or there are too many networks.

### What is not supported?

UDP, ping (ICMP) and IPv6 through the switch. A `ping` without an answer does not mean the server is out of reach: try the port of the service itself.

### Where did my router rules go?

The first time version 0.15 starts in Full mode, it moves them into the connections and shows once what could not be moved. A copy of the old configuration is in the `backups` folder of the [data folder](#where-are-the-data-and-the-log).

## Browsers, databases and command-line tools

### How do I connect DBeaver, pgAdmin, DataGrip…?

When the main window says "Open to every program on this computer", enter the database's internal address, such as `10.20.5.7:5432`. Leave out the SSH and proxy settings of the program.

Without a switch (AppImage), or without the network service on Windows, set a SOCKS5 proxy in the program: `127.0.0.1`, port `1090`. Settings › Network shows the actual port.

### The program has no proxy setting and there is no switch?

Add a port forward to the tunnel, and connect the program to `127.0.0.1` and that local port.

### How about `curl` and `git`?

When the switch covers every program, nothing more is needed. Otherwise name the proxy:

```sh
curl --socks5-hostname 127.0.0.1:1090 https://wiki.corp.example
git -c http.proxy=socks5h://127.0.0.1:1090 clone https://git.corp.example/app.git
```

Use `--socks5-hostname` and `socks5h`, not `--socks5` and `socks5`: the server has to look internal names up.

### A site opens by IP address but not by name?

- Add the domain to the connection's networks. An address range alone is often not enough.
- If the domain waits for approval, click **Approve**.
- If the browser is set to always use its own secure DNS (DNS over HTTPS), add an exception for internal names or turn it off.
- For a VPN, check the name servers in its settings.

### My computer already has a company proxy or PAC file?

The browser may hand internal sites to that proxy too, and never reach protunel. Add the internal domains to the exceptions of the company proxy. This case has not been tested much.

## VPN

### Which VPNs work?

OpenVPN (`.ovpn` files) and FortiGate SSL VPN, as plugins. protunel downloads the plugin when you add a VPN, and checks its signature before running it.

### How do I add one?

- **OpenVPN**: click **New** › **New VPN…** and choose the file, or drop the `.ovpn` file on the window. The networks named in the file are added for you.
- **FortiGate**: enter the gateway, user name, password and the networks behind it. One-time codes are asked for when connecting and never saved.

### Do I have to connect the VPN first?

Not in Full mode: it connects when a program needs one of its networks, which takes a few seconds the first time. To have it ready, turn on Settings › Network › **Connect VPNs when protunel starts**. In Simple mode each VPN has its own switch, and reconnects when protunel starts.

### What happens when the VPN password is wrong?

The VPN tries once and stops, so that your account is not locked. Open the VPN's **Settings…** and correct the password; it then connects the next time it is needed. Or click **Reconnect now**.

### I changed to another Wi-Fi and the VPN hangs?

A VPN notices a change of network later than an SSH tunnel does. Click **Reconnect now** instead of waiting.

### My SSH server is behind a VPN?

List the server's address, or a range that holds it, in the VPN's networks. The tunnel then goes through the VPN by itself, and connects it when needed.

### What does a changed server certificate mean?

The gateway shows another certificate than last time. Ask your administrator before you click **Forget saved fingerprint**: it may be a renewed certificate, or somebody intercepting the connection.

## SSH tunnels

### How can I sign in?

With a password, a private key file, or an SSH agent (Pageant on Windows, `$SSH_AUTH_SOCK` on Linux).

### How do I go through a bastion (jump host)?

Create a tunnel for the bastion first. In the other tunnel, choose it under **Connect via**. Connecting the inner tunnel connects the whole chain.

### When do I need a port forward?

When you want a fixed port on your computer that leads to one service, such as `127.0.0.1:5433` to `10.20.5.7:5432`. Right-click the tunnel › **Show port forwards**. You can add and remove them while the tunnel runs.

Only forwards from your computer to the server exist (`ssh -L`), no remote ones (`ssh -R`).

### What happens when a tunnel drops?

protunel reconnects with growing pauses, 30 seconds at most, and keeps the local ports. After a move to another network, a tunnel is back in about 10 seconds. A wrong password or key is not tried again.

The number of retries is under Settings › Tunnels.

### Can I add many servers at once?

Enter a range as the host, such as `10.1.1.1-10` (up to 256 addresses), or [import from WinSCP](#how-do-i-import-from-winscp).

### Where is the SOCKS5 port of each tunnel?

One shared address, `127.0.0.1:1090`, replaces them: it picks the connection by network. A tunnel that already had its own port keeps it until you turn it off.

## Simple mode

### How do I start?

1. Click **Open the file…**, or drop your administrator's file on the window.
2. Enter the passphrase, if asked.
3. Click **Set up and turn on**, then open the internal site in your browser.

### A page won't open?

Click **A page won't open?**, paste the address and check it. protunel says where the problem is: the VPN is off, the server is not connected, the site itself does not answer, or the address is not on the list.

### How do I report a problem to my administrator?

Click **Copy details for your administrator** and paste it into a message. It holds no passwords.

### My administrator sent a new file?

Drop it on the window. Your own VPNs, theme and language stay as they are.

### Why is there no main switch?

Your internal networks go through VPNs only. Use the switch of each VPN.

## For administrators

### How do I hand a configuration to a team?

1. Set up the connections and networks in Full mode, and try them.
2. Go to Settings › Backup › **Export** and turn on **Open in Simple mode**.
3. Set a passphrase if the SSH passwords should go along.
4. Send the file, and send the passphrase another way.

Anyone with both the file and the passphrase can use the passwords inside. Use a separate SSH account with few rights for this.

### Can it include VPNs?

Yes, but only what everybody shares: the plugin, its shared settings and the networks. The file never holds a VPN profile, user name or password. Each person adds their own.

### What about tunnels with a private key file?

The export holds the path of the key, not the key. Use a password for a configuration you hand out, or send the key separately.

### Does Simple mode restrict people?

No. They can switch to Full mode at any time. Limit rights on the server.

### How do I install it on many Windows computers?

Use the `.msi`: it installs the network service for every user of the computer.

## Terminal

### How do I open it?

Click **Terminal** in the main window, or press Ctrl+T. Every tunnel is a host in the list. For a host you only use in the terminal, leave the networks empty.

### Copy and paste?

Selecting copies. Paste with a right-click or Ctrl+Shift+V. Ctrl+C always interrupts.

### How do I type into several servers at once?

1. In the host list, Ctrl+click several hosts and open them in one tab.
2. Turn on broadcast (Ctrl+Shift+B).

You can leave single panes out. Broadcast pauses while a pane is zoomed.

### Can I save a set of terminals?

Save the tabs as a **workspace**. After closing the window you can also restore the last session. protunel opens new shells; programs that were running are not kept, unless you use `tmux` or `screen` on the server.

### I cannot select text in tmux or vim?

Settings › Terminal › **Let programs on the server use the terminal's mouse** is on. Turn it off, or hold Shift while dragging.

### Where do the command suggestions come from? Are they sent anywhere?

From the commands you ran on each server. They stay on this computer and are not in exports. Lines that look like they hold a password, and lines that start with a space, are not remembered. Clear them or turn them off under Settings › Terminal.

### The terminal lost its connection?

Press Enter in the pane to reconnect.

## Files on a server

### Where are they?

In a terminal pane, click the folder icon or press Ctrl+Shift+O.

### Upload and download?

- Upload: drop files from your computer on the panel.
- Download: select files and click download. They go to your Downloads folder and never overwrite a file there.
- On Windows, drag files from the panel to Explorer or the Desktop.

Transfers go on when you close the panel.

### Can I copy between two servers?

Drag files from one panel to the other. If server A can sign in to server B with a key, the data goes straight there; otherwise it passes through your computer.

### Is editing safe?

If somebody changed the file since you opened it, protunel asks before overwriting. Text files up to 2 MB can be edited.

### Can I undo a delete?

No. Servers have no trash, and protunel asks before it deletes.

### Why is permission denied?

The panel has exactly the rights of the SSH account, without `sudo`.

## Passwords and security

### Where are passwords kept?

- **Tunnels**: in Windows Credential Manager, or the Secret Service on Linux (GNOME Keyring, KWallet, KeePassXC).
- **VPNs**: encrypted in protunel's data, with a key kept in the same vault.

### What is an unknown host key?

You are connecting to this server for the first time. Compare the fingerprint with your administrator before you click **Trust & Connect**.

### The host key changed. What do I do?

protunel refused the connection. That is normal after a server was reinstalled, but it can also mean that somebody intercepts the connection. Ask your administrator before you click **Forget old key & reconnect**.

### Can others on my network use my proxy?

No. Every port of protunel listens on `127.0.0.1` only. Other programs and users on the same computer can use those ports, though.

### Can malware on my computer abuse the switch?

In part. A program running as you can redirect private address ranges and whatever was approved. It cannot add new domains or public ranges by itself, or take over your computer's name servers or gateway. On Linux you can have the system ask for a password every time: see the [README](../README.md#on-linux).

## Backup and moving to another computer

### How do I move to a new computer?

1. On the old one: Settings › Backup › **Export**, with a passphrase so that the SSH passwords come along.
2. On the new one: Settings › Backup › **Import**.
3. Copy your private key files over, if you use any.
4. Import the profile or enter the password of each VPN again.

If you forget the passphrase, the passwords in the file are lost.

### Does an import delete what I have?

You see a preview and choose the parts. Tunnels are added or updated, known hosts are merged. The **Networks** part **replaces** all your current networks.

### How do I import from WinSCP?

1. In WinSCP: Tools › Export/Backup configuration.
2. In protunel: Settings › Backup › **Import from WinSCP…**.
3. Delete the exported `WinSCP.ini`: anyone who has it can read every saved password.

If WinSCP has a master password, turn that off before exporting.

### Are command suggestions and workspaces exported?

No. They stay on this computer.

## Updating and uninstalling

### How do I update?

| Installed as | Update |
| --- | --- |
| Windows, AppImage | In the app: click **Restart to update** when there is a new version |
| Arch | `sudo pacman -Syu` |
| `.deb`, `.rpm` | Download the new package from the Releases page |

Running tunnels reconnect after an update from inside the app.

### Does closing the window stop protunel?

Not by default: it hides in the system tray and tunnels keep running. To quit, use **Exit** in the tray menu, or turn off Settings › General › **Close to tray**. If the file editor holds unsaved changes, protunel asks about them first; quit again once you have answered.

### How do I remove everything?

1. Settings › Backup › **Remove all data**. This deletes every connection, password and setting, and cannot be undone.
2. Uninstall protunel like any other program. On Windows, answer **Yes** when asked for administrator permission: that removes the network service too.

The uninstaller of the `.exe` also has a checkbox that removes data and passwords.

### Where are the data and the log?

| | Windows | Linux |
| --- | --- | --- |
| Data | `%APPDATA%\com.admin.protunel` | `~/.local/share/com.admin.protunel` |
| Log | `%LOCALAPPDATA%\com.admin.protunel\logs\protunel.log` | `~/.local/share/com.admin.protunel/logs/protunel.log` |

The log holds no passwords, but it names the servers and addresses you connect to. Read it before you send it to anyone.

## Linux

### Why does the AppImage have no switch?

The switch needs a helper that is installed with administrator rights, and an AppImage installs nothing. Use the `.deb`, `.rpm` or Arch package, or set up the proxy as Settings › Network shows.

### Passwords cannot be saved?

No Secret Service is running. Install `gnome-keyring`, or turn on Secret Service in KeePassXC.

### The switch says permission was not given?

Nothing on this desktop can ask for a password. Run a polkit agent, such as `hyprpolkitagent` or `polkit-gnome`, and try again.

### There is no tray icon?

GNOME needs the AppIndicator extension. Without a tray, closing the window quits protunel.

### The window is slow on Wayland, or protunel does not start by itself on Hyprland?

See [Linux notes](../README.md#linux-notes) in the README.

## Troubleshooting

### I cannot reach an address. What do I check, in which order?

1. Open Settings › Network › **Recent connections** and try the address again.
2. **The address is not listed**: the program does not go through protunel. Check the switch, and whether the network waits for approval or is skipped.
3. **It says "Direct"**: the address belongs to no connection. Add it to the networks of the right one.
4. **It names the right connection, with an error in red**: see the table below.
5. **It names the right connection, without an error**: protunel got there. Check the service itself.

### Common errors

| Message | Meaning | What to do |
| --- | --- | --- |
| `authentication failed` | The SSH server refused the sign-in | Check the user name, password or key |
| `connect failed: …` | The server cannot be reached | Check the address, the port, your Internet, or the VPN the server needs |
| `the VPN stopped: …` | The VPN ended with an error that needs you | Fix the reason that follows, then reconnect the VPN |
| `cannot resolve … through VPN …` | The VPN's name servers do not know this name | Check the name, and the name servers in the VPN's settings |
| `Address already in use` | Another program uses protunel's port | Close it and click **Retry**, or click **Change port** |
| "The network service does not match this version of protunel" | The service is an older one | Click **Install service** |
| "Another protunel session on this computer is using the network service" | Another Windows user has the switch on | Turn it off there |

### Browsers have no connection after protunel was killed (Windows)?

Start protunel again: it puts the Windows proxy setting back. If that does not help, go to Settings › Network & internet › Proxy and turn off "Use setup script".

### On Linux, Firefox still cannot open internal sites after protunel is back?

This only happens with a PAC address set by hand: Firefox ignores a proxy that failed for up to 30 minutes. Restart Firefox, or set `network.proxy.failover_timeout` to `10` in `about:config`.

### Where do I report a bug?

Settings › About › **Report a problem**. That page is public: remove server names, addresses and passwords from what you send.
