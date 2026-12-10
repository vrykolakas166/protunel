# protunel VPN Plugin Protocol Specification (v1)

Status: Draft v1 (Phase 1 — frozen after second engine validation in Phase 2).
Schemas: `docs/schemas/plugin-manifest.schema.json`, `docs/schemas/plugin-messages.schema.json`.

## 1. Overview

A protunel VPN plugin is an unprivileged standalone executable that speaks a single VPN protocol (such as OpenVPN, OpenConnect/GlobalProtect/Fortinet, or Check Point SNX) on one side and exchanges raw Layer-3 IPv4/IPv6 packets plus JSON Lines control messages with `protunel` on the other.

`protunel` runs without administrator/root privileges and never creates OS virtual network adapters (`tun`/`tap`/Wintun) or alters host routes, DNS resolvers, or firewall rules.

| Responsibility | Plugin | `protunel` (Host) |
|---|---|---|
| VPN wire protocol, TLS/DTLS, keepalives | Yes | No |
| In-session transport reconnect | Yes | No |
| Userspace TCP/IP stack (`smoltcp`), MSS clamping | No | Yes |
| SOCKS5 router, rule matching, SSH `via_vpn_id`, DNS-over-VPN | No | Yes |
| UI forms, interactive prompts, isolated auth webview | No | Yes |
| Persistent config (SQLite) and encrypted secret storage | No | Yes |
| Process supervision, crash recovery, exponential backoff | No | Yes |

---

## 2. Process Model

### 2.1 Modes and `argv`

A plugin executable supports up to two invocation modes:

1. **Session mode** (mandatory for all plugins): runs a single VPN connection attempt and packet session.
   - **Unix (Linux):**
     ```text
     <plugin-executable>
     ```
     `argc == 1` (no flags). The packet channel is inherited on file descriptor `3`.
   - **Windows:**
     ```text
     <plugin-executable> --packet-handle <uint64-decimal>
     ```
     `--packet-handle` supplies the inherited Win32 `HANDLE` value formatted as an unsigned base-10 integer (for example, `412`). Secrets and configuration are never passed on `argv`.

2. **Profile parse mode** (mandatory when `"parse"` is listed in `plugin.json` `features`): parses an untrusted profile file offline without opening network sockets or referenced external files.
   ```text
   <parse-executable> --parse <absolute-profile-path>
   ```
   See [Section 8](#8-profile-import-plugin---parse-file) for the `--parse` contract.

### 2.2 Scrubbed Environment and Working Directory

`protunel` clears its own environment (`env_clear`) before spawning a plugin so secrets, agent sockets, and library-injection variables (`SSH_AUTH_SOCK`, `DBUS_SESSION_BUS_ADDRESS`, `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `LD_PRELOAD`, `LD_LIBRARY_PATH`, `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, cloud tokens) are never inherited.

Only the following minimal environment variables are passed:

- **Linux:**
  - `PATH=/usr/bin:/bin`
  - `LANG=C.UTF-8`
  - `TZ` (copied from host if set)
  - `SSL_CERT_FILE` and `SSL_CERT_DIR` (copied from host if set, so OpenSSL/system trust stores remain locatable)
- **Windows:**
  - `SystemRoot` and `WINDIR` (copied from host; required for Winsock `WSAStartup` and CNG/CryptoAPI provider initialization)
  - `PATH=<SystemRoot>\System32`
  - `TEMP` and `TMP` (set to an isolated per-instance temporary directory managed and cleaned up by `protunel`)

`HOME`, `USERPROFILE`, `APPDATA`, and `LOCALAPPDATA` are omitted so underlying libraries do not silently load user dotfiles (`~/.netrc`, `~/.openvpn`, `~/.ssh`). Plugins bundling shared libraries on Linux MUST use `$ORIGIN` `DT_RUNPATH` rather than relying on `LD_LIBRARY_PATH`.

**Working directory (`cwd`):** `protunel` sets the child's working directory to an empty dedicated directory owned by `protunel` — never the user's home directory, never `protunel`'s `app_data_dir`, and never the directory containing an imported profile.

**OS-level spawn hardening:**
- **Linux:** `protunel` sets `umask(0077)`, applies `prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)` before `execve`, and closes all file descriptors above `3` (`> 2` in `--parse` mode). Future versions of `protunel` may add Landlock filesystem/network restrictions; plugins MUST NOT rely on writing outside memory or accessing arbitrary host paths.
- **Windows:** `protunel` spawns the child with `CREATE_NO_WINDOW`, `bInheritHandles = TRUE`, and `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` containing strictly `[stdin, stdout, stderr, packet_handle]` (or `[stdin, stdout, stderr]` in `--parse` mode) so no unrelated handles leak into the child process.

### 2.3 Standard Streams (`stdin`, `stdout`, `stderr`)

| Stream | Unix FD | Windows Std Handle | Direction | Role |
|---|---|---|---|---|
| `stdin` | `0` | `STD_INPUT_HANDLE` | Host -> Plugin | UTF-8 JSON Lines control channel + lifetime EOF signal |
| `stdout` | `1` | `STD_OUTPUT_HANDLE` | Plugin -> Host | UTF-8 JSON Lines control channel **only** |
| `stderr` | `2` | `STD_ERROR_HANDLE` | Plugin -> Host | Unstructured UTF-8 diagnostic text |

- **Strict `stdout` cleanliness:** Every byte written to `stdout` in session mode MUST belong to a valid JSON Lines control message, and the plugin MUST flush `stdout` after each `\n`. Any non-JSON output on `stdout` (such as a C library banner or `printf` debug line) is a fatal protocol error.
  - *Implementation note:* Plugins linking third-party C/C++ libraries that might write to file descriptor `1` SHOULD `dup` fd `1` (or `STD_OUTPUT_HANDLE`) to a private control descriptor at the start of `main()` and redirect standard output to `stderr`.
- **Non-blocking `stderr` capture:** `protunel` drains `stderr` asynchronously into a bounded per-VPN ring buffer exposed in Developer Mode and diagnostics. `stderr` is decoded as lossy UTF-8. Plugins may write raw engine logs to `stderr`, emit structured `log` messages on `stdout`, or both. Neither stream may ever contain plaintext secrets.

### 2.4 Packet Channel Setup

#### Unix (File Descriptor `3`)

1. `protunel` creates an unnamed full-duplex Unix stream socket pair via `socketpair(AF_UNIX, SOCK_STREAM, 0)`.
2. In the child pre-exec hook, `protunel` places the plugin's end onto file descriptor `3` (`dup2(child_fd, 3)`), clearing `FD_CLOEXEC` on fd `3` and closing all descriptors `>= 4`.
3. The plugin verifies at startup that fd `3` is valid (`fcntl(3, F_GETFD) >= 0`) and puts fd `3` into non-blocking mode (`O_NONBLOCK`).
4. *Bridging datagram-based VPN cores:* Engines such as OpenVPN 3 (`USE_TUN_BUILDER`, `tun_builder_establish()`) expect a file descriptor where each `read`/`write` transfers one unframed IP packet. Such plugins create an internal `socketpair(AF_UNIX, SOCK_DGRAM, 0)` for the VPN core and run a framing pump with a bounded tail-drop queue between their internal datagram socket and fd `3`.

#### Windows (Overlapped Named Pipe Handle)

Windows plugins MUST NOT convert `--packet-handle` to a C runtime file descriptor (`_open_osfhandle`), because Go and Rust runtimes operate directly on Win32 `HANDLE`s rather than MSVCRT fd tables.

1. `protunel` generates a 128-bit CSPRNG hex token and creates a unique pipe server via `CreateNamedPipeW`:
   - Name: `\\.\pipe\protunel-pkt-<32-hex-chars>`
   - `dwOpenMode`: `PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE`
   - `dwPipeMode`: `PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS`
   - `nMaxInstances`: `1`
   - `lpSecurityAttributes`: `bInheritHandle = FALSE` on the server handle, and a `SECURITY_DESCRIPTOR` with an explicit **owner-only DACL** granting `GENERIC_READ | GENERIC_WRITE` solely to the current process owner SID (no `Everyone`, `Authenticated Users`, or network SIDs).
2. Before spawning the plugin, `protunel` opens the client end itself via `CreateFileW` (`GENERIC_READ | GENERIC_WRITE`, `dwShareMode = 0`, `OPEN_EXISTING`, `FILE_FLAG_OVERLAPPED`, `bInheritHandle = TRUE`) and completes `ConnectNamedPipe` on the server handle. Pre-connecting in the parent eliminates any local squat/race window and removes any requirement for the plugin to open `\\.\pipe\*` paths itself.
3. `protunel` passes the client `HANDLE` in `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, passes `--packet-handle <decimal>` on `argv` (where `<decimal>` is `(uintptr_t)client_handle` in base 10), and immediately calls `CloseHandle(client_handle)` in the parent after `CreateProcessW` returns.
4. The plugin parses `<decimal>` as an unsigned 64-bit integer, casts it to `HANDLE`, and performs concurrent overlapped `ReadFile` and `WriteFile` I/O (e.g., via Tokio's overlapped pipe wrapper, Go's `os.NewFile` / overlapped Win32 I/O, or Asio's `windows::stream_handle`).

### 2.5 Process Lifetime

- **Graceful shutdown:** To disconnect a VPN, `protunel` writes `{"type":"stop"}\n` to `stdin` and closes `stdin` (or closes `stdin` directly). Upon receiving `stop` or `stdin` `EOF`, the plugin MUST initiate VPN session teardown, optionally emit `{"type":"state","phase":"disconnected"}`, and exit with code `0` within **5 seconds**. If the process is still alive after 5 seconds, `protunel` terminates it forcibly (`SIGKILL` on Unix, `TerminateProcess` on Windows).
- **Continuous `stdin` monitoring:** Even after `start` is processed and no interactive prompts are expected, the plugin MUST keep polling/reading `stdin`. If `protunel` crashes or is killed with `SIGKILL`, the OS kernel closes the write end of `stdin` immediately; detecting `stdin` `EOF` guarantees the plugin disconnects and exits without becoming an orphan.
- **Signals (Unix):** Plugins SHOULD handle `SIGTERM` and `SIGINT` using the same graceful disconnect path as `stdin` `EOF`.
- **Why NOT `PR_SET_PDEATHSIG` on Linux:** Neither `protunel` nor the plugin may set `prctl(PR_SET_PDEATHSIG, ...)`. On Linux, `PR_SET_PDEATHSIG` fires when the specific *kernel thread* (TID) that forked the child exits, not when the parent *process* (TGID) exits. Because `protunel` runs on a multi-threaded Tokio runtime that dynamically retires idle worker threads, `PR_SET_PDEATHSIG` would spuriously kill live VPN sessions whenever a worker thread scales down.
- **Job Object (Windows):** On Windows, `protunel` assigns every plugin process to a Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (with breakaway disabled). If `protunel.exe` terminates abnormally, the Windows kernel terminates the plugin and any subprocesses immediately, complementing `stdin` `EOF`.

---

## 3. Packet Channel Framing and Flow Control

### 3.1 Wire Framing

Both directions of the packet channel (fd `3` on Unix, `--packet-handle` on Windows) carry a continuous stream of length-prefixed Layer-3 IP packets:

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|         Length (u16 BE)       |   IP Packet Payload ...       |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+                               +
|                     ... (Length bytes total)                  |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

- **`Length`:** Unsigned 16-bit integer in big-endian (network) byte order specifying the exact byte length of the immediately following IP packet.
- **`IP Packet Payload`:** Exactly `Length` bytes containing one raw Layer-3 IPv4 packet (first nibble `0x4`, minimum 20 bytes) or IPv6 packet (first nibble `0x6`, minimum 40 bytes).
- **No L2 or TUN headers:** Frames MUST NOT include an Ethernet header or a 4-byte OS `tun_pi` / loopback family header. Byte `0` of the payload is always the IPv4/IPv6 version-and-header-length byte.

### 3.2 Frame Length Limits and Protocol Errors

Let `effective_mtu` be the `mtu` most recently reported in a `network` message (`576 <= mtu <= 9000`). Before the first `network` message is exchanged, `effective_mtu` defaults to `9000` for framing bounds checks (packets arriving at `protunel` before `network` are discarded).

- **Valid frame length:** `1 <= Length <= effective_mtu + 64`.
  - The `+ 64` byte allowance accommodates edge cases where a VPN gateway pushes an slightly mismatched outer/inner MTU or sends full-size packets with IP/extension options before PMTUD settles.
- **Frame-level protocol errors (fatal):**
  - `Length == 0`
  - `Length > effective_mtu + 64`
  - Unexpected `EOF` or broken stream on the packet channel while not shutting down
  - **Host action:** `protunel` immediately kills the plugin process, aborts all active sockets on that VPN's `smoltcp` interface, logs a protocol error, and enters its supervisor restart backoff.
  - **Plugin action:** If the plugin reads `Length == 0` or `Length > effective_mtu + 64` from the host, it emits `state` `disconnected` with error code `protocol_error` (`retryable: true`, `interactive: false`) and exits with a non-zero exit code.
- **Packet-level L3 drops (non-fatal):**
  - If `Length` is within `1 ..= effective_mtu + 64` (so stream framing alignment remains intact), but the payload is shorter than the minimum IP header (`< 20` bytes for IPv4, `< 40` bytes for IPv6), has an IP version nibble other than `4` or `6`, has a corrupt IPv4 header checksum, or belongs to an IP address family not assigned in `network.addresses`, the receiver MUST **silently discard that packet** without treating it as a protocol error.

### 3.3 No Backpressure and Tail-Drop Rule

**There is no flow-control backpressure across the packet channel.**

A blocked packet write inside a plugin stalls its event loop, preventing it from servicing outer VPN TLS/DTLS timers, control messages, and keepalives, which causes deadlocks or spurious tunnel drops. Conversely, a blocked packet write inside `protunel` would stall the `smoltcp` interface driver.

Both `protunel` and every plugin MUST follow these rules:

1. **Non-blocking I/O and bounded outbound queue:** Decouple packet generation from socket/pipe writes using a bounded outbound packet queue (recommended capacity: **512 packets** or **2 MiB** of queued payloads).
2. **Tail-drop when full:** When the outbound packet queue is full, the sender MUST **drop the newly arriving packet immediately** (tail-drop) and return without blocking. Never pause reading from the opposite direction and never block the VPN core or `smoltcp` poll loop. Inner TCP connections running inside `smoltcp` interpret dropped packets as normal network congestion and reduce their sending rate automatically.
3. **Whole-frame write atomicity:** Drops MUST occur strictly on whole packets at the queue boundary *before* a frame begins serialization onto the stream. Once the 2-byte `Length` header of a frame is written to the stream socket/pipe, the writer MUST finish writing all `2 + Length` bytes of that frame before starting the next frame.

---

## 4. Control Channel

### 4.1 Wire Format

- **Transport:** `stdin` (host-to-plugin) and `stdout` (plugin-to-host).
- **Framing:** JSON Lines — one UTF-8 encoded JSON object (`{...}`) per line, terminated by LF (`\n`, `0x0A`). Senders MUST emit `\n` and MUST NOT emit a UTF-8 BOM. Receivers MUST strip an optional trailing CR (`\r`, `0x0D`) before `\n`.
- **Maximum line length:** **1,048,576 bytes (1 MiB)** including the terminating `\n`, in both directions. Receivers MUST enforce this bound incrementally while reading a line (before allocating unbounded buffers). Exceeding 1 MiB, invalid UTF-8, invalid JSON, or non-object JSON is a fatal protocol error.
- **Discriminator and field casing:**
  - Every message object MUST carry a string `"type"` field in `snake_case`.
  - All protocol-defined field names use `camelCase`.
  - **Senders are strict, receivers are lenient.** The JSON schemas (`additionalProperties: false`) describe what a sender may emit: senders MUST NOT emit undocumented fields, and `protunel-plugin-test` validates plugin output against them. Receivers MUST ignore unknown object fields, so later additive fields never break an older peer.
  - **New message types are feature-gated.** A message type not defined in this document may be sent only after the peer advertised the feature that introduces it in its `hello.features`. A receiver that gets a `"type"` it does not know, and did not advertise, treats it as a fatal protocol error. This is how protocol v1 grows without a version bump.

### 4.2 Version Negotiation (`hello`)

1. Immediately after spawning the plugin in session mode, `protunel` sends `hello` as its first line on `stdin`. `protunel` sends no other messages (and never transmits configuration or secrets) until the plugin's `hello` is received and validated.
2. Within **5 seconds**, the plugin MUST read host `hello` and check whether `[host.minProtocol, host.maxProtocol]` overlaps with the plugin's supported protocol range `[pluginMin, pluginMax]`:
   - **Overlap exists:** The plugin selects `protocol = min(host.maxProtocol, pluginMax)` (`1` for this specification) and emits its `hello` message as the very first line on `stdout`.
   - **Feature intersection:** A feature is active only when it appears in **both** `host.features` and `plugin.features`. A plugin MUST NOT emit `auth_webview` unless `"webview-auth"` is active, nor `session` unless `"session-token"` is active. When a plugin cannot authenticate without an inactive feature, it emits `state` `disconnected` with `code: "unsupported_auth"`, `retryable: false`, `interactive: false`.
   - **No overlap:** The plugin emits `state` with `phase: "disconnected"` and `error: {"code": "unsupported_protocol", "message": "...", "retryable": false, "interactive": false}` and exits with code `1`.
3. `protunel` verifies that `plugin.hello.protocol` lies within `[minProtocol, maxProtocol]` and that `plugin.hello.id` matches the expected `plugin.json` `id`, then sends `start`.

### 4.3 Host-to-Plugin Messages (`stdin`)

#### 4.3.1 `hello` (Host -> Plugin)

Initiates protocol version negotiation. Must be the first message on `stdin`.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"hello"` | Yes | Message discriminator. |
| `minProtocol` | `integer` | Yes | Lowest protocol version `protunel` accepts (`>= 1`). |
| `maxProtocol` | `integer` | Yes | Highest protocol version `protunel` supports (`>= minProtocol`). |
| `features` | `string[]` | Yes | Capability tokens this `protunel` build supports (`"ipv6"`, `"session-token"`, `"webview-auth"`). May be `[]`. |

Example:
```json
{"type":"hello","minProtocol":1,"maxProtocol":1,"features":["ipv6","session-token"]}
```

#### 4.3.2 `start` (Host -> Plugin)

Supplies connection settings, persistent secrets, and an optional RAM-only session resumption token, instructing the plugin to begin connecting. Sent exactly once after `hello` completes.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"start"` | Yes | Message discriminator. |
| `config` | `object` | Yes | Non-secret plugin configuration object (same structure produced by `--parse` or defined by `plugin.json` `configFields`). See **config compatibility** below. |
| `secrets` | `Record<string, string>` | Yes | Map of persistent secret field names to plaintext UTF-8 strings (PEM blocks, passwords, pre-shared keys, or base64-encoded binary blobs such as PKCS#12). `{}` when the connection has no stored secrets. |
| `sessionToken` | `string` | No | Non-empty ephemeral token previously emitted by this VPN via `session.token` during the current `protunel` run. Omitted on fresh connections, after user disconnect, or after an `interactive: true` error. |

Example:
```json
{"type":"start","config":{"remotes":[{"host":"vpn.corp.example.com","port":1194,"proto":"udp"}],"cipher":"AES-256-GCM","username":"alice"},"secrets":{"ca":"-----BEGIN CERTIFICATE-----\nMIIBkTCB+wIJAKHHCgVZU6w9MA0GCSqGSIb3DQEBCwUAMBExDzANBgNVBAMMBnRlc3RjYQ==\n-----END CERTIFICATE-----\n","password":"correct-horse-battery-staple"},"sessionToken":"AT-9f8e7d6c5b4a3210fedcba9876543210"}
```

**Config compatibility.** `protunel` stores `config` and `secrets` as the plugin produced them and passes them back unchanged after the plugin is updated. A plugin MUST accept every `config` object and secret map produced by any earlier version with the same `id` (by `--parse` or `configFields`). A plugin that changes its config layout carries its own `"configVersion"` key inside `config` and migrates older layouts in memory on `start`; `protunel` never rewrites `config`. A config the plugin cannot use after all is reported as `invalid_config`.

#### 4.3.3 `answer` (Host -> Plugin)

Delivers user-entered responses to a pending `prompt` message.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"answer"` | Yes | Message discriminator. |
| `id` | `string` | Yes | Non-empty `id` copied verbatim from the pending `prompt` message. Plugins MUST ignore `answer` messages whose `id` does not match the active pending prompt. |
| `values` | `Record<string, string>` | Yes | Map from each `prompt.fields[].name` to the user's string value (for `choice` fields, the selected option's `value`). |

Example:
```json
{"type":"answer","id":"prompt-1","values":{"otp":"482910","group":"engineering"}}
```

#### 4.3.4 `auth_result` (Host -> Plugin)

Delivers the completion artifacts from a pending `auth_webview` SSO/SAML login.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"auth_result"` | Yes | Message discriminator. |
| `id` | `string` | Yes | Non-empty `id` copied verbatim from the pending `auth_webview` message. Plugins MUST ignore mismatched `id`s. |
| `url` | `string` | No | Final or intercepted URL at the moment the `finish` condition fired. Always present when `finish.urlPrefix` or `finish.scheme` triggered completion. |
| `cookies` | `Record<string, string>` | No | Gateway-origin cookies captured at completion (cookie name -> value). Always includes `finish.cookie` when cookie completion fired. Never includes third-party IdP cookies. |
| `headers` | `Record<string, string>` | No | Gateway-origin HTTP response headers from the completion response, with header names normalized to ASCII lowercase. Always includes `finish.header` (lowercased) when header completion fired. |

Example:
```json
{"type":"auth_result","id":"saml-1","url":"https://vpn.corp.example.com/remote/saml/login","cookies":{"SVPNCOOKIE":"0123456789abcdef0123456789abcdef"}}
```

#### 4.3.5 `stop` (Host -> Plugin)

Requests immediate graceful VPN teardown and process exit (within 5 seconds). `protunel` may send `stop` followed by closing `stdin`, or close `stdin` directly; plugins MUST handle both identically.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"stop"` | Yes | Message discriminator. |

Example:
```json
{"type":"stop"}
```

---

### 4.4 Plugin-to-Host Messages (`stdout`)

#### 4.4.1 `hello` (Plugin -> Host)

Completes version negotiation and reports plugin identity and active capabilities. Must be the first message on `stdout` (unless negotiation failed with `unsupported_protocol`).

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"hello"` | Yes | Message discriminator. |
| `protocol` | `integer` | Yes | Selected protocol version (`1`). |
| `id` | `string` | Yes | Plugin identifier (`^[a-z0-9]+(-[a-z0-9]+)*$`), matching `plugin.json` `id`. |
| `version` | `string` | Yes | Plugin SemVer string, matching `plugin.json` `version`. |
| `features` | `string[]` | Yes | Capability tokens supported by this binary (`"ipv6"`, `"session-token"`, `"webview-auth"`, `"parse"`). May be `[]`. |

Example:
```json
{"type":"hello","protocol":1,"id":"openvpn","version":"0.1.0","features":["ipv6","session-token","parse"]}
```

#### 4.4.2 `state` (Plugin -> Host)

Reports connection lifecycle transitions and structured failure metadata.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"state"` | Yes | Message discriminator. |
| `phase` | `"connecting" \| "connected" \| "reconnecting" \| "disconnected"` | Yes | Current lifecycle phase. See [Section 5](#5-state-machine-and-supervision). |
| `error` | `StateError` | No | Optional when `phase` is `"disconnected"` or `"reconnecting"`; MUST be omitted when `phase` is `"connecting"` or `"connected"`. |

`StateError` object fields:

| Field | Type | Required | Description |
|---|---|---|---|
| `code` | `string` | Yes | `snake_case` machine-readable error code (see [Section 10](#10-error-codes)). |
| `message` | `string` | Yes | Untranslated diagnostic details from the VPN server or library (must not contain secrets). |
| `retryable` | `boolean` | Yes | `true` if retrying without editing the saved configuration can succeed; `false` for permanent config/cert errors. |
| `interactive` | `boolean` | Yes | `true` if recovery requires user input (bad password, expired OTP/SAML). `protunel` **never** retries `interactive: true` errors unattended, even when `retryable` is `true`. |
| `serverIdentity` | `object` | No | For `untrusted_server` and `server_identity_changed`: `{ "kind": "pin-sha256", "value": "pin-sha256:...", "subject": "<certificate subject CN>", "reason": "<trust failure reason>" }`. |

Examples:
```json
{"type":"state","phase":"connecting"}
```
```json
{"type":"state","phase":"disconnected","error":{"code":"auth_failed","message":"AUTH_FAILED: OTP token expired","retryable":true,"interactive":true}}
```

#### 4.4.3 `prompt` (Plugin -> Host)

Requests interactive user input (passwords, TOTP/SMS codes, challenge-response text, or gateway/group selection) during `connecting` or `reconnecting`. At most one `prompt` or `auth_webview` may be pending at a time.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"prompt"` | Yes | Message discriminator. |
| `id` | `string` | Yes | Non-empty correlation ID unique within this process run (1..128 chars). |
| `message` | `string` | No | Optional server challenge banner or user instruction (e.g. `"Enter the 6-digit code from your authenticator app"`). |
| `fields` | `PromptField[]` | Yes | Ordered list of 1..16 input fields (unique `name` per prompt). |

`PromptField` object fields:

| Field | Type | Required | Description |
|---|---|---|---|
| `name` | `string` | Yes | Field key (1..64 chars) used in `answer.values[name]`. |
| `kind` | `"password" \| "otp" \| "text" \| "choice"` | Yes | UI control kind. `otp` is never offered for persistence. |
| `label` | `string` | Yes | Human-readable label shown next to the input. |
| `options` | `ChoiceOption[]` | Conditional | Required (1..100 items of `{ "value": string, "label": string }`) when `kind == "choice"`; MUST be omitted for all other kinds. |
| `default` | `string` | No | Optional initial value for `"text"` or `"choice"`; MUST be omitted for `"password"` and `"otp"`. |
| `required` | `boolean` | No | Whether non-empty input is required (defaults to `true`). |

Example:
```json
{"type":"prompt","id":"prompt-1","message":"Multi-factor authentication required","fields":[{"name":"group","kind":"choice","label":"Tunnel Group","options":[{"value":"engineering","label":"Engineering"},{"value":"ops","label":"Operations"}],"default":"engineering"},{"name":"otp","kind":"otp","label":"One-Time Code"}]}
```

#### 4.4.4 `auth_webview` (Plugin -> Host)

Requests an interactive browser-based login (SAML, OIDC, OAuth2) in an isolated ephemeral webview during `connecting` or `reconnecting`. At most one `prompt` or `auth_webview` may be pending at a time. Sent only when `"webview-auth"` is active (Section 4.2).

> **Provisional.** `auth_webview`, `auth_result` and `WebviewFinish` are not frozen with the rest of v1. They are settled in Phase 2 with the openconnect plugin, once it is confirmed which of `finish.header` and HttpOnly `finish.cookie` capture the Tauri webview (WebKitGTK, WebView2) can implement. Until then `protunel` does not advertise `"webview-auth"`.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"auth_webview"` | Yes | Message discriminator. |
| `id` | `string` | Yes | Non-empty correlation ID unique within this process run (1..128 chars). |
| `url` | `string` | Yes | Initial login URL. MUST use `https://` (`http://127.0.0.1` and `http://[::1]` are permitted only in Developer Mode and `protunel-plugin-test`). |
| `finish` | `WebviewFinish` | Yes | Completion predicate object specifying **at least one** of `urlPrefix`, `cookie`, `header`, or `scheme`. If multiple fields are set, completion fires on the **first** condition that matches (logical OR). |

`WebviewFinish` object fields (at least one required):

| Field | Type | Description |
|---|---|---|
| `urlPrefix` | `string` | Fires when the webview navigates or redirects to a URL starting with this prefix (after lowercasing URL scheme and host). |
| `cookie` | `string` | Exact case-sensitive cookie name. Fires when a non-empty cookie with this name is set for the gateway host/domain. |
| `header` | `string` | HTTP response header name (matched ASCII case-insensitively). Fires when an HTTP response from the gateway origin includes this header. |
| `scheme` | `string` | Custom URI scheme without `:` or `://` (`^[a-z][a-z0-9+.-]*$`, excluding `http`, `https`, `file`, `data`, `javascript`, `about`, `blob`, `mailto`). Fires when the webview attempts to navigate to `<scheme>:...`. |

Example:
```json
{"type":"auth_webview","id":"saml-1","url":"https://vpn.corp.example.com/remote/saml/start","finish":{"cookie":"SVPNCOOKIE"}}
```

#### 4.4.5 `session` (Plugin -> Host)

Delivers or rotates an ephemeral session resumption token (such as an OpenVPN pushed `auth-token` or an OpenConnect `SVPNCOOKIE`/`DSID`/`webvpn` cookie). May be emitted during `connecting`, `connected`, or `reconnecting`.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"session"` | Yes | Message discriminator. |
| `token` | `string` | Yes | Non-empty opaque token string (1..65536 chars). Stored by `protunel` strictly in RAM (zeroized on drop), never persisted to disk, and offered back via `start.sessionToken` on unattended reconnects. |

Example:
```json
{"type":"session","token":"AT-9f8e7d6c5b4a3210fedcba9876543210"}
```

#### 4.4.6 `network` (Plugin -> Host)

Reports Layer-3 interface addresses, pushed routes, DNS servers, DNS search domains, and tunnel MTU. MUST be emitted before transitioning to `state` `connected`. See [Section 7](#7-network-configuration-and-re-ip) for full semantics and re-IP rules.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"network"` | Yes | Message discriminator. |
| `addresses` | `string[]` | Yes | Non-empty array of assigned client IPv4/IPv6 interface addresses in CIDR form (e.g. `"10.8.0.6/24"`, `"fd00:10:8::6/64"`). |
| `routes` | `string[]` | Yes | Array of pushed/configured IPv4/IPv6 destination subnets in CIDR form (may be `[]`). |
| `excludedRoutes` | `string[]` | Yes | Array of excluded IPv4/IPv6 subnets in CIDR form (may be `[]`). |
| `dnsServers` | `string[]` | Yes | Priority-ordered array of literal IPv4/IPv6 DNS server addresses without port or CIDR prefix (may be `[]`). |
| `dnsDomains` | `string[]` | Yes | Array of pushed DNS search/split domains without leading `*.` or trailing `.` (e.g. `"corp.internal"`, may be `[]`). |
| `mtu` | `integer` | Yes | Tunnel Layer-3 IP MTU (`576 <= mtu <= 9000`; `>= 1280` when `addresses` includes any IPv6 CIDR). |

Example:
```json
{"type":"network","addresses":["10.8.0.6/24"],"routes":["10.0.0.0/8","172.16.0.0/12"],"excludedRoutes":["10.0.254.0/24"],"dnsServers":["10.0.0.53","10.0.0.54"],"dnsDomains":["corp.internal","svc.corp.internal"],"mtu":1420}
```

#### 4.4.7 `stats` (Plugin -> Host)

Reports cumulative outer transport byte counters since `start`. Optional; when emitted, plugins SHOULD rate-limit emission to at most **1 Hz** while traffic is active.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"stats"` | Yes | Message discriminator. |
| `bytesIn` | `integer` | Yes | Monotonically non-decreasing outer VPN bytes received since `start` (`>= 0`). |
| `bytesOut` | `integer` | Yes | Monotonically non-decreasing outer VPN bytes sent since `start` (`>= 0`). |

Example:
```json
{"type":"stats","bytesIn":10485760,"bytesOut":524288}
```

#### 4.4.8 `log` (Plugin -> Host)

Emits a structured diagnostic log entry for the Developer Mode live log and troubleshooting ring buffer. MUST NOT contain plaintext secrets.

| Field | Type | Required | Description |
|---|---|---|---|
| `type` | `"log"` | Yes | Message discriminator. |
| `level` | `"trace" \| "debug" \| "info" \| "warn" \| "error"` | Yes | Log severity level. |
| `message` | `string` | Yes | Diagnostic message text. |

Example:
```json
{"type":"log","level":"info","message":"TLSv1.3 control channel established with 203.0.113.10:1194"}
```

---

## 5. State Machine and Supervision

### 5.1 Lifecycle Diagram

```text
  [spawn]
     |
     v
  (hello exchange) ---- version mismatch ----> state: disconnected ---> [exit]
     |
  <- start
     |
     +---- immediate config validation error -> state: disconnected ---> [exit]
     |
     v
  state: connecting  (prompt/answer, auth_webview/auth_result, session, network)
     |          |
     |          +---- failure or stop -------> state: disconnected ---> [exit]
     v
  (network MUST precede connected)
     |
     v
  state: connected   (packets flow, stats, session rotation, soft network push)
     |          ^
     |          | (network + connected)
     v          |
  state: reconnecting (in-session transport recovery; prompt/webview if needed)
     |
     +---- unrecoverable / auth failure / stop -> state: disconnected -> [exit]
```

### 5.2 Allowed Phase Transitions and Host Actions

`disconnected` is **terminal** for a plugin process: once a plugin emits `state` with `phase: "disconnected"`, it MUST NOT transition back to `connecting` — it finishes teardown and exits. Whenever `protunel` retries after `disconnected` (or a crash), `protunel` spawns a fresh plugin process.

| From | To | Validity | What `protunel` Does |
|---|---|---|---|
| `(after start)` | `connecting` | Allowed | Marks VPN connecting (pulsing indicator); holds pending dials on readiness gate. |
| `(after start)` | `disconnected` | Allowed | Records immediate validation/startup error; evaluates error retry matrix. |
| `connecting` | `connected` | Allowed (after `network`) | Brings up `smoltcp` interface if not already configured; marks VPN ready and releases gated dials (`via_vpn_id` SSH, router `vpn` connections, DNS-over-VPN queries). Starts 60 s stability timer for backoff reset. |
| `connecting` | `disconnected` | Allowed | Cancels pending dials with connection error; tears down process; evaluates retry matrix. |
| `connected` | `reconnecting` | Allowed | Marks VPN reconnecting; gates *new* dials until `connected` + `network` return; starts link-loss socket grace timer (10 s, aborting active `smoltcp` sockets if `reconnecting` does not recover within 10 s). |
| `connected` | `disconnected` | Allowed | Immediately aborts every open socket on the VPN's `smoltcp` interface; tears down process; evaluates retry matrix. |
| `reconnecting` | `connected` | Allowed (after `network`) | Compares `network.addresses`/`mtu` (aborts sockets if addresses changed); cancels link-loss timer; releases gated dials. |
| `reconnecting` | `disconnected` | Allowed | Immediately aborts every open socket on the VPN's `smoltcp` interface; tears down process; evaluates retry matrix. |
| Any other transition | — | **Protocol error** | `protunel` kills the plugin immediately, aborts interface sockets, and treats as crash. |

**Dial readiness gate:** As proved by the spike (where dialling before connection completion lost the initial TCP SYN and added 560 ms of retransmit latency), `protunel` NEVER transmits user packets or releases waiting dials until **both** a valid `network` message has been received for the current attempt **and** `state.phase == "connected"`. Plugins MUST emit `network` before `state: {"phase": "connected"}` (both on initial connect and when recovering from `reconnecting` to `connected`).

**Timeouts.** `protunel` enforces these limits; a plugin needs no timers of its own for them:

| Limit | Value | Clock runs while | On expiry |
|---|---|---|---|
| Handshake | 5 s | from spawn until plugin `hello` | Kill, treated as crash. |
| Connect | 60 s | in `connecting` or `reconnecting`, **paused** while a `prompt` or `auth_webview` is pending | `stop`, then kill after 5 s. Recorded as `connection_timeout` (`retryable: true`, `interactive: false`). |
| User input | 300 s | a `prompt` or `auth_webview` is pending | Dialog closes, `stop` is sent, VPN ends `Disconnected` and is **not** retried (same as a user cancel). |
| Stop | 5 s | after `stop` / `stdin` EOF | Kill. |

**Prompts without a user.** A `prompt` or `auth_webview` that arrives during an **unattended** attempt (a backoff retry, a reconnect, or connect-on-launch) is never answered automatically beyond what the stored secret map already holds. `protunel` raises a desktop notification naming the VPN and shows the dialog when the user opens the window; the user-input timeout still applies, and on expiry the VPN waits in `Disconnected` for a manual reconnect.

### 5.3 Error Classification and Unattended Retry Rules

When a plugin transitions to `disconnected` (or terminates unexpectedly), `protunel`'s per-VPN supervisor decides whether to retry automatically:

| Termination Cause | `retryable` | `interactive` | Unattended Retry? | `sessionToken` in RAM | `protunel` Action |
|---|---|---|---|---|---|
| User clicked Disconnect / app exit | — | — | **No** | Cleared & zeroized | Clean stop; status `Disconnected`. |
| Interactive error (bad password/OTP, expired SAML) | `true` or `false` | **`true`** | **Never** | Cleared & zeroized | **Never retries in background** (prevents locking AD/LDAP/RADIUS accounts). Surfaces prompt/error to user (unhides in Simple mode); waits for explicit user action. |
| Fatal non-interactive error (bad config, untrusted cert, unsupported protocol) | **`false`** | **`false`** | **Never** | Cleared & zeroized | Marks VPN failed with localized summary + server text; waits for user to edit config or manually reconnect. |
| Transient network/server failure | **`true`** | **`false`** | **Yes** | Preserved | Schedules unattended reconnect with exponential backoff. |
| Unexpected crash, framing error, or exit without `disconnected` | (implicit `true`) | (implicit `false`) | **Yes** | Preserved | Logs crash + recent `stderr`, aborts interface sockets, schedules unattended reconnect with exponential backoff. |

**Backoff schedule:** Unattended retries wait **2 s, 4 s, 8 s, 16 s, then a flat 30 s** between attempts. If a session stayed in `phase: "connected"` for **at least 60 seconds** before dropping, the supervisor resets the attempt counter to `1`. Before each retry spawn, `protunel` re-reads `vpn_connections` and the encrypted secret map from SQLite/vault so credential edits made during backoff take effect immediately.

---

## 6. Authentication Flows

### 6.1 Prompts (`prompt` / `answer`)

1. The plugin emits `prompt` with a fresh `id` and one or more `fields` while in `connecting` or `reconnecting`.
2. `protunel` displays a modal credential/challenge dialog (even in Simple mode, where VPNs stay hidden unless a prompt or fatal error needs the user).
3. When the user submits the form, `protunel` sends `answer` with the matching `id` and `values`. For `kind: "password"` (never for `kind: "otp"`), `protunel` may offer a "Remember" option that updates the connection's encrypted secret map on user consent.
4. **User cancel:** If the user dismisses/cancels the prompt dialog, `protunel` sends `stop`, closes `stdin`, clears any cached `sessionToken`, and leaves the VPN `Disconnected` without retrying.

### 6.2 Browser / SAML / OIDC Authentication (`auth_webview` / `auth_result`)

1. The plugin emits `auth_webview` with `id`, an `https://` `url`, and `finish`.
2. `protunel` opens an **isolated, ephemeral webview context**:
   - Separate cookie jar and storage partition from `protunel`'s own UI webviews, wiped when the authentication flow closes.
   - Tauri IPC (`window.__TAURI__`) is **not** injected into the auth webview.
   - External popups (`window.open`) are blocked or navigated in-place.
   - It connects **directly**, never through the system proxy or the `protunel` router, so a router rule cannot send the login into the VPN it is bringing up.
3. `protunel` monitors navigations, response headers, and cookies against `finish`:
   - **`finish.urlPrefix`:** Matches as soon as a top-level navigation target URL (with scheme and ASCII hostname lowercased) begins with `finish.urlPrefix` (similarly normalized). If the target is a loopback callback (`http://127.0.0.1...` / `http://[::1]...`), `protunel` intercepts the navigation before making a TCP connection and captures the full callback URL.
   - **`finish.cookie`:** Matches as soon as the webview cookie store contains a cookie whose exact case-sensitive name equals `finish.cookie`, whose value is non-empty, and whose domain matches the host of `auth_webview.url` (the VPN gateway).
   - **`finish.header`:** Matches as soon as an HTTP response from the origin of `auth_webview.url` contains a header matching `finish.header` (ASCII case-insensitively) with a non-empty value.
   - **`finish.scheme`:** `protunel` registers a custom scheme interceptor for `<scheme>:` inside the isolated webview. When the page redirects to `<scheme>:...`, `protunel` blocks any OS-level protocol handler launch and captures the full URI.
4. **Origin-scoped data minimization:** Upon completion, `protunel` closes the auth webview and sends `auth_result` with `id`, `url`, and any captured `cookies` / `headers` **scoped strictly to the VPN gateway host/origin**. Cookies and headers set by third-party Identity Providers (such as `login.microsoftonline.com`, `okta.com`, or `accounts.google.com`) are NEVER included in `auth_result`.
5. **User cancel:** Closing the webview window before a `finish` condition triggers sends `stop` + `stdin` `EOF` and marks the VPN `Disconnected` without retrying.

### 6.3 Session Resumption Tokens (`session.token`)

- After completing an interactive SAML or OTP login, gateways frequently issue a bearer session token or cookie (e.g. OpenVPN `PUSH_REPLY` `auth-token`, Fortinet `SVPNCOOKIE`, GlobalProtect auth cookie) valid for hours.
- The plugin emits `{"type":"session","token":"..."}` whenever such a token is issued or rotated.
- `protunel` holds only the latest `token` per VPN connection **in process RAM** (wrapped in `zeroize::Zeroizing<String>`). It is **never** written to `protunel.db`, the OS vault, `resume.json`, logs, or config exports.
- If the plugin later crashes or drops due to a retryable network error, `protunel` includes `"sessionToken": "<token>"` in `start` when spawning the replacement plugin process, allowing seamless reconnection without popping up a fresh SAML webview or OTP prompt.
- **Fallback rule for plugins:** If `start.sessionToken` is provided and the VPN gateway rejects it as expired during `connecting`, the plugin SHOULD fall back directly to emitting `prompt` or `auth_webview` within the same `connecting` attempt (or, if the underlying engine cannot recover in-session, emit `state` `disconnected` with `code: "session_expired"`, `retryable: true`, `interactive: true`, causing `protunel` to clear the stale token and notify the user).

---

### 6.4 Server identity

A plugin using TLS validates the peer certificate against system trust first. The Fortinet plugin does this in openconnect's `validate_peer_cert` callback and obtains the pin with `openconnect_get_peer_cert_hash()`. When `config.serverCert` is set, it accepts the server only if that hash equals the saved pin; a mismatch ends the attempt with `server_identity_changed`. Without a saved pin, a certificate that passes system trust is accepted. A certificate that fails system trust ends the attempt with `untrusted_server`. Both errors include `serverIdentity` with `kind: "pin-sha256"`, the offered pin, certificate subject CN, and the validation reason. They are not retried unattended.

The host shows the offered identity and saves `config.serverCert` only after the person chooses **Trust and connect**, then starts a new connection. A changed pin is never accepted directly: the host shows saved and offered pins and permits only **Forget saved pin**. The next connection must pass through the untrusted-server question. The error is retained in the VPN status snapshot for a reloaded webview.

---

## 7. Network Configuration and Re-IP

### 7.1 Field Semantics and Netstack Setup

Upon receiving `network`:

- **`addresses`:** `protunel` configures one `smoltcp` (`Medium::Ip`) interface for the VPN with every CIDR in `addresses`.
  - If `addresses` contains **only IPv4** CIDRs, the VPN is marked IPv4-only: `AAAA` DNS queries over that VPN and direct IPv6 dials routed to that VPN **fail fast** without sending IPv6 packets into the tunnel. (Conversely, IPv6-only VPNs fail IPv4 dials fast.)
- **`mtu`:** `protunel` sets the `smoltcp` device MTU to `mtu` and clamps outbound/inbound TCP `MSS` to `mtu - 40` for IPv4 TCP sockets and `mtu - 60` for IPv6 TCP sockets.
- **`routes` and `excludedRoutes`:** Never applied to the host OS routing table. `protunel` uses them to suggest `IpCidr` router rules for the VPN (omitting default routes `0.0.0.0/0` and `::/0` from automatic rule suggestions unless explicitly opted into by the user, and subtracting/ordering `excludedRoutes`).
- **`dnsDomains` and `dnsServers`:**
  - `protunel` strips any leading `*.` or `.` and trailing `.` from `dnsDomains` entries and suggests `HostWildcard` router rules (`*.<domain>`, which in `protunel` matches both bare `<domain>` and all subdomains) **ahead of** the CIDR rules suggested from `routes`.
  - Any hostname matched by a router rule targeting this VPN is resolved **exclusively** against this VPN's `dnsServers` over the VPN's own `smoltcp` netstack (UDP port 53 first, with automatic TCP port 53 fallback on truncated `TC=1` responses), then dialled by resolved IP over the same VPN.
  - `protunel` skips local OS pre-resolution (`resolve_first`) for VPN rules and never queries another VPN's DNS servers.
  - A **per-VPN DNS setting** (stored in `vpn_connections`, host-side, not part of the protocol) decides which resolver a matched hostname uses:

    | Setting | Resolver |
    |---|---|
    | `auto` (default) | `network.dnsServers` over the VPN when non-empty; when empty, the host OS resolver. This matches a system OpenVPN client with `route-nopull`, which takes no pushed DNS. |
    | `manual` | User-entered DNS servers, queried over the VPN. Overrides `network.dnsServers`. |
    | `vpn-only` | `network.dnsServers` over the VPN; when empty, fails closed (`dns_failed` on the proxied connection). |

    In every mode the connection itself goes over the VPN; only the lookup differs. The UI shows which resolver is in use.

### 7.2 Re-sending `network` (Re-IP and Soft Push Updates)

A plugin may emit `network` more than once during its lifetime:
1. During `reconnecting` before emitting `state: {"phase": "connected"}` (mandatory after an in-session reconnect).
2. While `phase == "connected"` if the VPN server pushes updated configuration in place.

When a subsequent `network` message arrives, `protunel` compares it against the interface's active configuration:

- **Re-IP or incompatible MTU change (`addresses` set changed after order-independent CIDR normalization, or `mtu` decreased):**
  1. `protunel` **immediately aborts every open socket** on that VPN's `smoltcp` interface. Existing TCP streams (`russh` SSH `via_vpn_id` sessions, SFTP jobs, router SOCKS5 connections) fail immediately rather than hanging for 60 seconds waiting for SSH keepalive timeouts on a dead source IP.
  2. `protunel` updates the `smoltcp` interface `addresses` and `mtu`, updates `dnsServers`, `dnsDomains`, `routes`, and `excludedRoutes`, and accepts new dials once `phase == "connected"`.
- **Unchanged client addresses (`addresses` identical and `mtu` unchanged or increased):**
  - Active `smoltcp` sockets remain open without interruption while `protunel` atomically updates `dnsServers`, `dnsDomains`, `routes`, and `excludedRoutes` (and raises `mtu` if increased).

---

## 8. Profile Import (`plugin --parse <file>`)

### 8.1 Execution Contract

When `"parse"` is listed in `plugin.json` `features`, `protunel` imports a user-selected profile file by running:

```text
<parse-executable> --parse <absolute-file-path>
```

`<parse-executable>` is the manifest's `parser` entry for the current platform when present, else the session executable. A separate parser lets a plugin whose engine is written in one language (the C++ OpenVPN sidecar) parse profiles with a tool written in another (a Rust binary built from `crates/ovpn-profile`). Both follow the same contract.

- **Environment & isolation:** Same scrubbed environment, empty `cwd`, `NO_NEW_PRIVS` (Linux), and restricted handle list (Windows) as session mode, **without** fd `3` or `--packet-handle`, and with `stdin` closed immediately (`EOF`).
- **Limits:** `protunel` enforces a **10-second** wall-clock timeout and a **4 MiB (4,194,304 bytes)** cap on `stdout`.
- **Strict non-traversal rule:** The plugin MUST open and read **only** `<absolute-file-path>`. It MUST NEVER `open`, `stat`, resolve, or read any external file path referenced inside the profile (such as `ca /etc/openvpn/ca.crt`, `key client.key`, `auth-user-pass login.txt`, `tls-crypt ta.key`, or `pkcs12 bundle.p12`), and MUST NEVER open network sockets or perform DNS lookups. Referenced file paths are returned verbatim in `externalFiles`; `protunel` shows the resolved paths to the user and reads them itself **only after explicit user confirmation**.
- **Dangerous directives:** Directives that execute commands or load native code (e.g. OpenVPN `up`, `down`, `route-up`, `route-pre-down`, `tls-verify`, `ipchange`, `client-connect`, `learn-address`, `plugin`), Layer-2 Ethernet tap mode (`dev tap`), or nested config file includes (`config other.ovpn`) MUST be rejected with `ok: false` and `error.code: "unsupported_directive"`.

### 8.2 `--parse` Output Format (`stdout` JSON)

The plugin writes a single UTF-8 JSON object to `stdout` (validating against `#/$defs/ParseResult` in `docs/schemas/plugin-messages.schema.json`) and exits with code `0` on success (`ok: true`) or code `1` on parse/validation failure (`ok: false`). Exit code `2` indicates bad CLI invocation.

#### Success (`ok: true`, exit code `0`)

| Field | Type | Required | Description |
|---|---|---|---|
| `ok` | `true` | Yes | Discriminator indicating successful parse. |
| `suggestedName` | `string` | No | Optional human-readable connection name derived from profile metadata or remote host. |
| `config` | `object` | Yes | Normalized non-secret configuration object to store in `vpn_connections.config` and pass verbatim to `start.config`. |
| `secrets` | `Record<string, string>` | Yes | Inline secrets extracted directly from the profile (e.g. `<ca>`, `<cert>`, `<key>`, `<tls-crypt>`, `<tls-auth>`, base64 `<pkcs12>`). `{}` if none are inline. |
| `secretFields` | `SecretFieldDescriptor[]` | Yes | Metadata describing every secret key in `secrets` that this profile uses, requires from the user, or populates from `externalFiles` (`name`, `kind`: `"password" \| "pem" \| "base64" \| "text"`, `label`, `required`, `present`). |
| `suggestedRoutes` | `string[]` | Yes | Static IPv4/IPv6 CIDRs declared in the profile for inclusion (excluding `0.0.0.0/0` / `::/0` or passed for user choice; may be `[]`). |
| `suggestedExcludedRoutes` | `string[]` | Yes | Static excluded IPv4/IPv6 CIDRs declared in the profile (may be `[]`). |
| `suggestedDomains` | `string[]` | Yes | Static DNS domains declared in the profile without leading `*.` or trailing `.` (may be `[]`). |
| `externalFiles` | `ExternalFileRef[]` | Yes | Every external file path referenced by the profile, listed in source order and **never read by the plugin** (may be `[]`). |
| `warnings` | `string[]` | No | Optional non-fatal notices (e.g. ignored `verb` or `persist-tun` directives). |

`ExternalFileRef` object fields:

| Field | Type | Required | Description |
|---|---|---|---|
| `directive` | `string` | Yes | Source directive name (e.g. `"ca"`, `"tls-crypt"`, `"pkcs12"`). |
| `path` | `string` | Yes | Verbatim path string as written in the profile (never resolved or probed by the plugin). |
| `target` | `"secrets" \| "config"` | Yes | Destination map once `protunel` reads the user-confirmed file. |
| `field` | `string` | Yes | Key inside `secrets` or `config` where `protunel` places the file's contents. |
| `encoding` | `"utf8" \| "base64"` | Yes | How `protunel` encodes the file bytes into a JSON string (`"utf8"` for PEM/text, `"base64"` for binary PKCS#12). |
| `required` | `boolean` | Yes | Whether the profile cannot connect without this file. |
| `line` | `integer` | No | 1-based line number in `<file>` where the reference appeared. |

Example (`ok: true`):
```json
{
  "ok": true,
  "suggestedName": "corp-eu-west",
  "config": {
    "remotes": [{"host": "vpn-eu.corp.example.com", "port": 1194, "proto": "udp"}],
    "cipher": "AES-256-GCM",
    "auth": "SHA256",
    "verifyX509Name": {"name": "vpn-eu.corp.example.com", "mode": "name"},
    "authUserPass": true
  },
  "secrets": {
    "cert": "-----BEGIN CERTIFICATE-----\nMIIBkTCB+wIJAKHHCgVZU6w9MA0GCSqGSIb3DQEBCwUAMBExDzANBgNVBAMMBnRlc3RjYQ==\n-----END CERTIFICATE-----\n",
    "key": "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgfakeEncryptedKeyBytes0123456789abcdef\n-----END ENCRYPTED PRIVATE KEY-----\n"
  },
  "secretFields": [
    {"name": "ca", "kind": "pem", "label": "CA Certificate", "required": true, "present": false},
    {"name": "cert", "kind": "pem", "label": "Client Certificate", "required": true, "present": true},
    {"name": "key", "kind": "pem", "label": "Client Private Key", "required": true, "present": true},
    {"name": "keyPassphrase", "kind": "password", "label": "Private Key Passphrase", "required": true, "present": false},
    {"name": "tlsCrypt", "kind": "pem", "label": "TLS-Crypt Static Key", "required": true, "present": false},
    {"name": "password", "kind": "password", "label": "Account Password", "required": false, "present": false}
  ],
  "suggestedRoutes": ["10.20.0.0/16"],
  "suggestedExcludedRoutes": [],
  "suggestedDomains": ["eu.corp.internal"],
  "externalFiles": [
    {"directive": "ca", "path": "ca.crt", "target": "secrets", "field": "ca", "encoding": "utf8", "required": true, "line": 14},
    {"directive": "tls-crypt", "path": "ta.key", "target": "secrets", "field": "tlsCrypt", "encoding": "utf8", "required": true, "line": 18}
  ],
  "warnings": ["Ignored host-only directive: persist-tun"]
}
```

#### Failure (`ok: false`, exit code `1`)

| Field | Type | Required | Description |
|---|---|---|---|
| `ok` | `false` | Yes | Discriminator indicating parse failure. |
| `error` | `object` | Yes | `{ "code": "file_unreadable" \| "invalid_profile" \| "unsupported_directive", "message": string, "line"?: integer }`. |

Example (`ok: false`):
```json
{"ok":false,"error":{"code":"unsupported_directive","message":"Shell script directive 'up' is forbidden","line":27}}
```

---

## 9. `plugin.json` Manifest

Every plugin directory (`.ptplugin` archive root, installed version directory, or Developer Mode folder) MUST contain a UTF-8 `plugin.json` file at its root validating against `docs/schemas/plugin-manifest.schema.json`.

### 9.1 Manifest Fields

| Field | Type | Required | Description |
|---|---|---|---|
| `manifestVersion` | `1` | Yes | Integer manifest schema revision (must be `1`). |
| `id` | `string` | Yes | Unique plugin identifier (`^[a-z0-9]+(-[a-z0-9]+)*$`, 2..64 chars). Must match `hello.id`. |
| `name` | `string` | Yes | Display name shown in `protunel` UI (1..80 chars, e.g. `"OpenVPN"`). |
| `version` | `string` | Yes | SemVer string (`MAJOR.MINOR.PATCH` with optional prerelease/build). Must match `hello.version`. |
| `description` | `string` | Yes | Short human-readable summary (1..240 chars). |
| `author` | `string` | Yes | Author or maintainer name (1..120 chars). |
| `license` | `string` | Yes | SPDX license identifier or expression (e.g. `"GPL-3.0-only"`, `"MIT"`). |
| `kind` | `string` | No | What the plugin provides. Default `"vpn"`, the only kind in v1. A host lists only kinds it knows, so a later kind is ignored by older hosts rather than shown wrongly. |
| `homepage` | `string` | No | `https://` project or documentation URL. |
| `protocol` | `{ "min": integer, "max": integer }` | Yes | Supported protocol range (`min >= 1`, `max >= min`). Checked before spawning. |
| `executables` | `Record<PlatformKey, string>` | Yes | Map of `<os>-<arch>` keys (`"linux-x86_64"`, `"windows-x86_64"`, `"linux-aarch64"`, `"windows-aarch64"`) to relative forward-slash paths inside the plugin directory (no leading `/`, no `\`, no `..` segments). At least one entry required. |
| `parser` | `Record<PlatformKey, string>` | No | Same keys and path rules as `executables`. Executable run for `--parse` (Section 8); `executables` is used when absent or missing the current platform. |
| `features` | `Feature[]` | Yes | Subset of `["ipv6", "session-token", "webview-auth", "parse"]` (unique items). |
| `import` | `{ "extensions": string[], "label": string }` | Conditional | Required when `"parse"` is in `features`. File extensions (lowercase `^\.[a-z0-9]+$`, e.g. `[".ovpn", ".conf"]`) and file-picker filter label. |
| `configFields` | `ManifestConfigField[]` | No | Declarative form schema for creating or editing a connection directly in `protunel` UI without importing a file. Defaults to `[]`. |
| `signing` | `{ "minisignPublicKey": string }` | No | Minisign public key (`RW...` base64 string). Required for third-party `.ptplugin` distribution; pinned by `protunel` on initial install and verified on updates. |

`ManifestConfigField` object fields:

| Field | Type | Required | Description |
|---|---|---|---|
| `name` | `string` | Yes | Key written into `config` or `secrets`. |
| `target` | `"config" \| "secrets"` | Yes | Storage destination (`"secrets"` encrypts the value in the AES-256-GCM secret map; `"config"` stores it in `vpn_connections.config`). |
| `kind` | `"text" \| "number" \| "boolean" \| "select" \| "password" \| "pem"` | Yes | UI input control. `"password"` and `"pem"` are permitted only when `target == "secrets"`. |
| `label` | `string` | Yes | Human-readable field label. |
| `required` | `boolean` | No | Defaults to `false`. |
| `placeholder` | `string` | No | Input placeholder text. |
| `help` | `string` | No | Secondary helper text below the field. |
| `default` | `string \| number \| boolean` | No | Default value for new connections. Forbidden when `target == "secrets"`. |
| `options` | `ChoiceOption[]` | Conditional | Required (`minItems: 1`) when `kind == "select"`; omitted otherwise. |
| `scope` | `"shared" \| "personal"` | No | Defaults to `"personal"`. A `"shared"` field (a gateway, a realm) is the same for everyone at a site: an administrator's config export carries it. A `"personal"` field (a user name, anything per user) is never exported. Forbidden as `"shared"` when `target == "secrets"`: secrets are never exported. |

### 9.2 Example `plugin.json`

```json
{
  "manifestVersion": 1,
  "id": "openvpn",
  "name": "OpenVPN",
  "version": "0.1.0",
  "description": "Userspace OpenVPN 3 client plugin for protunel",
  "author": "protunel contributors",
  "license": "GPL-3.0-only",
  "homepage": "https://github.com/phucpham/protunel",
  "protocol": {
    "min": 1,
    "max": 1
  },
  "executables": {
    "linux-x86_64": "bin/protunel-vpn-openvpn",
    "windows-x86_64": "bin/protunel-vpn-openvpn.exe"
  },
  "parser": {
    "linux-x86_64": "bin/protunel-ovpn-parse",
    "windows-x86_64": "bin/protunel-ovpn-parse.exe"
  },
  "features": ["ipv6", "session-token", "parse"],
  "import": {
    "extensions": [".ovpn", ".conf"],
    "label": "OpenVPN profile (.ovpn, .conf)"
  },
  "configFields": [
    {
      "name": "username",
      "target": "config",
      "kind": "text",
      "label": "Username",
      "required": false,
      "placeholder": "alice"
    },
    {
      "name": "password",
      "target": "secrets",
      "kind": "password",
      "label": "Password",
      "required": false
    }
  ]
}
```

---

## 10. Error Codes

### 10.1 Session Error Codes (`state.error.code`)

`protunel` routes supervision and retry decisions using `error.interactive` and `error.retryable` (with `interactive: true` always taking precedence to block unattended retries), and uses `error.code` for localized UI summaries. Unknown `code` strings remain forward-compatible via `retryable` and `interactive`.

| `code` | Typical `retryable` | Typical `interactive` | Meaning | `protunel` Behaviour |
|---|---|---|---|---|
| `unsupported_protocol` | `false` | `false` | No overlap in `hello` protocol versions. | Stop permanently; advise updating plugin or `protunel`. |
| `unsupported_auth` | `false` | `false` | Gateway requires an authentication method whose feature is not active (Section 4.2). | Stop permanently; advise updating `protunel` or the plugin. |
| `invalid_config` | `false` | `false` | Missing/malformed `start.config` or `start.secrets`, or unsupported profile option. | Stop permanently; surface config error. |
| `auth_failed` | `true` | `true` | Gateway rejected username, password, OTP, or client auth. | Clear RAM `sessionToken`; **never retry unattended**; prompt user. |
| `session_expired` | `true` | `true` | Gateway rejected `sessionToken` or revoked session requiring re-login. | Clear RAM `sessionToken`; **never retry unattended**; ask user to sign in. |
| `key_passphrase_invalid` | `true` | `true` | Encrypted private key or PKCS#12 could not be unlocked. | **Never retry unattended**; prompt user for passphrase. |
| `cert_invalid` | `false` | `false` | A certificate failed validation for a reason outside the server identity flow, such as an invalid client certificate. | Stop permanently; surface the certificate error. |
| `untrusted_server` | `false` | `true` | A server certificate failed system trust and no pin is saved. | Show its identity and ask the person to trust it; save the pin only on approval, then reconnect. |
| `server_identity_changed` | `false` | `true` | A saved server pin differs from the certificate offered now. | Show both pins; allow only forgetting the saved pin. The next connection follows the untrusted flow. |
| `tls_handshake_failed` | `false` (mismatch) / `true` (reset) | `false` | TLS/DTLS handshake failed for non-certificate reasons. | Retry with backoff only if `retryable: true`; else stop. |
| `dns_failed` | `true` | `false` | Plugin could not resolve the VPN gateway's outer hostname. | Unattended backoff retry (`2/4/8/16/30 s`). |
| `network_unreachable` | `true` | `false` | Host network down, route unreachable, or outer TCP connection refused. | Unattended backoff retry (`2/4/8/16/30 s`). |
| `connection_timeout` | `true` | `false` | Outer connect or keepalive timed out and in-session reconnect failed. | Unattended backoff retry (`2/4/8/16/30 s`). |
| `server_disconnected` | `true` | `false` | Gateway closed the tunnel (maintenance/restart) without auth error. | Unattended backoff retry (`2/4/8/16/30 s`). |
| `address_exhausted` | `false` | `false` | Gateway IP pool exhausted or failed to assign client address. | Stop permanently; report gateway error. |
| `protocol_error` | `true` | `false` | Invalid frame length or malformed control message from peer. | Kill/teardown, abort sockets, backoff restart. |
| `internal_error` | `false` or `true` | `false` | Unexpected internal error inside the VPN engine. | Follow `retryable` flag. |

### 10.2 Parse Error Codes (`--parse` `error.code`)

| `code` | Meaning |
|---|---|
| `file_unreadable` | Target `<file>` could not be opened, exceeded size limits, or was not valid UTF-8. |
| `invalid_profile` | Syntax error, missing required directive (e.g. no `remote`), or malformed inline block. |
| `unsupported_directive` | Profile uses forbidden command-execution hooks (`up`, `down`, `plugin`, `tls-verify`), `dev tap` L2 mode, or nested `config` includes. |

---

## 11. Security Requirements for Plugins

Because a plugin runs as a child process under the desktop user's account, both `protunel` and plugin authors enforce strict boundaries:

1. **Trust and distribution tiers:**
   - **Every installed plugin**, official or third-party, is a `.ptplugin` package from the online library, a private registry, or a file. It loads only when verified against its publisher's `minisign` signature; the plugin's `minisignPublicKey` is pinned on first install and enforced on every load and update. Packages from a registry must also match the size and sha256 in that registry's signed index. Distribution details are in `docs/vpn-plugins.md`.
   - **Unsigned plugins** load **only** when the user explicitly enables Developer Mode ("Load plugin from folder").
2. **Zero host network or OS mutation:** Plugins MUST NOT open `/dev/net/tun`, Wintun, or TAP adapters, invoke `ip`/`route`/`netsh`/`resolvectl`/`nft`/`iptables`, modify registry proxy keys, or require `CAP_NET_ADMIN` / Administrator elevation.
3. **Zero UI or direct secret/DB access:** Plugins MUST NOT open GUI windows, system notifications, or browser processes (`xdg-open`, `ShellExecute`), and MUST NOT access `~/.ssh`, `protunel.db`, Secret Service, or Windows Credential Manager. All user interaction goes through `prompt` and `auth_webview`.
4. **In-memory secret handling:**
   - Secrets arrive solely on `stdin` (`start`, `answer`, `auth_result`).
   - Plugins MUST feed keys, certificates, passwords, and tokens directly from memory into their TLS/VPN library without writing temporary files to disk (using `memfd_create(MFD_CLOEXEC)` on Linux only if a legacy C API strictly requires an fd, and never writing plaintext secrets to `%TEMP%` or `/tmp`).
   - Secret buffers and `session.token` values MUST be zeroized when freed and MUST NEVER appear in `log` messages, `state.error.message`, or `stderr`.
5. **No remote or profile code execution:** Plugins MUST refuse all profile script hooks and MUST NOT download and execute server-supplied binaries/scripts (such as Cisco CSD / HostScan Trojans).
6. **Fail-closed TLS:** Server certificates MUST be verified (chain, expiry, SAN/hostname, EKU) on initial connect and every reconnect. Certificate failures MUST emit `cert_invalid` with `retryable: false`.

---

## 12. Conformance Checklist (`protunel-plugin-test`)

`protunel-plugin-test` is the standalone conformance CLI usable in any plugin's CI pipeline. A conformant v1 plugin MUST pass all applicable checks below:

1. **Manifest validation:** `plugin.json` is valid UTF-8 JSON conforming to `plugin-manifest.schema.json`; `executables` entry for the current `<os>-<arch>` exists inside the plugin directory without `..` traversal and is executable.
2. **Handshake & version negotiation:**
   - Sending `{"type":"hello","minProtocol":1,"maxProtocol":1,"features":[]}` yields a schema-valid `hello` within 5 s whose `id`, `version`, and `protocol: 1` match `plugin.json`.
   - Sending `{"type":"hello","minProtocol":99,"maxProtocol":99,"features":[]}` yields `state` `disconnected` with `code: "unsupported_protocol"`, `retryable: false`, `interactive: false`, and process exit within 5 s.
3. **Control stream hygiene & secret redaction:**
   - Every line on `stdout` across all test scenarios is valid UTF-8, `<= 1,048,576` bytes, and validates against `plugin-messages.schema.json` (`#/$defs/PluginToHostMessage`).
   - Canary secret strings injected in `start.secrets`, `start.sessionToken`, `answer.values`, and `auth_result.cookies` never appear in `stdout` (`log`, `state.error.message`) or `stderr`.
4. **Offline `--parse` safety (if `"parse"` in `features`):**
   - Valid sample profile exits `0` and validates against `#/$defs/ParseResult` (`ok: true`).
   - Profile referencing non-existent external canary paths (e.g. `ca /nonexistent/protunel-canary.pem`, `tls-crypt ../../etc/shadow`) exits `0`, lists the raw paths in `externalFiles`, and makes zero attempts to open them.
   - Profile containing shell hooks (`up /bin/sh`) or `dev tap` exits `1` with `ok: false` and `error.code == "unsupported_directive"`.
5. **State machine & readiness ordering:**
   - Valid `start` emits `state: connecting`, then `network` (valid CIDRs, `576 <= mtu <= 9000`, `>= 1280` if IPv6 present), and only then `state: connected`.
   - Malformed `start.config` transitions to `state: disconnected` (`retryable: false`, `interactive: false`) and exits cleanly without further `state` transitions.
   - Bad credentials produce `state: disconnected` with `error.interactive == true`.
6. **Packet framing, ICMP ping, and TCP round-trip:**
   - Every packet emitted on fd `3` / `--packet-handle` uses big-endian `u16` length framing with `1 <= len <= mtu + 64` and a valid raw IPv4/IPv6 header (no 4-byte TUN PI header).
   - Four ICMP echo requests through `smoltcp` receive matching ICMP echo replies.
   - A TCP connection through `smoltcp` completes its 3-way handshake on the first SYN (no dropped initial packet after `connected` + `network`) and transfers request/response payload bytes intact.
7. **Non-blocking tail-drop & malformed-frame handling:**
   - Pausing host reads on the packet channel while flooding traffic does not stall control-channel responsiveness (`stop` or control queries still complete within `< 1 s`), and resuming packet reads observes intact frame boundaries (whole-packet tail-drop only, zero partial frames).
   - Injecting an invalid frame (`Length == 0` or `Length == mtu + 65`) causes the plugin to emit `protocol_error` (or exit non-zero cleanly) within 2 s without hanging or crashing with memory corruption.
8. **Bulk throughput:**
   - Streaming a large TCP download (e.g. 100 MB) over `smoltcp` completes with verified byte count and zero framing errors, and reports achieved Mbit/s. The tool sets no threshold; the throughput release gate belongs to `protunel` (see `docs/vpn-plugins.md`).
9. **Reconnect & session token (if `"session-token"` in `features`):**
   - Simulated link drop triggers `connected -> reconnecting -> network -> connected` (or `disconnected` with `retryable: true`).
   - With `"session-token"` advertised by the tool, a `session.token` captured in run 1 and passed via `start.sessionToken` in run 2 connects without emitting `prompt` or `auth_webview`.
10. **Clean teardown (`stop` and `stdin` EOF):**
    - Both `{"type":"stop"}\n` and closing `stdin` without `stop` cause the plugin to disconnect and exit `0` within 5 s, leaving no child processes behind.
