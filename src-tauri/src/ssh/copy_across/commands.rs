use super::*;

pub(super) fn shell_command<'a>(args: impl IntoIterator<Item = &'a str>) -> String {
    args.into_iter().map(quote).collect::<Vec<_>>().join(" ")
}

pub(super) fn ssh_options(user_known_hosts: &str) -> Vec<String> {
    // `-F /dev/null`: none of A's ssh config (~/.ssh/config, /etc/ssh/ssh_config)
    // applies, so nothing there (a KnownHostsCommand, a Host alias, a
    // ProxyCommand) can widen the pinned check or send the data elsewhere.
    // Every OpenSSH version accepts it.
    let config = ["-F".to_string(), "/dev/null".to_string()];
    config
        .into_iter()
        .chain(
            [
                "BatchMode=yes".into(),
                "ConnectTimeout=5".into(),
                format!("UserKnownHostsFile={user_known_hosts}"),
                "GlobalKnownHostsFile=/dev/null".into(),
                "StrictHostKeyChecking=yes".into(),
                format!("HostKeyAlias={HOST_KEY_ALIAS}"),
                // No KnownHostsCommand=none: it needs OpenSSH 8.5+, and older ssh
                // (RHEL/CentOS 7–8) refuses the unknown option, so every probe would
                // fail and the direct route would never be used. The pinned files
                // above already decide the check.
                "VerifyHostKeyDNS=no".into(),
                "ControlPath=none".into(),
            ]
            .into_iter()
            .flat_map(|option| ["-o".into(), option]),
        )
        .collect()
}

pub(super) fn probe_command(tunnel: &Tunnel, known_hosts: &str) -> String {
    let port = tunnel.port.to_string();
    let login = format!("{}@{}", tunnel.username, tunnel.host);
    let options = ssh_options(known_hosts);
    shell_command(
        ["ssh"]
            .into_iter()
            .chain(options.iter().map(String::as_str))
            .chain(["-p", &port, "--", &login, "true"]),
    )
}

pub(super) fn key_hint_command(tunnel: &Tunnel, has_key: bool) -> Option<String> {
    if [&tunnel.username, &tunnel.host]
        .into_iter()
        .any(|value| value.chars().any(|c| c.is_control() || c.is_whitespace()))
    {
        return None;
    }
    let prefix = if has_key {
        ""
    } else {
        "ssh-keygen -t ed25519 && "
    };
    let hint = format!(
        "{prefix}ssh-copy-id -p {} {}@{}",
        tunnel.port,
        quote(&tunnel.username),
        quote(&tunnel.host)
    );
    assert!(!hint.chars().any(char::is_control));
    Some(hint)
}

fn remote_dir(tunnel: &Tunnel, dir: &str) -> String {
    let host = &tunnel.host;
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.clone()
    };
    format!("{}@{host}:{}", tunnel.username, join(dir, ""))
}

fn local_source(source: &str) -> String {
    if source.starts_with('/') {
        source.to_string()
    } else {
        format!("./{source}")
    }
}

pub(super) fn completion_marker() -> String {
    format!("protunel-copy-done-{}", Uuid::new_v4().simple())
}

pub(super) fn rsync_command(
    tunnel: &Tunnel,
    source: &str,
    dir: &str,
    overwrite: bool,
    marker: &str,
    known_hosts: &str,
) -> String {
    let options = ssh_options(known_hosts);
    let port = tunnel.port.to_string();
    let transport = shell_command(
        ["ssh"]
            .into_iter()
            .chain(options.iter().map(String::as_str))
            .chain(["-p", &port]),
    );
    let source = local_source(source);
    let dest = remote_dir(tunnel, dir);
    let mut args = vec![
        "sh",
        "-c",
        WATCH_COPY,
        "protunel-copy",
        marker,
        "env",
        "LC_ALL=C",
        "rsync",
        "-a",
        // Links are not copied, as by the relay.
        "--no-links",
    ];
    // One line per file copied, so a partial run knows what is in place.
    // %b (bytes sent) makes rsync log a file once it is through, not as it
    // starts.
    let out_format = format!("--out-format={RSYNC_FILE}%b:%n");
    args.push(&out_format);
    args.push(if overwrite {
        "--ignore-times"
    } else {
        "--ignore-existing"
    });
    // Secluded args carry the destination path over the rsync protocol.
    args.extend([
        "--info=progress2",
        "-s",
        "-e",
        &transport,
        "--",
        &source,
        &dest,
    ]);
    shell_command(args)
}

pub(super) fn scp_command(
    tunnel: &Tunnel,
    source: &str,
    dir: &str,
    marker: &str,
    known_hosts: &str,
) -> String {
    let source = local_source(source);
    let dest = remote_dir(tunnel, dir);
    let port = tunnel.port.to_string();
    let options = ssh_options(known_hosts);
    let mut args = vec!["sh", "-c", WATCH_COPY, "protunel-copy", marker, "scp", "-p"];
    // Older scp defaults to a remote shell. Require SFTP mode for paths
    // that cannot be passed verbatim to that shell.
    if !dir
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
    {
        args.push("-s");
    }
    args.extend(options.iter().map(String::as_str));
    args.extend(["-P", &port, "--", &source, &dest]);
    shell_command(args)
}
