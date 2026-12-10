#[cfg(unix)]
mod unix_integration {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::Duration;

    use protunel_plugin_test::checks::CheckStatus;
    use protunel_plugin_test::runner::{run_conformance, run_parse_only, ParseOptions, RunOptions};

    struct TestFixture {
        root: PathBuf,
        plugin_dir: PathBuf,
        profile: PathBuf,
        secrets_file: PathBuf,
    }

    impl TestFixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "protunel-plugin-test-it-{name}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            let plugin_dir = root.join("plugin");
            let bin_dir = plugin_dir.join("bin");
            fs::create_dir_all(&bin_dir).expect("create bin dir");

            let fake_bin_src = env!("CARGO_BIN_EXE_fake-plugin");
            let fake_bin_dst = bin_dir.join("fake-plugin");
            fs::copy(fake_bin_src, &fake_bin_dst).expect("copy fake-plugin binary");
            fs::set_permissions(&fake_bin_dst, fs::Permissions::from_mode(0o755))
                .expect("chmod fake-plugin");

            let manifest = r#"{
              "manifestVersion": 1,
              "id": "fake-plugin",
              "name": "Fake Plugin",
              "version": "0.1.0",
              "description": "Fake protocol v1 plugin for integration testing",
              "author": "protunel tests",
              "license": "MIT",
              "protocol": { "min": 1, "max": 1 },
              "executables": {
                "linux-x86_64": "bin/fake-plugin",
                "linux-aarch64": "bin/fake-plugin"
              },
              "features": ["ipv6", "session-token", "parse"],
              "import": {
                "extensions": [".fake"],
                "label": "Fake VPN profile"
              }
            }"#;
            fs::write(plugin_dir.join("plugin.json"), manifest).expect("write plugin.json");

            let profile = root.join("sample.fake");
            fs::write(&profile, "remote 198.51.100.1\n").expect("write profile");

            let secrets_file = root.join("secrets.json");
            fs::write(
                &secrets_file,
                r#"{"password":"canary-fake-secret-value-12345"}"#,
            )
            .expect("write secrets");

            Self {
                root,
                plugin_dir,
                profile,
                secrets_file,
            }
        }
    }

    impl Drop for TestFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[tokio::test]
    async fn fake_plugin_passes_full_conformance_flow() {
        let fx = TestFixture::new("full");

        let report = run_conformance(&RunOptions {
            plugin_dir: fx.plugin_dir.clone(),
            profile: Some(fx.profile.clone()),
            config_file: None,
            offline: false,
            secrets_file: Some(fx.secrets_file.clone()),
            tcp_target: None,
            ping_target: None,
            timeout: Duration::from_secs(10),
        })
        .await
        .expect("run_conformance failed");

        let table = report.format_table();
        assert!(!report.has_failures(), "unexpected failures:\n{table}");

        for required_pass in [
            "manifest.valid",
            "manifest.executable",
            "parse.valid_profile",
            "parse.output_shape",
            "handshake.v1",
            "handshake.unsupported_protocol",
            "control.stream_hygiene",
            "control.secret_redaction",
            "lifecycle.readiness_order",
            "packet.framing",
            "teardown.stop_message",
            "teardown.stdin_eof",
        ] {
            let check = report
                .find(required_pass)
                .unwrap_or_else(|| panic!("missing check `{required_pass}` in:\n{table}"));
            assert_eq!(
                check.status,
                CheckStatus::Pass,
                "check `{required_pass}` did not pass:\n{table}"
            );
        }

        assert_eq!(
            report.find("packet.icmp_ping").unwrap().status,
            CheckStatus::Skip
        );
        assert_eq!(
            report.find("packet.tcp_connect").unwrap().status,
            CheckStatus::Skip
        );
        assert_eq!(
            report.find("packet.throughput").unwrap().status,
            CheckStatus::Skip
        );
        assert!(
            !table.contains("canary-fake-secret-value-12345"),
            "secret value leaked into report table"
        );
    }

    #[tokio::test]
    async fn fake_plugin_passes_parse_only_subcommand() {
        let fx = TestFixture::new("parse");

        let report = run_parse_only(&ParseOptions {
            plugin_dir: fx.plugin_dir.clone(),
            profile: fx.profile.clone(),
        })
        .await
        .expect("run_parse_only failed");

        let table = report.format_table();
        assert!(!report.has_failures(), "unexpected failures:\n{table}");
        assert_eq!(
            report.find("manifest.valid").unwrap().status,
            CheckStatus::Pass
        );
        assert_eq!(
            report.find("parse.valid_profile").unwrap().status,
            CheckStatus::Pass
        );
        assert_eq!(
            report.find("parse.output_shape").unwrap().status,
            CheckStatus::Pass
        );
    }
}
