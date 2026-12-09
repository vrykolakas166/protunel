# protunel OpenVPN Plugin

Official userspace OpenVPN 3 plugin for `protunel`, speaking VPN Plugin Protocol v1 (`docs/vpn-plugin-protocol.md`).

The sidecar runs without root privileges, never creates a host `tun`/`tap` device, and never modifies host routes, DNS resolvers, or firewall rules. All IPv4/IPv6 packets flow over the inherited framed packet channel (`fd 3` on Linux) and all control messages flow as JSON Lines over `stdin`/`stdout`.

## Architecture

- `sidecar/src/platform.hpp`: POSIX/Windows platform abstractions (`SignalPipe`, `secure_zero`, packet fd/handle types).
- `sidecar/src/json.{hpp,cpp}`: Minimal RFC 8259 JSON parser and serializer with strict UTF-8 validation and nesting depth limit (no extra third-party JSON dependency required).
- `sidecar/src/control_channel.{hpp,cpp}`: Protocol v1 JSON Lines control channel on private `stdout` (fd `1` is dup'd to a private descriptor and redirected to `stderr` at startup) and `stdin` with 1 MiB incremental line cap, `hello` handshake + feature intersection, `start`/`answer`/`stop`, and secret redaction.
- `sidecar/src/packet_channel.{hpp,cpp}`: Non-blocking `SOCK_STREAM` (fd `3`) <-> internal `SOCK_DGRAM` framing pump with `u16` big-endian length framing, bounded tail-drop queues (512 packets / 2 MiB) in both directions, atomic whole-frame writes, and synchronous tun attach/detach barrier.
- `sidecar/src/profile_builder.{hpp,cpp}`: In-memory `.ovpn` profile reconstruction from `start.config.publicProfile` + `start.secrets` (re-inserting inline blocks in RAM, never writing to disk, rejecting forbidden script/tap/include directives, zeroizing buffers after use).
- `sidecar/src/tun_builder.{hpp,cpp}`: `TunSnapshot` state, DNS domain normalization, route deduplication, and MTU clamping (`[576, 9000]`, `>= 1280` for IPv6).
- `sidecar/src/ovpn_client.{hpp,cpp}`: `ClientAPI::OpenVPNClient` (`USE_TUN_BUILDER`) integration, `Log::Context` capture, event-to-protocol-v1 state/error mapping, interactive prompts (`CR_TEXT`, `DYNAMIC_CHALLENGE`, credentials, key passphrase), 1 Hz `stats`, and `session` token emission.
- `sidecar/src/main.cpp`: Process bootstrap, fd `3` verification, `hello`/`start` flow, `stdin` EOF and `SIGTERM`/`SIGINT` lifecycle handling.

## Build (Linux)

### Prerequisites

- CMake >= 3.16
- C++20 compiler (GCC 11+ or Clang 14+)
- `pkg-config`
- OpenSSL development headers (`libssl-dev`)
- LZ4 development headers (`liblz4-dev`)
- fmt development headers (`libfmt-dev`)

### Online Build (FetchContent)

Fetches pinned commits of `openvpn3` and `asio` automatically:

```bash
cmake -S plugins/openvpn/sidecar -B build/openvpn-sidecar -DCMAKE_BUILD_TYPE=Release
cmake --build build/openvpn-sidecar -j
```

### Offline Build (Using `spikes/vendor`)

Point `OVPN3_DIR` and `ASIO_DIR` at existing local checkouts to skip network fetches:

```bash
cmake -S plugins/openvpn/sidecar -B build/openvpn-sidecar \
  -DCMAKE_BUILD_TYPE=Release \
  -DOVPN3_DIR="$PWD/spikes/vendor/openvpn3" \
  -DASIO_DIR="$PWD/spikes/vendor/asio"
cmake --build build/openvpn-sidecar -j
```

### Static Linking Option

To statically link `libgcc`, `libstdc++`, and request static `pkg-config` dependencies where installed:

```bash
cmake -S plugins/openvpn/sidecar -B build/openvpn-sidecar \
  -DCMAKE_BUILD_TYPE=Release \
  -DPROTUNEL_STATIC_LINK=ON \
  -DOVPN3_DIR="$PWD/spikes/vendor/openvpn3" \
  -DASIO_DIR="$PWD/spikes/vendor/asio"
cmake --build build/openvpn-sidecar -j
```

The resulting binary is `build/openvpn-sidecar/protunel-vpn-openvpn` (placed at `bin/protunel-vpn-openvpn` in the packaged plugin directory alongside `bin/protunel-ovpn-parse`).

## Windows Support

**Windows is not yet supported.** The overlapped named pipe packet channel (`--packet-handle <uint64-decimal>`, Section 2.4 of `docs/vpn-plugin-protocol.md`) is out of scope for this task. POSIX-specific code is isolated behind `#ifndef _WIN32` guards in `platform.hpp`, `control_channel.cpp`, `packet_channel.cpp`, and `main.cpp` so Windows overlapped named pipe I/O can be added without restructuring the control channel, profile builder, tun builder, or OpenVPN client layers.

## License

- The OpenVPN 3 Core library (`https://github.com/OpenVPN/openvpn3`) is used under the **Mozilla Public License 2.0 (MPL-2.0)** (`SPDX-License-Identifier: MPL-2.0`).
- Standalone Asio (`https://github.com/chriskohlhoff/asio`) is used under the **Boost Software License 1.0 (BSL-1.0)**.
- This plugin's manifest declares `"license": "MPL-2.0"`.
