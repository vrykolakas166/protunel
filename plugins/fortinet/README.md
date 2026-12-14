# FortiGate SSL VPN plugin

This plugin uses libopenconnect 9.x (LGPL-2.1). The sidecar is MPL-2.0 and uses the protunel VPN plugin protocol v1. It creates no OS tunnel or host routes. The host owns packet routing and DNS.

## Build and offline checks

```sh
cmake -S plugins/fortinet/sidecar -B /tmp/protunel-fortinet-build -DCMAKE_BUILD_TYPE=Release
cmake --build /tmp/protunel-fortinet-build
cargo build --manifest-path crates/protunel-plugin-test/Cargo.toml --bin protunel-plugin-test
mkdir -p /tmp/protunel-fortinet-plugin/bin
cp plugins/fortinet/plugin.json /tmp/protunel-fortinet-plugin/plugin.json
cp /tmp/protunel-fortinet-build/protunel-vpn-fortinet /tmp/protunel-fortinet-plugin/bin/
crates/protunel-plugin-test/target/debug/protunel-plugin-test run --plugin-dir /tmp/protunel-fortinet-plugin --offline
```

This local Linux build requires CMake, a C++17 compiler, pkg-config and the system libopenconnect development package; it links libopenconnect dynamically. Set `-DFORTINET_STATIC=ON` to use `pkg-config --static` and static development archives. CI builds the unpatched OpenConnect v9.21 library from source on Ubuntu 22.04, links OpenConnect, OpenSSL, libxml2, zlib, lz4 and the C++ runtime statically, and checks that only glibc remains dynamic. Its package includes license texts for the bundled libraries. OpenConnect requires a configured vpnc-script path even though the sidecar never invokes it, so CI sets that path to `/dev/null`. The patches in `patches/` are Windows only (pipe tun handle; a mingw-w64 header fix); the Windows package builds OpenConnect v9.21 with them and bundles its native DLLs.

## Real gateway test (run by the user)

The following template contains only placeholders. Edit the temporary JSON with the test gateway and username locally; keep `secrets` empty so the sidecar prompts for the password without echo. Do not post the edited file or terminal output containing private network details.

```sh
cat > /tmp/fortinet-test-config.json <<'JSON'
{"config":{"gateway":"vpn.example.com","port":"443","username":"YOUR_USERNAME"},"secrets":{}}
JSON
crates/protunel-plugin-test/target/debug/protunel-plugin-test run \
  --plugin-dir /tmp/protunel-fortinet-plugin \
  --config /tmp/fortinet-test-config.json \
  --tcp 192.0.2.10:443 --ping 192.0.2.11
rm -f /tmp/fortinet-test-config.json
```

For automated prompts, `PROTUNEL_TEST_PROMPT_PASSWORD` and `PROTUNEL_TEST_PROMPT_OTP` can supply answers, but environment variables expose those values to the local process environment. Without them, the runner reads from the terminal with echo disabled for password and OTP fields. Neither runner nor sidecar prints answers. The runner does not store them.

When the gateway certificate fails system trust, the plugin reports `untrusted_server` with a proposed SHA-256 pin. The host must ask for Trust, save `config.serverCert`, and reconnect. A saved pin mismatch reports `server_identity_changed` and is never accepted automatically.

## Windows packet handle review (OpenConnect v9.21)

The sidecar receives an inherited host packet handle through `--packet-handle`. It creates a private, message-mode, overlapped named pipe with a random name, an owner-only DACL, and remote clients rejected. One end goes to `openconnect_setup_tun_fd()`; the bridge owns the other and translates between pipe messages and the host's two-byte-length packet frames. Both directions use overlapped reads and writes. Queues are capped at 512 packets and 2 MiB; new packets are dropped at capacity. Control uses binary stdin/stdout, and `stop` or stdin EOF sends `OC_CMD_CANCEL` with Winsock `send()`.

Review of every v9.21 Windows path touching `tun_fh`:

| Path | Non-TAP behavior |
| --- | --- |
| `openconnect_setup_tun_fd()` | The patch skips `TAP_IOCTL_SET_MEDIA_STATUS` for `FILE_TYPE_PIPE`. The Wintun branch is inactive. It stores the handle, creates a read completion event, and marks the TUN readable. A failed setup leaves the handle with the caller. |
| `tun_mainloop()` and Windows wait in `mainloop.c` | Packet reads and writes call the functions below. The wait uses `tun_rd_overlap.hEvent`; it never treats the pipe as a socket or issues an ioctl. |
| `os_read_tun()` | `ReadFile` and `GetOverlappedResult` use `tun_fh` and its read event. The bridge writes one complete IP packet per pipe message, no longer than the negotiated MTU. Frames within the protocol's MTU + 64 allowance but above the MTU are dropped. This keeps every message within OpenConnect's read buffer, so `ERROR_MORE_DATA` and partial message reads are outside the valid framing. If they occur, OpenConnect's read path cannot reassemble them; the bridge treats an incomplete message as fatal rather than forwarding a truncated packet. |
| `os_write_tun()` | `WriteFile` and `GetOverlappedResult` send a whole IP packet as one message. It may wait for a pending write, so the bridge keeps an overlapped read active and closes its pipe end on failure or stop, releasing a waiting writer. A partial pipe message is fatal; it is never forwarded as a packet. |
| `os_shutdown_tun()` / `shutdown_tun()` | The disconnect script callback is inert because the sidecar does not configure a TUN script. The patch cancels and drains a pending read before closing its event, then marks the closed handle `INVALID_HANDLE_VALUE` as `tun_is_up()` expects. The sidecar releases ownership after successful setup and closes only its peer end. Closing either end ends pending pipe I/O; the bridge cancels and drains its own overlapped operations before joining. |
| Other `TAP_IOCTL_*` calls | They are in the separate TAP adapter open/configure path. A supplied pipe handle bypasses that path, so no TAP ioctl reaches it. `tun_is_up()` checks only whether `tun_fh` is a valid handle. |

The CI Windows job builds the tagged v9.21 source with the patch, stages runtime DLLs and their license files, checks startup and the hello/stop control exchange, then signs the package. End-to-end packet traffic and Windows cancellation under a stalled peer still require a Windows integration run. Source review: tagged [`tun-win32.c`](https://gitlab.com/openconnect/openconnect/-/blob/v9.21/tun-win32.c), [`mainloop.c`](https://gitlab.com/openconnect/openconnect/-/blob/v9.21/mainloop.c), and [`openconnect-internal.h`](https://gitlab.com/openconnect/openconnect/-/blob/v9.21/openconnect-internal.h).
