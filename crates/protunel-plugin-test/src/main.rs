use std::net::IpAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};

use protunel_plugin_test::runner::{run_conformance, run_parse_only, ParseOptions, RunOptions};

#[derive(Debug, Parser)]
#[command(
    name = "protunel-plugin-test",
    about = "Conformance test CLI for protunel VPN plugins (protocol v1)"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run full plugin conformance checks (manifest, --parse, handshake, session, netstack, teardown).
    Run {
        /// Path to the plugin directory containing plugin.json.
        #[arg(long)]
        plugin_dir: PathBuf,
        /// Path to a profile file to parse and pass to start.
        #[arg(long)]
        profile: Option<PathBuf>,
        /// JSON file containing {"config":{...},"secrets":{...}} for form plugins.
        #[arg(long, conflicts_with = "profile")]
        config: Option<PathBuf>,
        /// Run handshake, invalid-config, stop and stdin-EOF checks without a server.
        #[arg(long)]
        offline: bool,
        /// Optional JSON file mapping secret key names to string values.
        #[arg(long)]
        secrets: Option<PathBuf>,
        /// Optional HOST:PORT to connect to over TCP through protunel-netstack.
        #[arg(long)]
        tcp: Option<String>,
        /// Optional IP address to send 4 ICMP echo requests to through the tunnel.
        #[arg(long)]
        ping: Option<IpAddr>,
        /// Timeout in seconds for connect and network probes.
        #[arg(long, default_value_t = 60)]
        timeout: u64,
    },
    /// Run only the manifest and offline `--parse` checks.
    Parse {
        /// Path to the plugin directory containing plugin.json.
        #[arg(long)]
        plugin_dir: PathBuf,
        /// Path to a profile file to pass to `--parse`.
        #[arg(long)]
        profile: PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    #[cfg(not(unix))]
    {
        let _ = cli;
        eprintln!("unsupported platform");
        return ExitCode::FAILURE;
    }

    #[cfg(unix)]
    {
        let result = match cli.command {
            Commands::Run {
                plugin_dir,
                profile,
                config,
                offline,
                secrets,
                tcp,
                ping,
                timeout,
            } => {
                run_conformance(&RunOptions {
                    plugin_dir,
                    profile,
                    config_file: config,
                    offline,
                    secrets_file: secrets,
                    tcp_target: tcp,
                    ping_target: ping,
                    timeout: Duration::from_secs(timeout.max(1)),
                })
                .await
            }
            Commands::Parse {
                plugin_dir,
                profile,
            } => {
                run_parse_only(&ParseOptions {
                    plugin_dir,
                    profile,
                })
                .await
            }
        };

        match result {
            Ok(report) => {
                print!("{}", report.format_table());
                if report.has_failures() {
                    ExitCode::FAILURE
                } else {
                    ExitCode::SUCCESS
                }
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        }
    }
}
