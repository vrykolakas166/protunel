# FortiGate SSL VPN plugin (Linux)

This plugin uses libopenconnect 9.x dynamically (LGPL-2.1). The sidecar is MPL-2.0 and uses the protunel VPN plugin protocol v1. It creates no OS tunnel or host routes. The host owns packet routing and DNS.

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

The Linux build requires CMake, a C++17 compiler, pkg-config and the system libopenconnect development package. Runtime loading requires libopenconnect 9.x.

## Real gateway test (run by the user)

The following template contains only placeholders. Edit the temporary JSON with the test gateway and username locally; keep `secrets` empty so the sidecar prompts for the password without echo. Do not post the edited file or terminal output containing private network details.

```sh
cat > /tmp/fortinet-test-config.json <<'JSON'
{"config":{"gateway":"vpn.example.com","port":"443","username":"YOUR_USERNAME"},"secrets":{}}
JSON
crates/protunel-plugin-test/target/debug/protunel-plugin-test run \
  --plugin-dir /tmp/protunel-fortinet-plugin \
  --config /tmp/fortinet-test-config.json \
  --tcp 192.0.2.10:443 --ping 198.51.100.10
rm -f /tmp/fortinet-test-config.json
```

For automated prompts, `PROTUNEL_TEST_PROMPT_PASSWORD` and `PROTUNEL_TEST_PROMPT_OTP` can supply answers, but environment variables expose those values to the local process environment. Without them, the runner reads from the terminal with echo disabled for password and OTP fields. Neither runner nor sidecar prints answers. The runner does not store them.

When the gateway certificate fails system trust, the plugin reports `untrusted_server` with a proposed SHA-256 pin. The host must ask for Trust, save `config.serverCert`, and reconnect. A saved pin mismatch reports `server_identity_changed` and is never accepted automatically.

## Windows blocker

The current libopenconnect Windows API cannot use a private named pipe as its packet handle. In `tun-win32.c`, `openconnect_setup_tun_fd()` sends `TAP_IOCTL_SET_MEDIA_STATUS` to the supplied handle twice and returns `-1` if either `DeviceIoControl()` fails. A named pipe does not implement TAP driver ioctls. The function therefore fails before its overlapped `ReadFile()` and `WriteFile()` packet paths can run. Its Wintun branch expects a Wintun session handle, not a packet pipe. `mainloop.c` uses the resulting TUN state and falls back to opening an OS tunnel if setup did not establish one. A working userspace packet bridge on Windows needs an upstream libopenconnect change that accepts a non-TAP packet handle, or a maintained library patch. No Windows executable or package is advertised until that path is proven on Windows.

Source: OpenConnect 9.21 [`tun-win32.c`](https://sources.debian.org/src/openconnect/9.21-5/tun-win32.c/), [`wintun.c`](https://sources.debian.org/src/openconnect/9.21-5/wintun.c/), and [`mainloop.c`](https://sources.debian.org/src/openconnect/9.21-5/mainloop.c/).
