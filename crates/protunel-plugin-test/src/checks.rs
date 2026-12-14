//! Conformance check model, Section 5.2 lifecycle validation, Section 8.2 parse
//! output validation, and report table formatting.

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use protunel_netstack::IpCidr;
use protunel_plugin::{
    NetworkMessage, ParseSuccess, Phase, PluginToHost, MAX_MTU, MIN_MTU,
};

/// Outcome of a single named conformance check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Fail,
    Skip,
}

impl CheckStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Skip => "SKIP",
        }
    }
}

impl fmt::Display for CheckStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One row in the conformance report table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckResult {
    pub name: String,
    pub status: CheckStatus,
    pub reason: String,
}

impl CheckResult {
    pub fn pass(name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: CheckStatus::Pass,
            reason: reason.into(),
        }
    }

    pub fn fail(name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: CheckStatus::Fail,
            reason: reason.into(),
        }
    }

    pub fn skip(name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: CheckStatus::Skip,
            reason: reason.into(),
        }
    }
}

/// Ordered collection of conformance check results.
#[derive(Debug, Default, Clone)]
pub struct CheckReport {
    pub checks: Vec<CheckResult>,
}

impl CheckReport {
    pub fn new() -> Self {
        Self { checks: Vec::new() }
    }

    pub fn push(&mut self, check: CheckResult) {
        self.checks.push(check);
    }

    pub fn pass(&mut self, name: impl Into<String>, reason: impl Into<String>) {
        self.push(CheckResult::pass(name, reason));
    }

    pub fn fail(&mut self, name: impl Into<String>, reason: impl Into<String>) {
        self.push(CheckResult::fail(name, reason));
    }

    pub fn skip(&mut self, name: impl Into<String>, reason: impl Into<String>) {
        self.push(CheckResult::skip(name, reason));
    }

    pub fn has_failures(&self) -> bool {
        self.checks.iter().any(|c| c.status == CheckStatus::Fail)
    }

    pub fn find(&self, name: &str) -> Option<&CheckResult> {
        self.checks.iter().find(|c| c.name == name)
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        let mut pass = 0;
        let mut fail = 0;
        let mut skip = 0;
        for c in &self.checks {
            match c.status {
                CheckStatus::Pass => pass += 1,
                CheckStatus::Fail => fail += 1,
                CheckStatus::Skip => skip += 1,
            }
        }
        (pass, fail, skip)
    }

    /// Formats the report as an aligned plain-text table.
    pub fn format_table(&self) -> String {
        let name_width = self
            .checks
            .iter()
            .map(|c| c.name.len())
            .max()
            .unwrap_or(5)
            .max(5);

        let mut out = String::new();
        out.push_str(&format!(
            "{:<name_width$}  {:<6}  {}\n",
            "CHECK", "STATUS", "REASON"
        ));
        out.push_str(&format!(
            "{:-<name_width$}  {:-<6}  {:-<40}\n",
            "", "", ""
        ));
        for c in &self.checks {
            out.push_str(&format!(
                "{:<name_width$}  {:<6}  {}\n",
                c.name,
                c.status.as_str(),
                c.reason
            ));
        }
        let (pass, fail, skip) = self.counts();
        out.push_str(&format!(
            "\nSummary: {pass} passed, {fail} failed, {skip} skipped\n"
        ));
        out
    }
}

/// Validates a `network` message against Sections 4.4.6 and 12.5.
pub fn validate_network_message(net: &NetworkMessage) -> Result<Vec<IpCidr>, String> {
    if net.addresses.is_empty() {
        return Err("network.addresses must not be empty".to_string());
    }
    let mut parsed_addrs = Vec::with_capacity(net.addresses.len());
    let mut has_ipv6 = false;
    for raw in &net.addresses {
        let cidr = IpCidr::from_str(raw)
            .map_err(|e| format!("invalid CIDR `{raw}` in network.addresses: {e}"))?;
        if cidr.addr().is_ipv6() {
            has_ipv6 = true;
        }
        parsed_addrs.push(cidr);
    }

    if net.mtu < MIN_MTU || net.mtu > MAX_MTU {
        return Err(format!(
            "network.mtu {} outside allowed range {MIN_MTU}..={MAX_MTU}",
            net.mtu
        ));
    }
    if has_ipv6 && net.mtu < 1280 {
        return Err(format!(
            "network.mtu {} must be >= 1280 when IPv6 addresses are present",
            net.mtu
        ));
    }

    for route in &net.routes {
        validate_route_cidr(route)
            .map_err(|e| format!("invalid CIDR `{route}` in network.routes: {e}"))?;
    }
    for route in &net.excluded_routes {
        validate_route_cidr(route)
            .map_err(|e| format!("invalid CIDR `{route}` in network.excludedRoutes: {e}"))?;
    }
    for dns in &net.dns_servers {
        dns.parse::<IpAddr>()
            .map_err(|e| format!("invalid IP `{dns}` in network.dnsServers: {e}"))?;
    }
    for domain in &net.dns_domains {
        validate_dns_domain(domain)
            .map_err(|e| format!("invalid domain `{domain}` in network.dnsDomains: {e}"))?;
    }

    Ok(parsed_addrs)
}

/// Validates a `--parse` `ok: true` payload against Section 8.2.
pub fn validate_parse_success(parsed: &ParseSuccess) -> Result<(), String> {
    if let Some(name) = &parsed.suggested_name {
        if name.is_empty() || name.len() > 120 {
            return Err("suggestedName must be 1..=120 chars when present".to_string());
        }
    }

    for field in &parsed.secret_fields {
        if field.name.is_empty() || field.name.len() > 64 {
            return Err(format!("invalid secretField name `{}`", field.name));
        }
        if field.label.is_empty() || field.label.len() > 120 {
            return Err(format!("invalid secretField label for `{}`", field.name));
        }
        let in_secrets = parsed.secrets.contains_key(&field.name);
        if field.present && !in_secrets {
            return Err(format!(
                "secretField `{}` has present=true but key is missing from secrets map",
                field.name
            ));
        }
    }

    for route in &parsed.suggested_routes {
        validate_route_cidr(route)
            .map_err(|e| format!("invalid CIDR `{route}` in suggestedRoutes: {e}"))?;
    }
    for route in &parsed.suggested_excluded_routes {
        validate_route_cidr(route)
            .map_err(|e| format!("invalid CIDR `{route}` in suggestedExcludedRoutes: {e}"))?;
    }
    for domain in &parsed.suggested_domains {
        validate_dns_domain(domain)
            .map_err(|e| format!("invalid domain `{domain}` in suggestedDomains: {e}"))?;
    }
    for ext in &parsed.external_files {
        if ext.directive.is_empty() || ext.path.is_empty() || ext.field.is_empty() {
            return Err("externalFiles entry has empty directive, path, or field".to_string());
        }
        if matches!(ext.line, Some(0)) {
            return Err("externalFiles entry has line == 0 (expected 1-based)".to_string());
        }
    }

    Ok(())
}

/// Validates a route CIDR (`0.0.0.0/0` and `::/0` are valid route prefixes even though
/// they are unspecified addresses).
pub fn validate_route_cidr(s: &str) -> Result<(), String> {
    let (ip_str, prefix_str) = s
        .split_once('/')
        .ok_or_else(|| "missing '/' separator".to_string())?;
    let ip: IpAddr = ip_str
        .parse()
        .map_err(|e| format!("invalid IP address: {e}"))?;
    let prefix: u8 = prefix_str
        .parse()
        .map_err(|e| format!("invalid prefix length: {e}"))?;
    let max_prefix = match ip {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    if prefix > max_prefix {
        return Err(format!("prefix length {prefix} exceeds {max_prefix}"));
    }
    Ok(())
}

/// Validates a DNS domain entry (no leading `*.` or `.`, no trailing `.`, 1..=253 chars).
pub fn validate_dns_domain(domain: &str) -> Result<(), String> {
    if domain.is_empty() || domain.len() > 253 {
        return Err("domain must be 1..=253 chars".to_string());
    }
    if domain.starts_with('*') || domain.starts_with('.') || domain.ends_with('.') {
        return Err("domain must not have leading `*.`/`.` or trailing `.`".to_string());
    }
    for label in domain.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err("invalid DNS label length".to_string());
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err("DNS label must not start or end with `-`".to_string());
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("DNS label contains invalid characters".to_string());
        }
    }
    Ok(())
}

/// Tracks Section 5.2 state transitions and readiness ordering for a plugin session.
#[derive(Debug, Default)]
pub struct LifecycleTracker {
    pub phase: Option<Phase>,
    pub saw_connecting: bool,
    pub saw_network_in_attempt: bool,
    pub saw_connected: bool,
    pub latest_network: Option<NetworkMessage>,
    pub parsed_addresses: Vec<IpCidr>,
    pub violations: Vec<String>,
}

impl LifecycleTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Processes a control message emitted by the plugin after `start`.
    /// `active_features` is the negotiated feature intersection from `hello`.
    pub fn observe(&mut self, msg: &PluginToHost, active_features: &[String]) {
        match msg {
            PluginToHost::State(state) => {
                if matches!(state.phase, Phase::Connecting | Phase::Connected)
                    && state.error.is_some()
                {
                    self.violations.push(format!(
                        "state.error must be omitted for phase {:?}",
                        state.phase
                    ));
                }

                let valid_transition = match (self.phase, state.phase) {
                    (None, Phase::Connecting | Phase::Disconnected) => true,
                    (Some(Phase::Connecting), Phase::Connected | Phase::Disconnected) => true,
                    (Some(Phase::Connected), Phase::Reconnecting | Phase::Disconnected) => true,
                    (Some(Phase::Reconnecting), Phase::Connected | Phase::Disconnected) => true,
                    _ => false,
                };
                if !valid_transition {
                    self.violations.push(format!(
                        "illegal state transition {:?} -> {:?}",
                        self.phase, state.phase
                    ));
                }

                match state.phase {
                    Phase::Connecting => {
                        self.saw_connecting = true;
                        self.saw_network_in_attempt = false;
                    }
                    Phase::Reconnecting => {
                        self.saw_network_in_attempt = false;
                    }
                    Phase::Connected => {
                        if !self.saw_network_in_attempt {
                            self.violations.push(
                                "state `connected` emitted before a valid `network` message"
                                    .to_string(),
                            );
                        }
                        self.saw_connected = true;
                    }
                    Phase::Disconnected => {}
                }
                self.phase = Some(state.phase);
            }
            PluginToHost::Network(net) => match validate_network_message(net) {
                Ok(addrs) => {
                    self.saw_network_in_attempt = true;
                    self.latest_network = Some(net.clone());
                    self.parsed_addresses = addrs;
                }
                Err(e) => {
                    self.violations.push(format!("invalid network message: {e}"));
                }
            },
            PluginToHost::AuthWebview(_) => {
                if !active_features.iter().any(|f| f == "webview-auth") {
                    self.violations.push(
                        "plugin emitted `auth_webview` without active `webview-auth` feature"
                            .to_string(),
                    );
                }
            }
            PluginToHost::Session(_) => {
                if !active_features.iter().any(|f| f == "session-token") {
                    self.violations.push(
                        "plugin emitted `session` without active `session-token` feature"
                            .to_string(),
                    );
                }
            }
            PluginToHost::Hello(_) => {
                self.violations
                    .push("unexpected duplicate `hello` after handshake".to_string());
            }
            PluginToHost::Prompt(_) | PluginToHost::Stats(_) | PluginToHost::Log(_) => {}
        }
    }

    /// Evaluates Section 12.5 readiness ordering once `connected` has been reached.
    pub fn evaluate_readiness(&self) -> CheckResult {
        if !self.violations.is_empty() {
            return CheckResult::fail("lifecycle.readiness_order", self.violations.join("; "));
        }
        if !self.saw_connecting {
            return CheckResult::fail(
                "lifecycle.readiness_order",
                "did not observe state `connecting` before `connected`",
            );
        }
        if !self.saw_connected || self.latest_network.is_none() {
            return CheckResult::fail(
                "lifecycle.readiness_order",
                "did not reach both `network` and `connected`",
            );
        }
        let net = self.latest_network.as_ref().unwrap();
        CheckResult::pass(
            "lifecycle.readiness_order",
            format!(
                "connecting -> network (addrs={}, mtu={}) -> connected",
                net.addresses.join(","),
                net.mtu
            ),
        )
    }
}

/// Validates a raw Layer-3 IP packet payload (Section 3.1 / 12.6).
pub fn is_valid_l3_ip_packet(pkt: &[u8]) -> bool {
    let Some(&first) = pkt.first() else {
        return false;
    };
    match first >> 4 {
        4 => pkt.len() >= 20 && ((first & 0x0f) as usize) * 4 >= 20,
        6 => pkt.len() >= 40,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use protunel_plugin::{
        AuthWebviewMessage, JsonObject, SecretFieldDescriptor, SecretFieldKind, StateError,
        StateMessage, WebviewFinish,
    };

    use super::*;

    fn sample_network() -> NetworkMessage {
        NetworkMessage {
            addresses: vec!["10.8.0.6/24".into()],
            routes: vec!["10.0.0.0/8".into(), "0.0.0.0/0".into()],
            excluded_routes: vec!["10.0.254.0/24".into()],
            dns_servers: vec!["10.0.0.53".into()],
            dns_domains: vec!["corp.internal".into()],
            mtu: 1420,
        }
    }

    #[test]
    fn lifecycle_accepts_valid_connecting_network_connected_order() {
        let mut tracker = LifecycleTracker::new();
        let active = vec!["ipv6".to_string(), "session-token".to_string()];

        tracker.observe(
            &PluginToHost::State(StateMessage {
                phase: Phase::Connecting,
                error: None,
            }),
            &active,
        );
        tracker.observe(&PluginToHost::Network(sample_network()), &active);
        tracker.observe(
            &PluginToHost::State(StateMessage {
                phase: Phase::Connected,
                error: None,
            }),
            &active,
        );

        let res = tracker.evaluate_readiness();
        assert_eq!(res.status, CheckStatus::Pass, "reason: {}", res.reason);
    }

    #[test]
    fn lifecycle_rejects_connected_before_network_and_feature_violations() {
        let mut tracker = LifecycleTracker::new();
        let active = vec!["ipv6".to_string()];

        tracker.observe(
            &PluginToHost::State(StateMessage {
                phase: Phase::Connecting,
                error: None,
            }),
            &active,
        );
        tracker.observe(
            &PluginToHost::State(StateMessage {
                phase: Phase::Connected,
                error: None,
            }),
            &active,
        );
        tracker.observe(
            &PluginToHost::AuthWebview(AuthWebviewMessage {
                id: "w1".into(),
                url: "https://vpn.example.com/login".into(),
                finish: WebviewFinish {
                    cookie: Some("SID".into()),
                    ..Default::default()
                },
            }),
            &active,
        );

        let res = tracker.evaluate_readiness();
        assert_eq!(res.status, CheckStatus::Fail);
        assert!(res.reason.contains("before a valid `network`"));
        assert!(res.reason.contains("webview-auth"));
    }

    #[test]
    fn lifecycle_rejects_error_on_connecting_and_transition_after_disconnected() {
        let mut tracker = LifecycleTracker::new();
        tracker.observe(
            &PluginToHost::State(StateMessage {
                phase: Phase::Connecting,
                error: Some(StateError {
                    code: "internal_error".into(),
                    message: "oops".into(),
                    retryable: false,
                    interactive: false,
                    server_identity: None,
                }),
            }),
            &[],
        );
        tracker.observe(
            &PluginToHost::State(StateMessage {
                phase: Phase::Disconnected,
                error: None,
            }),
            &[],
        );
        tracker.observe(
            &PluginToHost::State(StateMessage {
                phase: Phase::Connecting,
                error: None,
            }),
            &[],
        );
        assert_eq!(tracker.violations.len(), 2);
    }

    #[test]
    fn validates_ipv6_mtu_and_parse_success_invariants() {
        let mut net = sample_network();
        net.addresses.push("fd00:10::2/64".into());
        net.mtu = 1200;
        assert!(validate_network_message(&net).is_err());

        net.mtu = 1280;
        assert!(validate_network_message(&net).is_ok());

        let bad_parse = ParseSuccess {
            suggested_name: Some("ok".into()),
            config: JsonObject::new(),
            secrets: BTreeMap::new(),
            secret_fields: vec![SecretFieldDescriptor {
                name: "ca".into(),
                kind: SecretFieldKind::Pem,
                label: "CA".into(),
                required: true,
                present: true, // missing from secrets map!
            }],
            suggested_routes: vec![],
            suggested_excluded_routes: vec![],
            suggested_domains: vec![],
            external_files: vec![],
            warnings: None,
        };
        assert!(validate_parse_success(&bad_parse).is_err());
    }

    #[test]
    fn check_report_table_and_failure_detection() {
        let mut report = CheckReport::new();
        report.pass("manifest.valid", "ok");
        report.skip("packet.ping", "--ping not specified");
        assert!(!report.has_failures());
        assert_eq!(report.counts(), (1, 0, 1));

        report.fail("handshake.v1", "timeout");
        assert!(report.has_failures());
        let table = report.format_table();
        assert!(table.contains("manifest.valid"));
        assert!(table.contains("PASS"));
        assert!(table.contains("FAIL"));
        assert!(table.contains("SKIP"));
    }
}
