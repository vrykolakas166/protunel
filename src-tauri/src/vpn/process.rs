//! Spawning a plugin executable per protocol section 2: scrubbed environment,
//! private working folder, JSON lines on stdin/stdout, and the packet channel
//! as fd 3 (a `SOCK_STREAM` socketpair) on Unix.

use std::path::{Path, PathBuf};

use tokio::process::{Child, ChildStdin, ChildStdout};

/// A started plugin with its three channels taken out of the `Child`.
pub struct Spawned {
    pub child: Child,
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    #[cfg(unix)]
    pub packets: tokio::net::UnixStream,
    /// Removed when this is dropped; the plugin may keep scratch files there.
    pub cwd: TempDir,
}

/// Environment a plugin may see (spec 2.2). Everything else is dropped:
/// proxies, tokens and the user's shell variables never reach it.
fn scrub(cmd: &mut tokio::process::Command, cwd: &Path) {
    cmd.env_clear();
    #[cfg(unix)]
    cmd.env("PATH", "/usr/bin:/bin");
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    cmd.env("LANG", "C.UTF-8");
    for var in ["TZ", "SSL_CERT_FILE", "SSL_CERT_DIR"] {
        if let Some(value) = std::env::var_os(var) {
            cmd.env(var, value);
        }
    }
    cmd.current_dir(cwd);
}

pub struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("protunel-plugin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `<parser> --parse <file>` and returns its stdout. The parser reads the
/// file itself; protunel never interprets the profile.
pub async fn run_parser(parser: &Path, profile: &Path) -> Result<Vec<u8>, String> {
    let cwd = TempDir::new().map_err(|e| e.to_string())?;
    let mut cmd = tokio::process::Command::new(parser);
    scrub(&mut cmd, &cwd.0);
    cmd.arg("--parse")
        .arg(profile)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| "the plugin took too long to read the profile".to_string())?
        .map_err(|e| format!("cannot run the plugin's parser: {e}"))?;
    Ok(output.stdout)
}

#[cfg(unix)]
pub fn spawn(executable: &Path) -> std::io::Result<Spawned> {
    use std::os::fd::{FromRawFd, RawFd};
    use std::process::Stdio;

    let cwd = TempDir::new()?;
    let mut fds = [-1 as libc::c_int; 2];
    // SAFETY: socketpair writes two descriptors into the array it is given.
    if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let (parent_fd, child_fd): (RawFd, RawFd) = (fds[0], fds[1]);
    // SAFETY: parent_fd was just created and is owned by nothing else.
    let parent = unsafe { std::os::unix::net::UnixStream::from_raw_fd(parent_fd) };
    parent.set_nonblocking(true)?;
    let packets = tokio::net::UnixStream::from_std(parent)?;

    let mut cmd = tokio::process::Command::new(executable);
    scrub(&mut cmd, &cwd.0);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // SAFETY: the closure only calls async-signal-safe functions (dup2, fcntl,
    // close, umask, prctl) between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            libc::umask(0o077);
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // dup2 clears FD_CLOEXEC on the copy; when the socket already is fd
            // 3, clear it by hand.
            if child_fd == 3 {
                let flags = libc::fcntl(3, libc::F_GETFD);
                if flags < 0 || libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            } else if libc::dup2(child_fd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let spawned = cmd.spawn();
    // SAFETY: the child holds its own copy now; ours must go so the plugin
    // sees EOF when protunel's end closes.
    unsafe {
        libc::close(child_fd);
    }
    let mut child = spawned?;
    let stdin = child.stdin.take().ok_or_else(|| std::io::Error::other("no stdin"))?;
    let stdout = child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout"))?;
    Ok(Spawned {
        child,
        stdin,
        stdout,
        packets,
        cwd,
    })
}

#[cfg(not(unix))]
pub fn spawn(_executable: &Path) -> std::io::Result<Spawned> {
    Err(std::io::Error::other(
        "VPN plugins are not supported on this platform yet",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use protunel_plugin::{
        host_handshake_async, AsyncControlReader, AsyncControlWriter, HostToPlugin, Phase,
        PluginToHost, ProtocolRange, StartMessage,
    };
    use tokio::io::BufReader;

    /// Runs the conformance crate's fake plugin through `spawn`: handshake,
    /// start, network + connected, stop, clean exit. Point `FAKE_PLUGIN` at
    /// `crates/protunel-plugin-test/target/release/fake-plugin`.
    #[tokio::test]
    #[ignore]
    async fn fake_plugin_session() {
        let path = std::env::var("FAKE_PLUGIN").expect("FAKE_PLUGIN");
        let Spawned { mut child, stdin, stdout, packets, cwd: _cwd } = spawn(Path::new(&path)).unwrap();
        let mut reader = AsyncControlReader::new(BufReader::new(stdout));
        let mut writer = AsyncControlWriter::new(stdin);
        host_handshake_async(reader.inner_mut(), writer.inner_mut(), ProtocolRange::v1(), &[], None)
            .await
            .unwrap();
        writer
            .write_message(&HostToPlugin::Start(StartMessage {
                config: Default::default(),
                secrets: Default::default(),
                session_token: None,
            }))
            .await
            .unwrap();
        let (mut network, mut connected) = (false, false);
        while !connected {
            match reader.read_message::<PluginToHost>().await.unwrap().expect("plugin closed") {
                PluginToHost::Network(_) => network = true,
                PluginToHost::State(s) if s.phase == Phase::Connected => connected = true,
                _ => {}
            }
        }
        assert!(network);
        writer.write_message(&HostToPlugin::Stop).await.unwrap();
        drop(writer);
        drop(packets);
        let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(status.success(), "{status}");
    }
}
