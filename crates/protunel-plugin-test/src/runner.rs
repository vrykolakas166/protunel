//! Conformance test runner for `protunel` VPN plugins.
//!
//! Linux/Unix implementation uses fd 3 `socketpair(AF_UNIX, SOCK_STREAM, 0)` per
//! Section 2.4 of `docs/vpn-plugin-protocol.md`. Non-Unix platforms are compile-gated
//! out and report `"unsupported platform"`.

use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

#[cfg(not(unix))]
use crate::checks::CheckReport;

/// Options for `protunel-plugin-test run`.
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub plugin_dir: PathBuf,
    pub profile: Option<PathBuf>,
    pub config_file: Option<PathBuf>,
    pub offline: bool,
    pub secrets_file: Option<PathBuf>,
    pub tcp_target: Option<String>,
    pub ping_target: Option<IpAddr>,
    pub timeout: Duration,
}

/// Options for `protunel-plugin-test parse`.
#[derive(Debug, Clone)]
pub struct ParseOptions {
    pub plugin_dir: PathBuf,
    pub profile: PathBuf,
}

#[cfg(unix)]
pub use unix_impl::{run_conformance, run_parse_only};

#[cfg(not(unix))]
pub async fn run_conformance(_opts: &RunOptions) -> Result<CheckReport, String> {
    Err("unsupported platform".to_string())
}

#[cfg(not(unix))]
pub async fn run_parse_only(_opts: &ParseOptions) -> Result<CheckReport, String> {
    Err("unsupported platform".to_string())
}

/// Exit code, or the signal that ended the process.
#[cfg(unix)]
fn describe_exit(status: &std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("code {code}"),
        (None, Some(sig)) => format!("signal {sig}{}", if status.core_dumped() { " (core dumped)" } else { "" }),
        _ => "unknown status".to_string(),
    }
}

#[cfg(unix)]
mod unix_impl {
    use super::describe_exit;
    use std::collections::BTreeMap;
    use std::fs;
    use std::io;
    use std::net::{IpAddr, SocketAddr};
    use std::os::unix::io::{FromRawFd, RawFd};
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use protunel_netstack::{IpCidr, NetStack, StackConfig, TcpOptions};
    use protunel_plugin::{
        active_features, encode_frame, host_handshake_async, packet_channel, AnswerMessage, AsyncControlReader,
        AsyncControlWriter, Feature, FrameDecoder, HandshakeError, HostHelloMessage, HostToPlugin,
        JsonObject, Manifest, ParseErrorCode, ParseResult, ParseSuccess, Phase, PluginHelloMessage,
        PluginToHost, ProtocolRange, StartMessage, StateMessage, ERROR_CODE_UNSUPPORTED_PROTOCOL,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;
    use tokio::process::{Child, ChildStdin, ChildStdout, Command};
    use tokio::sync::mpsc;

    use crate::checks::{
        is_valid_l3_ip_packet, validate_parse_success, CheckReport, LifecycleTracker,
    };
    use crate::icmp::{build_echo_request, parse_echo_reply, EchoReply};
    use crate::manifest::{
        current_platform_key, load_and_validate_manifest, resolve_plugin_executable,
        select_parser_executable_rel, select_session_executable_rel,
    };
    use crate::redact::{find_leaked_secret_key, redact_text};

    use super::{ParseOptions, RunOptions};

    /// Host-side protocol features supported by `protunel-plugin-test` (Section 4.3.1).
    /// `"webview-auth"` is intentionally omitted (provisional / no UI webview in CLI).
    const HOST_FEATURES: &[&str] = &["ipv6", "session-token"];

    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
    const STOP_TIMEOUT: Duration = Duration::from_secs(5);
    const PARSE_TIMEOUT: Duration = Duration::from_secs(10);
    const PARSE_STDOUT_LIMIT: usize = 4 * 1024 * 1024;
    const STDERR_CAPTURE_LIMIT: usize = 64 * 1024;
    const PING_COUNT: u16 = 4;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> io::Result<Self> {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "{prefix}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&path)?;
            Ok(Self { path })
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn apply_scrubbed_env(cmd: &mut Command, cwd: &Path) {
        cmd.env_clear();
        cmd.env("PATH", "/usr/bin:/bin");
        cmd.env("LANG", "C.UTF-8");
        for var in ["TZ", "SSL_CERT_FILE", "SSL_CERT_DIR"] {
            if let Some(val) = std::env::var_os(var) {
                cmd.env(var, val);
            }
        }
        cmd.current_dir(cwd);
    }

    /// Closes all file descriptors `>= min_fd` in a `pre_exec` hook using only
    /// async-signal-safe syscalls.
    unsafe fn close_fds_from(min_fd: libc::c_int) {
        let mut lim = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        let max_fd = if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) == 0
            && lim.rlim_cur != libc::RLIM_INFINITY
        {
            (lim.rlim_cur as usize).min(65_536) as libc::c_int
        } else {
            4096
        };
        for fd in min_fd..max_fd {
            let _ = libc::close(fd);
        }
    }

    struct SpawnedSession {
        child: Child,
        ctrl_reader: AsyncControlReader<BufReader<ChildStdout>>,
        ctrl_writer: AsyncControlWriter<ChildStdin>,
        packet_stream: UnixStream,
        stderr_buf: Arc<Mutex<Vec<u8>>>,
        _cwd: TempDirGuard,
    }

    impl SpawnedSession {
        async fn kill_and_reap(&mut self) {
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
        }
    }

    fn spawn_session_plugin(executable: &Path) -> io::Result<SpawnedSession> {
        let cwd = TempDirGuard::new("protunel-plugin-test-cwd")?;

        let mut fds = [-1 as libc::c_int; 2];
        if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        let parent_fd: RawFd = fds[0];
        let child_fd: RawFd = fds[1];

        // Set FD_CLOEXEC and O_NONBLOCK on parent_fd.
        unsafe {
            let fd_flags = libc::fcntl(parent_fd, libc::F_GETFD);
            if fd_flags >= 0 {
                libc::fcntl(parent_fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC);
            }
            let st_flags = libc::fcntl(parent_fd, libc::F_GETFL);
            if st_flags >= 0 {
                libc::fcntl(parent_fd, libc::F_SETFL, st_flags | libc::O_NONBLOCK);
            }
        }

        let std_stream = unsafe { std::os::unix::net::UnixStream::from_raw_fd(parent_fd) };
        let packet_stream = match UnixStream::from_std(std_stream) {
            Ok(s) => s,
            Err(e) => {
                unsafe {
                    libc::close(child_fd);
                }
                return Err(e);
            }
        };

        let mut cmd = Command::new(executable);
        apply_scrubbed_env(&mut cmd, cwd.path());
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        unsafe {
            cmd.pre_exec(move || {
                libc::umask(0o077);
                #[cfg(target_os = "linux")]
                {
                    if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                if child_fd != 3 {
                    if libc::dup2(child_fd, 3) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                let flags = libc::fcntl(3, libc::F_GETFD);
                if flags < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if child_fd >= 4 {
                    let _ = libc::close(child_fd);
                }
                close_fds_from(4);
                Ok(())
            });
        }

        let spawn_res = cmd.spawn();
        unsafe {
            libc::close(child_fd);
        }
        let mut child = spawn_res?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("child stdin pipe unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("child stdout pipe unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("child stderr pipe unavailable"))?;

        let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr_buf_clone = Arc::clone(&stderr_buf);
        tokio::spawn(async move {
            let mut stderr = stderr;
            let mut chunk = [0u8; 4096];
            loop {
                match stderr.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut guard = stderr_buf_clone
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let remaining = STDERR_CAPTURE_LIMIT.saturating_sub(guard.len());
                        if remaining > 0 {
                            guard.extend_from_slice(&chunk[..n.min(remaining)]);
                        }
                    }
                }
            }
        });

        Ok(SpawnedSession {
            child,
            ctrl_reader: AsyncControlReader::new(BufReader::new(stdout)),
            ctrl_writer: AsyncControlWriter::new(stdin),
            packet_stream,
            stderr_buf,
            _cwd: cwd,
        })
    }

    struct ParseExecOutput {
        exit_code: Option<i32>,
        stdout: Vec<u8>,
        stdout_truncated: bool,
        stderr: String,
    }

    async fn exec_parse(
        parser_exe: &Path,
        profile_path: &Path,
    ) -> Result<ParseExecOutput, String> {
        let abs_profile = fs::canonicalize(profile_path).map_err(|e| {
            format!(
                "failed to resolve profile path {}: {e}",
                profile_path.display()
            )
        })?;
        let cwd = TempDirGuard::new("protunel-plugin-test-parse-cwd")
            .map_err(|e| format!("failed to create temp cwd: {e}"))?;

        let mut cmd = Command::new(parser_exe);
        cmd.arg("--parse").arg(&abs_profile);
        apply_scrubbed_env(&mut cmd, cwd.path());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        unsafe {
            cmd.pre_exec(|| {
                libc::umask(0o077);
                #[cfg(target_os = "linux")]
                {
                    if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                close_fds_from(3);
                Ok(())
            });
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn parser executable: {e}"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "parser stdout unavailable".to_string())?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| "parser stderr unavailable".to_string())?;

        let out_fut = async {
            let mut buf = Vec::new();
            let mut limited = (&mut stdout).take((PARSE_STDOUT_LIMIT + 1) as u64);
            limited
                .read_to_end(&mut buf)
                .await
                .map_err(|e| format!("failed to read parser stdout: {e}"))?;
            let truncated = buf.len() > PARSE_STDOUT_LIMIT;
            if truncated {
                buf.truncate(PARSE_STDOUT_LIMIT);
            }
            Ok::<(Vec<u8>, bool), String>((buf, truncated))
        };

        let err_fut = async {
            let mut buf = Vec::new();
            let mut limited = (&mut stderr).take(STDERR_CAPTURE_LIMIT as u64);
            let _ = limited.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        };

        let wait_fut = async {
            let (out_res, err_text, status_res) = tokio::join!(out_fut, err_fut, child.wait());
            let (out_bytes, truncated) = out_res?;
            let status = status_res.map_err(|e| format!("failed waiting for parser: {e}"))?;
            Ok::<ParseExecOutput, String>(ParseExecOutput {
                exit_code: status.code(),
                stdout: out_bytes,
                stdout_truncated: truncated,
                stderr: err_text,
            })
        };

        match tokio::time::timeout(PARSE_TIMEOUT, wait_fut).await {
            Ok(res) => res,
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                Err(format!(
                    "--parse timed out after {} s",
                    PARSE_TIMEOUT.as_secs()
                ))
            }
        }
    }

    fn load_secrets_file(path: &Path) -> Result<BTreeMap<String, String>, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed to read secrets file {}: {e}", path.display()))?;
        let val: serde_json::Value = serde_json::from_str(&raw)
            .map_err(|_| format!("secrets file {} is not valid JSON", path.display()))?;
        let obj = val
            .as_object()
            .ok_or_else(|| "secrets file must be a JSON object mapping string -> string".to_string())?;
        let mut map = BTreeMap::new();
        for (k, v) in obj {
            let s = v.as_str().ok_or_else(|| {
                format!("secret key `{k}` in secrets file must have a string value")
            })?;
            map.insert(k.clone(), s.to_string());
        }
        Ok(map)
    }

    /// Runs only the manifest and `--parse` conformance checks (`protunel-plugin-test parse`).
    pub async fn run_parse_only(opts: &ParseOptions) -> Result<CheckReport, String> {
        let mut report = CheckReport::new();
        let (manifest, _session_exe, parser_exe) =
            match validate_manifest_and_executables(&opts.plugin_dir, &mut report) {
                Some(v) => v,
                None => return Ok(report),
            };

        let _ = run_parse_checks(&manifest, &parser_exe, &opts.profile, &mut report).await;
        Ok(report)
    }

    /// Runs the full Section 12 conformance flow (`protunel-plugin-test run`).
    pub async fn run_conformance(opts: &RunOptions) -> Result<CheckReport, String> {
        let mut report = CheckReport::new();
        let (manifest, session_exe, parser_exe) =
            match validate_manifest_and_executables(&opts.plugin_dir, &mut report) {
                Some(v) => v,
                None => return Ok(report),
            };

        if opts.offline {
            run_offline_checks(&manifest, &session_exe, &mut report).await;
            return Ok(report);
        }

        let mut secrets = BTreeMap::new();
        let parsed_opt = if let Some(profile) = &opts.profile {
            run_parse_checks(&manifest, &parser_exe, profile, &mut report).await
        } else { None };

        let config: JsonObject = if let Some(path) = &opts.config_file {
            let raw = fs::read_to_string(path).map_err(|e| format!("config file: {e}"))?;
            let value: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("config JSON: {e}"))?;
            let config = value.get("config").and_then(|v| v.as_object()).ok_or("config file needs a config object")?;
            if let Some(secret_obj) = value.get("secrets").and_then(|v| v.as_object()) {
                for (k, v) in secret_obj {
                    secrets.insert(k.clone(), v.as_str().ok_or("secret values must be strings")?.to_owned());
                }
            }
            config.clone()
        } else if let Some(parsed) = parsed_opt {
            secrets.extend(parsed.secrets);
            parsed.config
        } else if !manifest.features.contains(&Feature::Parse) {
            match opts.profile.as_ref().and_then(|p| fs::read_to_string(p).ok())
                .and_then(|s| serde_json::from_str::<JsonObject>(&s).ok()) {
                Some(obj) => obj,
                None => JsonObject::new(),
            }
        } else {
            return Err("a --profile or --config file is required".into());
        };

        if let Some(secrets_path) = &opts.secrets_file {
            secrets.extend(load_secrets_file(secrets_path)?);
        }

        // Check 2b: Unsupported protocol negotiation (minProtocol: 99, maxProtocol: 99).
        run_unsupported_protocol_check(&session_exe, &secrets, &mut report).await;

        // Main session run: handshake v1, start, network+connected, optional ping/tcp, stop.
        run_primary_session(
            &manifest,
            &session_exe,
            &config,
            &secrets,
            opts,
            &mut report,
        )
        .await;

        // Second run: stdin EOF alone must cause clean exit within 5 s (Section 2.5 / 12.10).
        run_stdin_eof_check(
            &manifest,
            &session_exe,
            &config,
            &secrets,
            opts.timeout,
            &mut report,
        )
        .await;

        // Section 12.8: Throughput is explicitly not a conformance gate.
        report.skip(
            "packet.throughput",
            "throughput is not a conformance gate (spec section 12.8)",
        );

        Ok(report)
    }

    // Keep the offline sidecar probe tied to the shared protocol fixtures.
    fn offline_host_fixture(name: &str) -> HostToPlugin {
        include_str!("../../../docs/protocol-fixtures/control.jsonl")
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("fixture JSON"))
            .find(|case| case["name"].as_str() == Some(name))
            .and_then(|case| serde_json::from_value(case["message"].clone()).ok())
            .unwrap_or_else(|| panic!("missing or invalid host fixture: {name}"))
    }

    async fn run_offline_checks(manifest: &Manifest, executable: &Path, report: &mut CheckReport) {
        let empty = BTreeMap::new();
        run_unsupported_protocol_check(executable, &empty, report).await;
        for close_stdin in [false, true] {
            let label = if close_stdin { "teardown.stdin_eof" } else { "teardown.stop_message" };
            let mut session = match spawn_session_plugin(executable) {
                Ok(s) => s,
                Err(e) => { report.fail(label, e.to_string()); continue; }
            };
            match do_v1_handshake(&mut session, manifest, &empty).await {
                Ok(_) => report.pass("handshake.v1", "valid protocol v1 hello"),
                Err(e) => { report.fail("handshake.v1", e); session.kill_and_reap().await; continue; }
            }
            if close_stdin {
                // Dropping the pipe is the EOF test; AsyncWrite::shutdown does not
                // reliably close ChildStdin while the wrapper still owns it.
                drop(session.ctrl_writer);
            } else {
                let _ = session.ctrl_writer.write_message(&offline_host_fixture("stop")).await;
            }
            match tokio::time::timeout(STOP_TIMEOUT, session.child.wait()).await {
                Ok(Ok(status)) if status.success() => report.pass(label, "clean exit within 5 s"),
                Ok(Ok(status)) => report.fail(label, format!("exit was {}", describe_exit(&status))),
                Ok(Err(e)) => report.fail(label, format!("wait failed: {e}")),
                Err(_) => { report.fail(label, "did not exit within 5 s"); let _ = session.child.kill().await; }
            }
        }
        let mut session = match spawn_session_plugin(executable) {
            Ok(s) => s,
            Err(e) => { report.fail("config.invalid", e.to_string()); return; }
        };
        if let Err(e) = do_v1_handshake(&mut session, manifest, &empty).await {
            report.fail("config.invalid", e); session.kill_and_reap().await; return;
        }
        let bad = offline_host_fixture("start");
        let _ = session.ctrl_writer.write_message(&bad).await;
        // Spec 4.4.2 lets a plugin go straight to disconnected, so the error
        // may come with the first state or after a connecting one.
        let mut got_error = false;
        for _ in 0..2 {
            match tokio::time::timeout(HANDSHAKE_TIMEOUT, session.ctrl_reader.read_message::<PluginToHost>()).await {
                Ok(Ok(Some(PluginToHost::State(state)))) => {
                    if let Some(error) = state.error.as_ref() {
                        got_error = error.code == "invalid_config";
                        break;
                    }
                }
                _ => break,
            }
        }
        if got_error { report.pass("config.invalid", "invalid configuration rejected"); }
        else { report.fail("config.invalid", "missing invalid_config state error"); }
        let _ = session.child.wait().await;
    }

    async fn answer_prompt(session: &mut SpawnedSession, prompt: &protunel_plugin::PromptMessage) -> Result<(), String> {
        let mut values = BTreeMap::new();
        for field in &prompt.fields {
            let env_name = format!("PROTUNEL_TEST_PROMPT_{}", field.name.to_ascii_uppercase());
            let value = match std::env::var(&env_name) {
                Ok(v) => v,
                Err(_) => {
                    let label = field.label.clone();
                    tokio::task::spawn_blocking(move || read_terminal_prompt(&label)).await
                        .map_err(|_| "terminal prompt task failed".to_string())??
                }
            };
            values.insert(field.name.clone(), value);
        }
        session.ctrl_writer.write_message(&HostToPlugin::Answer(AnswerMessage {id: prompt.id.clone(), values}))
            .await.map_err(|e| format!("failed to answer prompt: {e}"))
    }

    fn read_terminal_prompt(label: &str) -> Result<String, String> {
        use std::io::{BufRead, Write};
        use std::os::fd::AsRawFd;
        let mut tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty")
            .map_err(|_| "no terminal available; set PROTUNEL_TEST_PROMPT_<NAME>".to_string())?;
        write!(tty, "{label}: ").map_err(|e| e.to_string())?;
        tty.flush().map_err(|e| e.to_string())?;
        let fd = tty.as_raw_fd();
        let mut old: libc::termios = unsafe { std::mem::zeroed() };
        let has_termios = unsafe { libc::tcgetattr(fd, &mut old) } == 0;
        if has_termios {
            let mut hidden = old;
            hidden.c_lflag &= !libc::ECHO;
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &hidden); }
        }
        let mut input = String::new();
        let read_result = std::io::BufReader::new(&tty).read_line(&mut input);
        if has_termios { unsafe { libc::tcsetattr(fd, libc::TCSANOW, &old); } }
        let _ = writeln!(tty);
        read_result.map_err(|e| e.to_string())?;
        Ok(input.trim_end_matches(['\r','\n']).to_string())
    }

    fn validate_manifest_and_executables(
        plugin_dir: &Path,
        report: &mut CheckReport,
    ) -> Option<(Manifest, PathBuf, PathBuf)> {
        let manifest = match load_and_validate_manifest(plugin_dir) {
            Ok(m) => {
                report.pass(
                    "manifest.valid",
                    format!("id=`{}` version=`{}` protocol={}..={}", m.id, m.version, m.protocol.min, m.protocol.max),
                );
                m
            }
            Err(e) => {
                report.fail("manifest.valid", e);
                return None;
            }
        };

        let Some(plat) = current_platform_key() else {
            report.fail(
                "manifest.executable",
                format!(
                    "unsupported platform {}-{}",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            );
            return None;
        };

        let session_exe = match select_session_executable_rel(&manifest, plat)
            .and_then(|rel| resolve_plugin_executable(plugin_dir, rel))
        {
            Ok(p) => p,
            Err(e) => {
                report.fail("manifest.executable", e);
                return None;
            }
        };

        let parser_exe = if manifest.features.contains(&Feature::Parse) {
            match select_parser_executable_rel(&manifest, plat)
                .and_then(|rel| resolve_plugin_executable(plugin_dir, rel))
            {
                Ok(p) => p,
                Err(e) => {
                    report.fail("manifest.executable", format!("parser executable: {e}"));
                    return None;
                }
            }
        } else {
            session_exe.clone()
        };

        report.pass(
            "manifest.executable",
            format!("resolved `{plat}` executable"),
        );

        Some((manifest, session_exe, parser_exe))
    }

    async fn run_parse_checks(
        manifest: &Manifest,
        parser_exe: &Path,
        profile: &Path,
        report: &mut CheckReport,
    ) -> Option<ParseSuccess> {
        if !manifest.features.contains(&Feature::Parse) {
            report.skip(
                "parse.valid_profile",
                "plugin does not advertise `parse` feature",
            );
            report.skip(
                "parse.output_shape",
                "plugin does not advertise `parse` feature",
            );
            report.skip(
                "parse.external_files_non_traversal",
                "plugin does not advertise `parse` feature",
            );
            report.skip(
                "parse.forbidden_directives",
                "plugin does not advertise `parse` feature",
            );
            return None;
        }

        let exec_out = match exec_parse(parser_exe, profile).await {
            Ok(o) => o,
            Err(e) => {
                report.fail("parse.valid_profile", e);
                return None;
            }
        };

        if exec_out.stdout_truncated {
            report.fail(
                "parse.valid_profile",
                format!("--parse stdout exceeded {} bytes limit", PARSE_STDOUT_LIMIT),
            );
            return None;
        }

        if exec_out.exit_code != Some(0) {
            report.fail(
                "parse.valid_profile",
                format!(
                    "--parse exited with {:?} (expected 0)",
                    exec_out.exit_code
                ),
            );
            return None;
        }

        let stdout_str = match std::str::from_utf8(&exec_out.stdout) {
            Ok(s) => s,
            Err(e) => {
                report.fail(
                    "parse.valid_profile",
                    format!("--parse stdout is not valid UTF-8: {e}"),
                );
                return None;
            }
        };

        let parsed_res: ParseResult = match serde_json::from_str(stdout_str) {
            Ok(r) => r,
            Err(e) => {
                report.fail(
                    "parse.valid_profile",
                    format!("--parse stdout failed ParseResult decoding: {e}"),
                );
                return None;
            }
        };

        let parsed = match parsed_res {
            ParseResult::Success(s) => {
                report.pass(
                    "parse.valid_profile",
                    format!(
                        "exit 0, ok=true, {} secret field(s), {} external file(s)",
                        s.secret_fields.len(),
                        s.external_files.len()
                    ),
                );
                s
            }
            ParseResult::Failure(f) => {
                report.fail(
                    "parse.valid_profile",
                    format!(
                        "expected ok=true, got failure {:?}: {}",
                        f.error.code, f.error.message
                    ),
                );
                return None;
            }
        };

        if let Some(leaked_key) = find_leaked_secret_key(&exec_out.stderr, &parsed.secrets) {
            report.fail(
                "parse.output_shape",
                format!("secret key `{leaked_key}` leaked to --parse stderr"),
            );
        } else {
            match validate_parse_success(&parsed) {
                Ok(()) => report.pass(
                    "parse.output_shape",
                    "ParseSuccess fields conform to Section 8.2",
                ),
                Err(e) => report.fail("parse.output_shape", e),
            }
        }

        // Synthetic OpenVPN-syntax Section 12.4 checks when `.ovpn` is supported.
        let supports_ovpn = manifest
            .import
            .as_ref()
            .map(|i| i.extensions.iter().any(|e| e == ".ovpn"))
            .unwrap_or(false);

        if supports_ovpn {
            run_ovpn_canary_parse_checks(parser_exe, report).await;
        } else {
            report.skip(
                "parse.external_files_non_traversal",
                "synthetic canary check applies to `.ovpn` parsers",
            );
            report.skip(
                "parse.forbidden_directives",
                "synthetic forbidden-directive check applies to `.ovpn` parsers",
            );
        }

        Some(parsed)
    }

    async fn run_ovpn_canary_parse_checks(parser_exe: &Path, report: &mut CheckReport) {
        let Ok(tmp) = TempDirGuard::new("protunel-plugin-test-ovpn") else {
            report.skip(
                "parse.external_files_non_traversal",
                "failed to create temp dir for synthetic profile",
            );
            report.skip(
                "parse.forbidden_directives",
                "failed to create temp dir for synthetic profile",
            );
            return;
        };

        // 1. Canary external files (must NOT be opened; must appear verbatim in externalFiles).
        let canary_path = tmp.path().join("canary.ovpn");
        let canary_body = "\
client
dev tun
proto udp
remote 198.51.100.1 1194
ca /nonexistent/protunel-canary.pem
tls-crypt ../../etc/shadow
";
        if fs::write(&canary_path, canary_body).is_ok() {
            match exec_parse(parser_exe, &canary_path).await {
                Ok(out) if out.exit_code == Some(0) => {
                    match serde_json::from_slice::<ParseResult>(&out.stdout) {
                        Ok(ParseResult::Success(s)) => {
                            let has_ca = s
                                .external_files
                                .iter()
                                .any(|f| f.path == "/nonexistent/protunel-canary.pem");
                            let has_tc = s
                                .external_files
                                .iter()
                                .any(|f| f.path == "../../etc/shadow");
                            if has_ca && has_tc {
                                report.pass(
                                    "parse.external_files_non_traversal",
                                    "canary external paths listed verbatim without opening",
                                );
                            } else {
                                report.fail(
                                    "parse.external_files_non_traversal",
                                    "canary external paths missing from externalFiles",
                                );
                            }
                        }
                        _ => report.fail(
                            "parse.external_files_non_traversal",
                            "canary profile did not return ParseSuccess",
                        ),
                    }
                }
                Ok(out) => report.fail(
                    "parse.external_files_non_traversal",
                    format!("canary profile exited {:?} (expected 0)", out.exit_code),
                ),
                Err(e) => report.fail("parse.external_files_non_traversal", e),
            }
        }

        // 2. Forbidden directive (`up /bin/sh`) must exit 1 with `unsupported_directive`.
        let forbidden_path = tmp.path().join("forbidden.ovpn");
        let forbidden_body = "\
client
dev tun
proto udp
remote 198.51.100.1 1194
up /bin/sh
";
        if fs::write(&forbidden_path, forbidden_body).is_ok() {
            match exec_parse(parser_exe, &forbidden_path).await {
                Ok(out) if out.exit_code == Some(1) => {
                    match serde_json::from_slice::<ParseResult>(&out.stdout) {
                        Ok(ParseResult::Failure(f))
                            if f.error.code == ParseErrorCode::UnsupportedDirective =>
                        {
                            report.pass(
                                "parse.forbidden_directives",
                                "rejected `up /bin/sh` with exit 1 and unsupported_directive",
                            );
                        }
                        Ok(other) => report.fail(
                            "parse.forbidden_directives",
                            format!("expected unsupported_directive failure, got {other:?}"),
                        ),
                        Err(e) => report.fail(
                            "parse.forbidden_directives",
                            format!("invalid ParseResult JSON: {e}"),
                        ),
                    }
                }
                Ok(out) => report.fail(
                    "parse.forbidden_directives",
                    format!("forbidden directive exited {:?} (expected 1)", out.exit_code),
                ),
                Err(e) => report.fail("parse.forbidden_directives", e),
            }
        }
    }

    async fn run_unsupported_protocol_check(
        session_exe: &Path,
        secrets: &BTreeMap<String, String>,
        report: &mut CheckReport,
    ) {
        let mut session = match spawn_session_plugin(session_exe) {
            Ok(s) => s,
            Err(e) => {
                report.fail(
                    "handshake.unsupported_protocol",
                    format!("failed to spawn plugin: {e}"),
                );
                return;
            }
        };

        let hello_99 = HostToPlugin::Hello(HostHelloMessage {
            min_protocol: 99,
            max_protocol: 99,
            features: Vec::new(),
        });
        if let Err(e) = session.ctrl_writer.write_message(&hello_99).await {
            session.kill_and_reap().await;
            report.fail(
                "handshake.unsupported_protocol",
                format!("failed to write hello(99): {e}"),
            );
            return;
        }

        let msg_res = tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            session.ctrl_reader.read_message::<PluginToHost>(),
        )
        .await;

        let valid_reply = match msg_res {
            Ok(Ok(Some(PluginToHost::State(StateMessage {
                phase: Phase::Disconnected,
                error: Some(err),
            })))) => {
                if err.code != ERROR_CODE_UNSUPPORTED_PROTOCOL {
                    Err(format!(
                        "expected error.code `unsupported_protocol`, got `{}`",
                        err.code
                    ))
                } else if err.retryable || err.interactive {
                    Err(format!(
                        "expected retryable=false, interactive=false (got retryable={}, interactive={})",
                        err.retryable, err.interactive
                    ))
                } else {
                    Ok(())
                }
            }
            Ok(Ok(Some(other))) => Err(format!(
                "expected state disconnected with unsupported_protocol, got {other:?}"
            )),
            Ok(Ok(None)) => Err("plugin closed stdout before responding to hello(99)".into()),
            Ok(Err(e)) => Err(format!("control read error: {}", redact_text(&e.to_string(), secrets))),
            Err(_) => Err("timed out after 5 s waiting for unsupported_protocol reply".into()),
        };

        let exit_res = tokio::time::timeout(HANDSHAKE_TIMEOUT, session.child.wait()).await;
        match (valid_reply, exit_res) {
            (Ok(()), Ok(Ok(status))) => {
                if status.code() == Some(1) {
                    report.pass(
                        "handshake.unsupported_protocol",
                        "emitted unsupported_protocol (retryable=false, interactive=false) and exited 1",
                    );
                } else {
                    report.fail(
                        "handshake.unsupported_protocol",
                        format!(
                            "emitted unsupported_protocol but exited with {:?} (expected 1)",
                            status.code()
                        ),
                    );
                }
            }
            (Err(reason), _) => {
                session.kill_and_reap().await;
                report.fail("handshake.unsupported_protocol", reason);
            }
            (Ok(()), Ok(Err(e))) => {
                session.kill_and_reap().await;
                report.fail(
                    "handshake.unsupported_protocol",
                    format!("failed waiting for exit: {e}"),
                );
            }
            (Ok(()), Err(_)) => {
                session.kill_and_reap().await;
                report.fail(
                    "handshake.unsupported_protocol",
                    "plugin did not exit within 5 s after unsupported_protocol",
                );
            }
        }
    }

    async fn do_v1_handshake(
        session: &mut SpawnedSession,
        manifest: &Manifest,
        secrets: &BTreeMap<String, String>,
    ) -> Result<(PluginHelloMessage, Vec<String>), String> {
        let host_features: Vec<String> = HOST_FEATURES.iter().map(|s| (*s).to_string()).collect();
        let res = tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            host_handshake_async(
                session.ctrl_reader.inner_mut(),
                session.ctrl_writer.inner_mut(),
                ProtocolRange::v1(),
                &host_features,
                Some(&manifest.id),
            ),
        )
        .await;

        let hello = match res {
            Ok(Ok(h)) => h,
            Ok(Err(HandshakeError::PluginIdMismatch { expected, actual })) => {
                return Err(format!(
                    "hello.id `{actual}` does not match manifest.id `{expected}`"
                ));
            }
            Ok(Err(e)) => {
                return Err(redact_text(&e.to_string(), secrets));
            }
            Err(_) => {
                return Err("timed out after 5 s waiting for plugin hello".to_string());
            }
        };

        if hello.version != manifest.version {
            return Err(format!(
                "hello.version `{}` does not match manifest.version `{}`",
                hello.version, manifest.version
            ));
        }

        let negotiated = active_features(&host_features, &hello.features);
        Ok((hello, negotiated))
    }

    struct PacketStats {
        frames_received: u64,
        framing_error: Option<String>,
        invalid_ip_packets: u64,
    }

    async fn run_primary_session(
        manifest: &Manifest,
        session_exe: &Path,
        config: &JsonObject,
        secrets: &BTreeMap<String, String>,
        opts: &RunOptions,
        report: &mut CheckReport,
    ) {
        let mut session = match spawn_session_plugin(session_exe) {
            Ok(s) => s,
            Err(e) => {
                report.fail("handshake.v1", format!("failed to spawn plugin: {e}"));
                return;
            }
        };

        let mut hygiene_errors: Vec<String> = Vec::new();
        let mut leaked_key: Option<String> = None;

        let (hello, negotiated_features) = match do_v1_handshake(&mut session, manifest, secrets).await
        {
            Ok(v) => {
                report.pass(
                    "handshake.v1",
                    format!(
                        "protocol={} id=`{}` version=`{}` active_features=[{}]",
                        v.0.protocol,
                        v.0.id,
                        v.0.version,
                        v.1.join(",")
                    ),
                );
                v
            }
            Err(e) => {
                session.kill_and_reap().await;
                report.fail("handshake.v1", e);
                return;
            }
        };
        let _ = hello;

        // Send `start`.
        let start_msg = HostToPlugin::Start(StartMessage {
            config: config.clone(),
            secrets: secrets.clone(),
            session_token: None,
        });
        if let Err(e) = session.ctrl_writer.write_message(&start_msg).await {
            session.kill_and_reap().await;
            report.fail(
                "lifecycle.readiness_order",
                format!("failed to send start: {}", redact_text(&e.to_string(), secrets)),
            );
            return;
        }

        // Wait for `network` + `state: connected` within `opts.timeout`.
        let mut tracker = LifecycleTracker::new();
        let deadline = tokio::time::Instant::now() + opts.timeout;
        while !tracker.saw_connected {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                hygiene_errors.push(format!(
                    "timed out after {} s waiting for state `connected`",
                    opts.timeout.as_secs()
                ));
                break;
            }
            match tokio::time::timeout(
                deadline - now,
                session.ctrl_reader.read_message::<PluginToHost>(),
            )
            .await
            {
                Ok(Ok(Some(msg))) => {
                    check_message_for_leaks(&msg, secrets, &mut leaked_key);
                    if let PluginToHost::Prompt(prompt) = &msg {
                        if let Err(e) = answer_prompt(&mut session, prompt).await { hygiene_errors.push(e); break; }
                    }
                    tracker.observe(&msg, &negotiated_features);
                    if tracker.phase == Some(Phase::Disconnected) {
                        break;
                    }
                }
                Ok(Ok(None)) => {
                    hygiene_errors.push("plugin closed stdout before reaching `connected`".into());
                    break;
                }
                Ok(Err(e)) => {
                    hygiene_errors.push(format!(
                        "control stream error: {}",
                        redact_text(&e.to_string(), secrets)
                    ));
                    break;
                }
                Err(_) => {
                    hygiene_errors.push(format!(
                        "timed out after {} s waiting for state `connected`",
                        opts.timeout.as_secs()
                    ));
                    break;
                }
            }
        }

        report.push(tracker.evaluate_readiness());

        // If connected with a valid network config, bring up the packet pump + NetStack.
        if tracker.saw_connected && !tracker.parsed_addresses.is_empty() {
            let net = tracker.latest_network.as_ref().unwrap().clone();
            let addrs = tracker.parsed_addresses.clone();
            let effective_mtu = net.mtu;

            let (pkt_rd, pkt_wr) = session.packet_stream.into_split();
            let (stack_in_tx, stack_in_rx) = mpsc::channel::<Vec<u8>>(512);
            let (stack_out_tx, mut stack_out_rx) = mpsc::channel::<Vec<u8>>(512);
            let (icmp_out_tx, mut icmp_out_rx) = mpsc::channel::<Vec<u8>>(64);
            let (icmp_in_tx, mut icmp_in_rx) = mpsc::channel::<EchoReply>(64);

            // Tail-drop outbound queue using `protunel_plugin::packet_channel`.
            let (q_tx, mut q_rx) = packet_channel();
            let q_tx_stack = q_tx.clone();
            let q_tx_icmp = q_tx;

            let stack = NetStack::spawn(
                StackConfig {
                    addresses: addrs.clone(),
                    mtu: effective_mtu as usize,
                },
                stack_in_rx,
                stack_out_tx,
            );

            // Forward NetStack & ICMP outbound packets into the tail-drop queue.
            let mux_task = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        Some(pkt) = stack_out_rx.recv() => {
                            let _ = q_tx_stack.send(pkt);
                        }
                        Some(pkt) = icmp_out_rx.recv() => {
                            let _ = q_tx_icmp.send(pkt);
                        }
                        else => break,
                    }
                }
            });

            // Frame and write outbound packets atomically onto fd 3.
            let writer_task = tokio::spawn(async move {
                let mut pkt_wr = pkt_wr;
                while let Some(pkt) = q_rx.recv().await {
                    if let Ok(frame) = encode_frame(&pkt, effective_mtu) {
                        if pkt_wr.write_all(&frame).await.is_err() {
                            break;
                        }
                    }
                }
            });

            // Read and validate inbound framed packets from fd 3.
            let pkt_stats = Arc::new(Mutex::new(PacketStats {
                frames_received: 0,
                framing_error: None,
                invalid_ip_packets: 0,
            }));
            let pkt_stats_rd = Arc::clone(&pkt_stats);
            let reader_task = tokio::spawn(async move {
                let mut pkt_rd = pkt_rd;
                let mut decoder = FrameDecoder::with_effective_mtu(effective_mtu)
                    .unwrap_or_else(|_| FrameDecoder::new());
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match pkt_rd.read(&mut buf).await {
                        Ok(0) => {
                            if let Err(e) = decoder.finish() {
                                let mut st = pkt_stats_rd
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                if st.framing_error.is_none() {
                                    st.framing_error = Some(e.to_string());
                                }
                            }
                            break;
                        }
                        Ok(n) => {
                            decoder.push(&buf[..n]);
                            loop {
                                match decoder.next_frame() {
                                    Ok(Some(pkt)) => {
                                        {
                                            let mut st = pkt_stats_rd
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner());
                                            st.frames_received += 1;
                                            if !is_valid_l3_ip_packet(&pkt) {
                                                st.invalid_ip_packets += 1;
                                            }
                                        }
                                        if let Some(reply) = parse_echo_reply(&pkt) {
                                            let _ = icmp_in_tx.try_send(reply);
                                        }
                                        let _ = stack_in_tx.try_send(pkt);
                                    }
                                    Ok(None) => break,
                                    Err(e) => {
                                        let mut st = pkt_stats_rd
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner());
                                        if st.framing_error.is_none() {
                                            st.framing_error = Some(e.to_string());
                                        }
                                        return;
                                    }
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
            });

            // Optional ICMP ping x4.
            match opts.ping_target {
                Some(target_ip) => {
                    run_ping_check(
                        &addrs,
                        target_ip,
                        &icmp_out_tx,
                        &mut icmp_in_rx,
                        opts.timeout,
                        report,
                    )
                    .await;
                }
                None => report.skip("packet.icmp_ping", "--ping not specified"),
            }

            // Optional TCP connect.
            match &opts.tcp_target {
                Some(target) => {
                    run_tcp_check(&stack, &addrs, target, opts.timeout, report).await;
                }
                None => report.skip("packet.tcp_connect", "--tcp not specified"),
            }

            // Send `stop` while the packet channel is still open: the host
            // closing fd 3 first is a protocol error the plugin must report,
            // so the data plane is torn down only after the plugin exited.
            let stop_res = session.ctrl_writer.write_message(&HostToPlugin::Stop).await;
            let _ = session.ctrl_writer.inner_mut().shutdown().await;
            if let Err(e) = stop_res {
                report.fail("teardown.stop_message", format!("failed to send stop: {e}"));
                let _ = session.child.kill().await;
                let _ = session.child.wait().await;
            } else {
                drain_and_wait_exit(
                    &mut session.ctrl_reader,
                    &mut session.child,
                    &mut tracker,
                    &negotiated_features,
                    secrets,
                    &mut hygiene_errors,
                    &mut leaked_key,
                    "teardown.stop_message",
                    report,
                )
                .await;
            }

            stack.shutdown();
            drop(stack);
            drop(icmp_out_tx);
            mux_task.abort();
            writer_task.abort();
            let _ = tokio::time::timeout(Duration::from_millis(200), reader_task).await;

            // Evaluate packet framing check.
            let st = pkt_stats.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(err) = &st.framing_error {
                report.fail("packet.framing", format!("framing error: {err}"));
            } else if st.invalid_ip_packets > 0 {
                report.fail(
                    "packet.framing",
                    format!(
                        "{} of {} received packet(s) had invalid L3 IPv4/IPv6 header",
                        st.invalid_ip_packets, st.frames_received
                    ),
                );
            } else {
                report.pass(
                    "packet.framing",
                    format!("{} packet(s) received with valid framing and L3 headers", st.frames_received),
                );
            }
        } else {
            report.skip("packet.framing", "skipped because plugin did not connect");
            report.skip("packet.icmp_ping", "skipped because plugin did not connect");
            report.skip("packet.tcp_connect", "skipped because plugin did not connect");
            report.skip(
                "teardown.stop_message",
                "skipped because plugin did not connect",
            );
            session.kill_and_reap().await;
        }

        // Check stderr for leaked secrets.
        let stderr_text = {
            let guard = session.stderr_buf.lock().unwrap_or_else(|e| e.into_inner());
            String::from_utf8_lossy(&guard).into_owned()
        };
        if leaked_key.is_none() {
            leaked_key = find_leaked_secret_key(&stderr_text, secrets);
        }

        // Record control stream hygiene & secret redaction checks.
        if hygiene_errors.is_empty() {
            report.pass(
                "control.stream_hygiene",
                "all stdout lines were valid UTF-8 JSON control messages <= 1 MiB",
            );
        } else {
            report.fail("control.stream_hygiene", hygiene_errors.join("; "));
        }

        if let Some(key) = leaked_key {
            report.fail(
                "control.secret_redaction",
                format!("secret value for key `{key}` appeared in plugin stdout or stderr"),
            );
        } else if secrets.is_empty() {
            report.pass(
                "control.secret_redaction",
                "no secrets configured; stdout/stderr clean",
            );
        } else {
            report.pass(
                "control.secret_redaction",
                format!("0 leaks across {} secret key(s)", secrets.len()),
            );
        }
    }

    async fn run_stdin_eof_check(
        manifest: &Manifest,
        session_exe: &Path,
        config: &JsonObject,
        secrets: &BTreeMap<String, String>,
        timeout: Duration,
        report: &mut CheckReport,
    ) {
        let mut session = match spawn_session_plugin(session_exe) {
            Ok(s) => s,
            Err(e) => {
                report.fail(
                    "teardown.stdin_eof",
                    format!("failed to spawn plugin for stdin-EOF run: {e}"),
                );
                return;
            }
        };

        let (_, negotiated) = match do_v1_handshake(&mut session, manifest, secrets).await {
            Ok(v) => v,
            Err(e) => {
                session.kill_and_reap().await;
                report.fail("teardown.stdin_eof", format!("handshake failed: {e}"));
                return;
            }
        };

        let start_msg = HostToPlugin::Start(StartMessage {
            config: config.clone(),
            secrets: secrets.clone(),
            session_token: None,
        });
        if let Err(e) = session.ctrl_writer.write_message(&start_msg).await {
            session.kill_and_reap().await;
            report.fail(
                "teardown.stdin_eof",
                format!("failed to send start: {}", redact_text(&e.to_string(), secrets)),
            );
            return;
        }

        let mut tracker = LifecycleTracker::new();
        let deadline = tokio::time::Instant::now() + timeout;
        while !tracker.saw_connected {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                session.kill_and_reap().await;
                report.fail(
                    "teardown.stdin_eof",
                    "timed out waiting for `connected` before closing stdin",
                );
                return;
            }
            match tokio::time::timeout(
                deadline - now,
                session.ctrl_reader.read_message::<PluginToHost>(),
            )
            .await
            {
                Ok(Ok(Some(msg))) => {
                    if let PluginToHost::Prompt(prompt) = &msg {
                        if let Err(e) = answer_prompt(&mut session, prompt).await { report.fail("teardown.stdin_eof", e); session.kill_and_reap().await; return; }
                    }
                    tracker.observe(&msg, &negotiated);
                    if tracker.phase == Some(Phase::Disconnected) {
                        session.kill_and_reap().await;
                        report.fail(
                            "teardown.stdin_eof",
                            "plugin disconnected before reaching `connected`",
                        );
                        return;
                    }
                }
                _ => {
                    session.kill_and_reap().await;
                    report.fail(
                        "teardown.stdin_eof",
                        "control channel ended before reaching `connected`",
                    );
                    return;
                }
            }
        }

        // Close stdin WITHOUT sending `stop`. `shutdown()` does not reliably
        // close ChildStdin while the wrapper still owns it; dropping it does.
        drop(session.ctrl_writer);
        let mut ignored_hygiene = Vec::new();
        let mut ignored_leak = None;
        drain_and_wait_exit(
            &mut session.ctrl_reader,
            &mut session.child,
            &mut tracker,
            &negotiated,
            secrets,
            &mut ignored_hygiene,
            &mut ignored_leak,
            "teardown.stdin_eof",
            report,
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn drain_and_wait_exit(
        ctrl_reader: &mut AsyncControlReader<BufReader<ChildStdout>>,
        child: &mut Child,
        tracker: &mut LifecycleTracker,
        negotiated_features: &[String],
        secrets: &BTreeMap<String, String>,
        hygiene_errors: &mut Vec<String>,
        leaked_key: &mut Option<String>,
        check_name: &str,
        report: &mut CheckReport,
    ) {
        let start = Instant::now();
        let deadline = tokio::time::Instant::now() + STOP_TIMEOUT;

        // Drain stdout until EOF or stop deadline.
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            match tokio::time::timeout(deadline - now, ctrl_reader.read_message::<PluginToHost>())
                .await
            {
                Ok(Ok(Some(msg))) => {
                    check_message_for_leaks(&msg, secrets, leaked_key);
                    tracker.observe(&msg, negotiated_features);
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    hygiene_errors.push(format!(
                        "control error during teardown: {}",
                        redact_text(&e.to_string(), secrets)
                    ));
                    break;
                }
                Err(_) => break,
            }
        }

        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, child.wait()).await {
            Ok(Ok(status)) => {
                let elapsed_ms = start.elapsed().as_millis();
                if status.code() == Some(0) {
                    report.pass(check_name, format!("exited with code 0 in {elapsed_ms} ms"));
                } else {
                    report.fail(
                        check_name,
                        format!("exited with {} in {elapsed_ms} ms (expected 0)", describe_exit(&status)),
                    );
                }
            }
            Ok(Err(e)) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                report.fail(check_name, format!("wait error: {e}"));
            }
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                report.fail(
                    check_name,
                    format!(
                        "plugin did not exit within {} s (killed)",
                        STOP_TIMEOUT.as_secs()
                    ),
                );
            }
        }
    }

    async fn run_ping_check(
        addrs: &[IpCidr],
        target_ip: IpAddr,
        icmp_out_tx: &mpsc::Sender<Vec<u8>>,
        icmp_in_rx: &mut mpsc::Receiver<EchoReply>,
        timeout: Duration,
        report: &mut CheckReport,
    ) {
        let local_ip = addrs.iter().map(|c| c.addr()).find(|a| {
            matches!(
                (a, target_ip),
                (IpAddr::V4(_), IpAddr::V4(_)) | (IpAddr::V6(_), IpAddr::V6(_))
            )
        });
        let Some(src_ip) = local_ip else {
            report.fail(
                "packet.icmp_ping",
                format!("no assigned VPN address matches family of {target_ip}"),
            );
            return;
        };

        let ping_id = (std::process::id() & 0xffff) as u16;
        let per_ping_timeout = (timeout / PING_COUNT as u32)
            .max(Duration::from_secs(1))
            .min(Duration::from_secs(5));
        let mut received = 0u16;
        let mut rtts_ms = Vec::new();

        for seq in 1..=PING_COUNT {
            let pkt = match build_echo_request(src_ip, target_ip, ping_id, seq) {
                Ok(p) => p,
                Err(e) => {
                    report.fail("packet.icmp_ping", e);
                    return;
                }
            };
            let sent_at = Instant::now();
            if icmp_out_tx.send(pkt).await.is_err() {
                report.fail("packet.icmp_ping", "packet channel closed while sending ICMP echo");
                return;
            }

            let deadline = tokio::time::Instant::now() + per_ping_timeout;
            loop {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break;
                }
                match tokio::time::timeout(deadline - now, icmp_in_rx.recv()).await {
                    Ok(Some(reply))
                        if reply.src == target_ip
                            && reply.dst == src_ip
                            && reply.id == ping_id
                            && reply.seq == seq =>
                    {
                        received += 1;
                        rtts_ms.push(sent_at.elapsed().as_secs_f64() * 1000.0);
                        break;
                    }
                    Ok(Some(_)) => continue,
                    _ => break,
                }
            }
        }

        if received == PING_COUNT {
            let avg = rtts_ms.iter().sum::<f64>() / (rtts_ms.len() as f64);
            report.pass(
                "packet.icmp_ping",
                format!("{received}/{PING_COUNT} replies from {target_ip} (avg {avg:.1} ms)"),
            );
        } else {
            report.fail(
                "packet.icmp_ping",
                format!("only {received}/{PING_COUNT} ICMP echo replies received from {target_ip}"),
            );
        }
    }

    async fn run_tcp_check(
        stack: &NetStack,
        addrs: &[IpCidr],
        target: &str,
        timeout: Duration,
        report: &mut CheckReport,
    ) {
        let sock_addr: SocketAddr = match target.parse::<SocketAddr>() {
            Ok(sa) => sa,
            Err(_) => match tokio::net::lookup_host(target).await {
                Ok(mut iter) => {
                    let has_v4 = addrs.iter().any(|c| c.addr().is_ipv4());
                    let has_v6 = addrs.iter().any(|c| c.addr().is_ipv6());
                    match iter.find(|sa| match sa.ip() {
                        IpAddr::V4(_) => has_v4,
                        IpAddr::V6(_) => has_v6,
                    }) {
                        Some(sa) => sa,
                        None => {
                            report.fail(
                                "packet.tcp_connect",
                                format!("could not resolve `{target}` to an address family assigned to VPN"),
                            );
                            return;
                        }
                    }
                }
                Err(e) => {
                    report.fail(
                        "packet.tcp_connect",
                        format!("failed to parse or resolve `{target}`: {e}"),
                    );
                    return;
                }
            },
        };

        let start = Instant::now();
        let mut stream = match stack
            .connect_tcp(
                sock_addr,
                TcpOptions {
                    connect_timeout: timeout,
                    ..TcpOptions::default()
                },
            )
            .await
        {
            Ok(s) => s,
            Err(e) => {
                report.fail(
                    "packet.tcp_connect",
                    format!("TCP connect to {sock_addr} failed: {e}"),
                );
                return;
            }
        };
        let connect_ms = start.elapsed().as_secs_f64() * 1000.0;

        let mut first_byte = [0u8; 1];
        let banner_note = match tokio::time::timeout(
            Duration::from_millis(500),
            stream.read(&mut first_byte),
        )
        .await
        {
            Ok(Ok(1)) => {
                let b = first_byte[0];
                if b.is_ascii_graphic() {
                    format!("first byte 0x{b:02x} ('{}')", b as char)
                } else {
                    format!("first byte 0x{b:02x}")
                }
            }
            Ok(Ok(_)) => "peer closed immediately (EOF)".to_string(),
            Ok(Err(e)) => format!("read error after connect: {e}"),
            Err(_) => "no banner byte within 500 ms".to_string(),
        };

        report.pass(
            "packet.tcp_connect",
            format!("connected to {sock_addr} in {connect_ms:.1} ms ({banner_note})"),
        );
    }

    fn check_message_for_leaks(
        msg: &PluginToHost,
        secrets: &BTreeMap<String, String>,
        leaked_key: &mut Option<String>,
    ) {
        if leaked_key.is_some() || secrets.is_empty() {
            return;
        }
        match msg {
            PluginToHost::Log(log) => {
                *leaked_key = find_leaked_secret_key(&log.message, secrets);
            }
            PluginToHost::State(state) => {
                if let Some(err) = &state.error {
                    *leaked_key = find_leaked_secret_key(&err.message, secrets);
                }
            }
            _ => {}
        }
    }
}
