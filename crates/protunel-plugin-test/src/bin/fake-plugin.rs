//! Minimal fake protunel VPN plugin used by integration tests.
//!
//! Speaks Protocol v1 (`--parse`, `hello` negotiation, `start`, `connecting`,
//! `network` with a fake address, `connected`, `stop`, and `stdin` EOF exit)
//! and silently drains fd 3 without echoing packets.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, BufReader, Read};
use std::process::ExitCode;

use protunel_plugin::{
    plugin_handshake, ControlReader, ControlWriter, HandshakeError, HostToPlugin, JsonObject,
    NetworkMessage, ParseErrorCode, ParseErrorDetail, ParseFailure, ParseResult, ParseSuccess,
    Phase, PluginHandshakeConfig, PluginToHost, StateMessage,
};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() == 3 && args[1] == "--parse" {
        return run_parse(&args[2]);
    }
    if args.len() != 1 {
        eprintln!("usage: fake-plugin [--parse <file>]");
        return ExitCode::from(2);
    }

    run_session()
}

fn run_parse(path: &str) -> ExitCode {
    match fs::read_to_string(path) {
        Ok(_) => {
            let mut config = JsonObject::new();
            config.insert("remote".into(), serde_json::json!("198.51.100.1"));
            let result = ParseResult::Success(ParseSuccess {
                suggested_name: Some("fake-vpn".into()),
                config,
                secrets: BTreeMap::new(),
                secret_fields: Vec::new(),
                suggested_routes: vec!["10.200.0.0/24".into()],
                suggested_excluded_routes: Vec::new(),
                suggested_domains: vec!["fake.internal".into()],
                external_files: Vec::new(),
                warnings: None,
            });
            println!("{}", serde_json::to_string(&result).unwrap());
            ExitCode::SUCCESS
        }
        Err(e) => {
            let result = ParseResult::Failure(ParseFailure {
                error: ParseErrorDetail {
                    code: ParseErrorCode::FileUnreadable,
                    message: format!("failed to read profile: {e}"),
                    line: None,
                },
            });
            println!("{}", serde_json::to_string(&result).unwrap());
            ExitCode::from(1)
        }
    }
}

fn run_session() -> ExitCode {
    #[cfg(unix)]
    {
        use std::os::unix::io::FromRawFd;
        // Verify fd 3 is inherited and open, then drain packets silently.
        let fd_valid = unsafe { libc::fcntl(3, libc::F_GETFD) >= 0 };
        if !fd_valid {
            eprintln!("fd 3 packet channel is not open");
            return ExitCode::from(1);
        }
        std::thread::spawn(|| {
            let mut pkt_file = unsafe { fs::File::from_raw_fd(3) };
            let mut buf = [0u8; 4096];
            loop {
                match pkt_file.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = ControlReader::new(BufReader::new(stdin.lock()));
    let mut writer = ControlWriter::new(stdout.lock());

    let cfg = PluginHandshakeConfig::new(
        "fake-plugin",
        "0.1.0",
        vec![
            "ipv6".to_string(),
            "session-token".to_string(),
            "parse".to_string(),
        ],
    );

    match plugin_handshake(reader.inner_mut(), writer.inner_mut(), &cfg) {
        Ok(_negotiated) => {}
        Err(HandshakeError::NoCommonVersion { .. }) => {
            return ExitCode::from(1);
        }
        Err(e) => {
            eprintln!("handshake failed: {e}");
            return ExitCode::from(1);
        }
    }

    // Wait for `start` (or immediate stop/EOF).
    match reader.read_message::<HostToPlugin>() {
        Ok(Some(HostToPlugin::Start(_))) => {}
        Ok(Some(HostToPlugin::Stop)) | Ok(None) => return ExitCode::SUCCESS,
        Ok(Some(_)) | Err(_) => return ExitCode::from(1),
    }

    let connecting = PluginToHost::State(StateMessage {
        phase: Phase::Connecting,
        error: None,
    });
    if writer.write_message(&connecting).is_err() {
        return ExitCode::from(1);
    }

    let network = PluginToHost::Network(NetworkMessage {
        addresses: vec!["10.200.0.2/24".into()],
        routes: vec!["10.200.0.0/24".into()],
        excluded_routes: Vec::new(),
        dns_servers: Vec::new(),
        dns_domains: vec!["fake.internal".into()],
        mtu: 1420,
    });
    if writer.write_message(&network).is_err() {
        return ExitCode::from(1);
    }

    let connected = PluginToHost::State(StateMessage {
        phase: Phase::Connected,
        error: None,
    });
    if writer.write_message(&connected).is_err() {
        return ExitCode::from(1);
    }

    // Keep reading stdin until `stop` or EOF.
    loop {
        match reader.read_message::<HostToPlugin>() {
            Ok(Some(HostToPlugin::Stop)) | Ok(None) => {
                let _ = writer.write_message(&PluginToHost::State(StateMessage {
                    phase: Phase::Disconnected,
                    error: None,
                }));
                return ExitCode::SUCCESS;
            }
            Ok(Some(_)) => {}
            Err(_) => return ExitCode::from(1),
        }
    }
}
