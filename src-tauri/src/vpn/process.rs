//! Spawning a plugin executable per protocol section 2: scrubbed environment,
//! private working folder, JSON lines on stdin/stdout, and the packet channel
//! as fd 3 (a `SOCK_STREAM` socketpair) on Unix, or an overlapped named pipe
//! handed over as `--packet-handle <n>` on Windows (spec 2.4).

use std::path::{Path, PathBuf};

use tokio::process::{Child, ChildStdin, ChildStdout};

#[cfg(unix)]
pub type PacketStream = tokio::net::UnixStream;
#[cfg(windows)]
pub type PacketStream = tokio::net::windows::named_pipe::NamedPipeServer;

/// A started plugin with its three channels taken out of the `Child`.
pub struct Spawned {
    pub child: Child,
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    pub packets: PacketStream,
    /// Kills the plugin when protunel goes away, even on a crash.
    #[cfg(windows)]
    pub job: win::Job,
    /// Removed when this is dropped; the plugin may keep scratch files there.
    pub cwd: TempDir,
}

/// Environment a plugin may see (spec 2.2). Everything else is dropped:
/// proxies, tokens and the user's shell variables never reach it.
pub(crate) fn scrub(cmd: &mut tokio::process::Command, cwd: &Path) {
    cmd.env_clear();
    #[cfg(unix)]
    cmd.env("PATH", "/usr/bin:/bin");
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let mut system32 = PathBuf::from(&root);
            system32.push("System32");
            cmd.env("PATH", system32);
            cmd.env("WINDIR", &root);
            cmd.env("SystemRoot", root);
        }
        // Scratch files stay in the plugin's own folder.
        cmd.env("TEMP", cwd);
        cmd.env("TMP", cwd);
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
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
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn new() -> std::io::Result<Self> {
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
pub async fn spawn(executable: &Path) -> std::io::Result<Spawned> {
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

#[cfg(windows)]
pub async fn spawn(executable: &Path) -> std::io::Result<Spawned> {
    use std::process::Stdio;

    let cwd = TempDir::new()?;
    let name = format!(r"\\.\pipe\protunel-pkt-{}", uuid::Uuid::new_v4().simple());
    let server = win::create_server(&name)?;
    let client = win::open_client(&name)?;
    let job = win::Job::new()?;

    let mut cmd = tokio::process::Command::new(executable);
    scrub(&mut cmd, &cwd.0);
    cmd.arg("--packet-handle")
        .arg((client.0 as usize).to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // std passes every inheritable handle to the child (no handle list), so
    // the client end is inheritable only for this spawn, under a lock that
    // keeps two plugin spawns from taking each other's pipe. Other code in
    // protunel that starts processes never runs while it is held.
    let spawned = {
        let _guard = win::SPAWN_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        client.set_inheritable(true)?;
        let spawned = cmd.spawn();
        let _ = client.set_inheritable(false);
        spawned
    };
    // Ours closes here: the plugin holds its own copy.
    drop(client);
    let mut child = spawned?;
    if let Some(handle) = child.raw_handle() {
        job.assign(handle)?;
    }
    server.connect().await?;
    let stdin = child.stdin.take().ok_or_else(|| std::io::Error::other("no stdin"))?;
    let stdout = child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout"))?;
    Ok(Spawned {
        child,
        stdin,
        stdout,
        packets: server,
        job,
        cwd,
    })
}

#[cfg(windows)]
pub mod win {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt;

    use tokio::net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions};
    use windows_sys::Win32::Foundation::{
        CloseHandle, LocalFree, SetHandleInformation, GENERIC_READ, GENERIC_WRITE, HANDLE,
        HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub static SPAWN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    /// The server end: one instance, local clients only, and a DACL that lets
    /// in only its owner (this user) and SYSTEM.
    pub fn create_server(name: &str) -> io::Result<NamedPipeServer> {
        let sddl = wide("D:P(A;;GA;;;OW)(A;;GA;;;SY)");
        let mut descriptor: *mut c_void = std::ptr::null_mut();
        // SAFETY: valid NUL-terminated SDDL; the descriptor is freed below.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // SAFETY: attrs and the descriptor it points to outlive the call.
        let server = unsafe {
            ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .pipe_mode(PipeMode::Byte)
                .max_instances(1)
                .create_with_security_attributes_raw(name, &mut attrs as *mut _ as *mut c_void)
        };
        // SAFETY: allocated by ConvertStringSecurityDescriptor...W above.
        unsafe { LocalFree(descriptor) };
        server
    }

    /// The plugin's end, overlapped as the spec requires, not inheritable
    /// until the spawn.
    pub struct ClientHandle(pub HANDLE);

    // SAFETY: a pipe handle may be used and closed from any thread.
    unsafe impl Send for ClientHandle {}

    impl ClientHandle {
        pub fn set_inheritable(&self, on: bool) -> io::Result<()> {
            let flags = if on { HANDLE_FLAG_INHERIT } else { 0 };
            // SAFETY: self.0 is an open handle we own.
            if unsafe { SetHandleInformation(self.0, HANDLE_FLAG_INHERIT, flags) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for ClientHandle {
        fn drop(&mut self) {
            // SAFETY: owned handle, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn open_client(name: &str) -> io::Result<ClientHandle> {
        let path = wide(name);
        // SAFETY: valid path; no security attributes or template.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(ClientHandle(handle))
    }

    /// A job that kills every process in it once its last handle closes.
    pub struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new() -> io::Result<Self> {
            // SAFETY: anonymous job, default security.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Self(handle);
            // SAFETY: zeroed is a valid value for this plain C struct.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: info is the struct this information class expects.
            if unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub fn assign(&self, process: std::os::windows::io::RawHandle) -> io::Result<()> {
            // SAFETY: both handles are open.
            if unsafe { AssignProcessToJobObject(self.0, process as HANDLE) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: owned handle, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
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
        let Spawned { mut child, stdin, stdout, packets, cwd: _cwd } = spawn(Path::new(&path)).await.unwrap();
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
