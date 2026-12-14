//! Inventory and (guarded) deactivation of macOS **System Extensions** — the
//! user-space replacements for kernel extensions: DriverKit drivers, Network
//! Extensions (VPNs, content filters, DNS proxies), and Endpoint Security
//! agents (AV / EDR).
//!
//! ## Why this is sensitive
//!
//! A System Extension is not junk. Deactivating the wrong one can disable the
//! user's antivirus, break their VPN, or cut network connectivity. So this
//! module is **read-only by default** and the deactivation path is heavily
//! guarded:
//!
//! - **Endpoint Security extensions are never deactivated** by this tool — they
//!   are active security software; removal must go through the vendor's own
//!   uninstaller. The request is refused with a clear message.
//! - Deactivation requires **administrator privileges** (it runs
//!   `systemextensionsctl uninstall` via the native authorization prompt) and is
//!   **opt-in** (dry-run by default).
//! - The target must still be present in a fresh `systemextensionsctl list`
//!   (server-side allowlist) and its identifiers must be **shell-safe** before
//!   they are ever interpolated into the privileged command line.
//!
//! Scope: this manages *system* extensions only. Browser / Spotlight / QuickLook
//! app extensions live in [`crate::extensions`].

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::utils::command_runner::SYSTEM_EXTENSIONS_CTL_PATH;
use crate::utils::{CommandRunner, SystemCommandRunner};

/// Category of a system extension, from the `com.apple.system_extension.<cat>`
/// group header that `systemextensionsctl list` prints above each section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SysExtCategory {
    /// Endpoint Security — AV / EDR / monitoring. **Security-critical.**
    EndpointSecurity,
    /// Network Extension — VPN, content filter, DNS proxy. Connectivity-critical.
    NetworkExtension,
    /// DriverKit driver extension.
    DriverExtension,
    /// Unrecognized / other category.
    Other,
}

impl SysExtCategory {
    fn from_group(group: &str) -> Self {
        // group e.g. "com.apple.system_extension.endpoint_security"
        match group.rsplit('.').next().unwrap_or(group) {
            "endpoint_security" => Self::EndpointSecurity,
            "network_extension" => Self::NetworkExtension,
            "driver_extension" => Self::DriverExtension,
            other => {
                // A future Apple category we don't recognize. Surface it so a
                // new security-relevant class isn't silently treated as benign.
                warn!("unrecognized system-extension category '{other}' — treating as Other");
                Self::Other
            }
        }
    }

    /// Human-readable label.
    #[must_use]
    pub fn display_name(self) -> &'static str {
        match self {
            Self::EndpointSecurity => "Endpoint Security",
            Self::NetworkExtension => "Network Extension",
            Self::DriverExtension => "Driver Extension",
            Self::Other => "Other",
        }
    }

    /// Whether this tool refuses to deactivate the category outright. Endpoint
    /// Security agents are live protection — disabling one silently weakens the
    /// system, so removal must go through the vendor.
    #[must_use]
    pub fn is_security_critical(self) -> bool {
        matches!(self, Self::EndpointSecurity)
    }
}

/// One installed system extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemExtension {
    /// 10-character Apple developer Team ID.
    pub team_id: String,
    /// Reverse-DNS bundle identifier of the extension.
    pub bundle_id: String,
    /// Display name.
    pub name: String,
    /// Version string as reported (e.g. `1.2/1`).
    pub version: String,
    /// Parsed category.
    pub category: SysExtCategory,
    /// Raw state text, e.g. `activated enabled` or `activated waiting for user`.
    pub state: String,
    /// Derived from the state text.
    pub enabled: bool,
    /// Derived from the state text (`activated`).
    pub active: bool,
}

/// Result of a system-extension inventory scan.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemExtensionScanResult {
    pub extensions: Vec<SystemExtension>,
}

/// Outcome of a deactivation pass (or dry-run). `deactivated` counts the ones
/// **actually** uninstalled (or that would be, in a dry run); `errors` carries
/// one message per refusal or failure.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeactivateOutcome {
    pub deactivated: u64,
    pub errors: Vec<String>,
}

/// Scanner + guarded deactivator for system extensions.
pub struct SystemExtensionManager {
    runner: Arc<dyn CommandRunner>,
}

impl Default for SystemExtensionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for SystemExtensionManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemExtensionManager")
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl SystemExtensionManager {
    #[must_use]
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct with a caller-supplied runner (tests inject a mock for
    /// `systemextensionsctl`).
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// Inventory all installed system extensions. Read-only; no privileges
    /// needed. Returns an empty list when none are installed or the command is
    /// unavailable.
    pub fn scan(&self) -> SystemExtensionScanResult {
        let output = match self.runner.run(SYSTEM_EXTENSIONS_CTL_PATH, &["list"]) {
            Ok(o) if o.success => o,
            Ok(o) => {
                warn!("systemextensionsctl list failed: {}", o.stderr_str().trim());
                return SystemExtensionScanResult::default();
            }
            Err(e) => {
                warn!("could not run systemextensionsctl: {e}");
                return SystemExtensionScanResult::default();
            }
        };
        let extensions = parse_list(&output.stdout_str());
        info!("System-extension scan: {} extension(s)", extensions.len());
        SystemExtensionScanResult { extensions }
    }

    /// Deactivate (uninstall) the extensions named by `bundle_ids`.
    ///
    /// `dry_run` reports what would happen without touching anything. A real run
    /// requires administrator privileges. Endpoint Security extensions are always
    /// refused. Only bundles present in a fresh scan are eligible, and their
    /// identifiers are validated as shell-safe before the privileged command is
    /// built.
    pub fn deactivate(&self, bundle_ids: &[String], dry_run: bool) -> DeactivateOutcome {
        let mut outcome = DeactivateOutcome::default();
        let scan = self.scan();
        let runner = self.runner.as_ref();

        for bundle in bundle_ids {
            let Some(ext) = scan.extensions.iter().find(|e| &e.bundle_id == bundle) else {
                outcome.errors.push(format!(
                    "{bundle}: not found in the current system-extension list"
                ));
                continue;
            };

            if ext.category.is_security_critical() {
                outcome.errors.push(format!(
                    "{bundle}: Endpoint Security extension — refused; remove it via the vendor's app"
                ));
                continue;
            }

            // Defense in depth: never interpolate an identifier that isn't a
            // strict, shell-safe token into the privileged command line.
            if !is_team_id(&ext.team_id) || !is_safe_bundle_id(&ext.bundle_id) {
                outcome
                    .errors
                    .push(format!("{bundle}: unsafe identifier — refused"));
                continue;
            }

            if dry_run {
                info!("[DRY RUN] Would deactivate {} ({bundle})", ext.name);
                outcome.deactivated += 1;
                continue;
            }

            match runner.run_privileged(
                SYSTEM_EXTENSIONS_CTL_PATH,
                &["uninstall", &ext.team_id, &ext.bundle_id],
            ) {
                Ok(out) if out.success => {
                    info!("Deactivated system extension {} ({bundle})", ext.name);
                    outcome.deactivated += 1;
                }
                Ok(out) => outcome
                    .errors
                    .push(format!("{bundle}: {}", out.stderr_str().trim())),
                Err(e) => outcome.errors.push(format!("{bundle}: {e}")),
            }
        }

        info!(
            "System-extension deactivation: {} done, {} failed",
            outcome.deactivated,
            outcome.errors.len()
        );
        outcome
    }
}

/// A valid Apple Team ID: exactly 10 uppercase ASCII alphanumerics.
fn is_team_id(s: &str) -> bool {
    s.len() == 10
        && s.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// A shell-safe reverse-DNS bundle identifier: only `[A-Za-z0-9._-]`, non-empty,
/// and (per Apple's `CFBundleIdentifier` spec) starting with an alphanumeric.
/// Rejects spaces, quotes, shell metacharacters, and a leading `-` (which a CLI
/// could otherwise mistake for a flag) so the value is also unambiguous to the
/// privileged argv runner and the Apple system tool.
fn is_safe_bundle_id(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Parse `systemextensionsctl list` stdout into structured extensions.
/// Parse the output of `systemextensionsctl list` into one [`SystemExtension`]
/// per entry, in listing order.
///
/// `systemextensionsctl` keys extensions by team-id + bundle-id and prints each
/// exactly once, so bundle IDs are unique within (and across) categories. The
/// GUI relies on this to key its `ForEach` by `bundleId`; if a future macOS ever
/// emitted a duplicate the list would still parse correctly here — dedup, if
/// ever needed, belongs at the presentation layer.
fn parse_list(stdout: &str) -> Vec<SystemExtension> {
    let mut out = Vec::new();
    let mut category = SysExtCategory::Other;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(group) = trimmed.strip_prefix("--- ") {
            category = SysExtCategory::from_group(group);
            continue;
        }
        // Section header row and the "N extension(s)" count line.
        if trimmed.starts_with("enabled") || trimmed.ends_with("extension(s)") {
            continue;
        }
        if let Some(ext) = parse_entry(trimmed, category) {
            out.push(ext);
        } else {
            // A non-header, non-empty line we couldn't parse. Surface it rather
            // than silently hiding an installed extension from the inventory.
            warn!("could not parse system-extension entry: {trimmed}");
        }
    }
    out
}

/// Parse one data row using its structural markers (`(version)` and `[state]`)
/// rather than column positions, since the `name` field can contain spaces and
/// the leading flag columns may be blank.
///
/// Tolerant by design: the version group and the closing `]` are optional, and
/// the bundle ID is located by shape (a reverse-DNS token) rather than by column
/// index, so a minor format change degrades gracefully instead of dropping the
/// entry. Returns `None` only when no bundle identifier can be recovered.
fn parse_entry(line: &str, category: SysExtCategory) -> Option<SystemExtension> {
    // Trailing "[state]" — tolerate a missing closing ']' (truncated output).
    let (head, state) = match line.rfind('[') {
        Some(lb) => {
            let inner = &line[lb + 1..];
            let state = inner.split(']').next().unwrap_or(inner).trim().to_string();
            (&line[..lb], state)
        }
        None => (line, String::new()),
    };

    // "(version)" — optional. Anchored on the first '(' in the head; a missing
    // ')' is tolerated (rest of the head becomes the version text).
    let (pre_version, version, vclose) = match head.find('(') {
        Some(op) => {
            let after = &head[op + 1..];
            let close_rel = after.find(')');
            let version = match close_rel {
                Some(c) => after[..c].trim().to_string(),
                None => after.trim().to_string(),
            };
            (
                head[..op].trim_end(),
                version,
                close_rel.map(|c| op + 1 + c),
            )
        }
        None => (head.trim_end(), String::new(), None),
    };

    let tokens: Vec<&str> = pre_version.split_whitespace().collect();

    // team id: a 10-char [A-Z0-9] token before the version group.
    let team_id = tokens
        .iter()
        .copied()
        .find(|t| is_team_id(t))
        .unwrap_or("")
        .to_string();

    // bundle id: a reverse-DNS token (has a dot, no slash — which excludes the
    // version) that isn't the team id. The last such token wins.
    let bundle_id = tokens
        .iter()
        .copied()
        .rev()
        .find(|t| t.contains('.') && !t.contains('/') && !is_team_id(t))
        .unwrap_or("")
        .to_string();

    // Without a bundle id we can neither display nor manage the extension.
    if bundle_id.is_empty() {
        return None;
    }

    // name: the text between the version ')' (when present) and the '[state]'.
    let name = match vclose {
        Some(c) => head.get(c + 1..).unwrap_or("").trim().to_string(),
        None => String::new(),
    };

    Some(SystemExtension {
        team_id,
        bundle_id,
        name,
        version,
        category,
        enabled: state.contains("enabled"),
        active: state.contains("activated"),
        state,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    /// A representative `systemextensionsctl list` capture with one extension of
    /// each interesting category. Columns are tab-separated, as in real output.
    const SAMPLE: &str = "3 extension(s)\n\
--- com.apple.system_extension.endpoint_security\n\
enabled\tactive\tteamID\tbundleID (version)\tname\t[state]\n\
*\t*\t2BUA8C4S2C\tcom.vendor.falcon.Agent (7.10/1)\tFalcon\t[activated enabled]\n\
--- com.apple.system_extension.network_extension\n\
enabled\tactive\tteamID\tbundleID (version)\tname\t[state]\n\
*\t*\tX9E956P446\tcom.example.vpn.tunnel (1.0/3)\tExample VPN\t[activated enabled]\n\
--- com.apple.system_extension.driver_extension\n\
enabled\tactive\tteamID\tbundleID (version)\tname\t[state]\n\
\t\tABCDE12345\tcom.example.driver (2.1/2)\tFoo Driver\t[terminated waiting to uninstall on reboot]\n";

    fn ok(stdout: &str) -> CommandOutput {
        CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }

    #[test]
    fn parse_list_extracts_all_categories_and_fields() {
        let exts = parse_list(SAMPLE);
        assert_eq!(exts.len(), 3);

        let falcon = &exts[0];
        assert_eq!(falcon.category, SysExtCategory::EndpointSecurity);
        assert_eq!(falcon.team_id, "2BUA8C4S2C");
        assert_eq!(falcon.bundle_id, "com.vendor.falcon.Agent");
        assert_eq!(falcon.version, "7.10/1");
        assert_eq!(falcon.name, "Falcon");
        assert!(falcon.enabled && falcon.active);

        let vpn = &exts[1];
        assert_eq!(vpn.category, SysExtCategory::NetworkExtension);
        assert_eq!(vpn.bundle_id, "com.example.vpn.tunnel");
        assert_eq!(vpn.name, "Example VPN");

        let driver = &exts[2];
        assert_eq!(driver.category, SysExtCategory::DriverExtension);
        assert_eq!(driver.bundle_id, "com.example.driver");
        assert!(!driver.active, "terminated state must not be active");
    }

    #[test]
    fn parse_list_empty_when_none() {
        assert!(parse_list("0 extension(s)\n").is_empty());
        assert!(parse_list("").is_empty());
    }

    #[test]
    fn category_security_critical_only_for_endpoint_security() {
        assert!(SysExtCategory::EndpointSecurity.is_security_critical());
        assert!(!SysExtCategory::NetworkExtension.is_security_critical());
        assert!(!SysExtCategory::DriverExtension.is_security_critical());
        assert!(!SysExtCategory::Other.is_security_critical());
    }

    #[test]
    fn team_id_validation_is_strict() {
        assert!(is_team_id("2BUA8C4S2C"));
        assert!(is_team_id("ABCDE12345"));
        assert!(!is_team_id("abcde12345")); // lowercase
        assert!(!is_team_id("SHORT")); // too short
        assert!(!is_team_id("ABCDE123456")); // too long
        assert!(!is_team_id("ABCDE 1234")); // space
    }

    #[test]
    fn bundle_id_rejects_shell_metacharacters() {
        assert!(is_safe_bundle_id("com.example.vpn-tunnel_1"));
        assert!(!is_safe_bundle_id("com.example.app; rm -rf /"));
        assert!(!is_safe_bundle_id("com.example.app$(whoami)"));
        assert!(!is_safe_bundle_id("com.example app"));
        assert!(!is_safe_bundle_id("com.example.app\"x"));
        assert!(!is_safe_bundle_id(""));
        // Leading dash could be mistaken for a flag — must be rejected even
        // though every character is individually in the allowed set.
        assert!(!is_safe_bundle_id("-com.example.app"));
        assert!(!is_safe_bundle_id("--help"));
    }

    #[test]
    fn parse_entry_tolerates_missing_version() {
        // A row with no "(version)" group must still yield the bundle id rather
        // than being silently dropped.
        let line = "*\t*\t1234567890\tcom.example.vpn\tVPN App\t[activated enabled]";
        let ext = parse_entry(line, SysExtCategory::NetworkExtension).expect("parsed");
        assert_eq!(ext.team_id, "1234567890");
        assert_eq!(ext.bundle_id, "com.example.vpn");
        assert!(ext.enabled && ext.active);
    }

    #[test]
    fn parse_entry_tolerates_missing_state_bracket() {
        // Truncated output missing the closing ']' must still parse.
        let line = "*\t*\tABCDE12345\tcom.example.app (1.0/1)\tApp\t[activated";
        let ext = parse_entry(line, SysExtCategory::DriverExtension).expect("parsed");
        assert_eq!(ext.bundle_id, "com.example.app");
        assert_eq!(ext.state, "activated");
        assert!(ext.active);
    }

    #[test]
    fn parse_entry_returns_none_without_a_bundle_id() {
        // No reverse-DNS token => nothing to manage.
        assert!(
            parse_entry("garbage line with no bundle [state]", SysExtCategory::Other).is_none()
        );
    }

    #[test]
    fn deactivate_refuses_endpoint_security() {
        let mock = MockRunner::new();
        mock.expect(|p, a| p == SYSTEM_EXTENSIONS_CTL_PATH && a == ["list"])
            .returns(move |_, _| Ok(ok(SAMPLE)));
        // No privileged argv expectation: a refusal must not reach elevation.

        let mgr = SystemExtensionManager::with_runner(Arc::new(mock));
        let outcome = mgr.deactivate(&["com.vendor.falcon.Agent".to_string()], false);
        assert_eq!(outcome.deactivated, 0);
        assert_eq!(outcome.errors.len(), 1);
        assert!(outcome.errors[0].contains("Endpoint Security"));
    }

    #[test]
    fn deactivate_dry_run_does_not_invoke_admin() {
        let mock = MockRunner::new();
        mock.expect(|p, a| p == SYSTEM_EXTENSIONS_CTL_PATH && a == ["list"])
            .returns(move |_, _| Ok(ok(SAMPLE)));
        // No "admin" expectation: dry-run must not elevate.

        let mgr = SystemExtensionManager::with_runner(Arc::new(mock));
        let outcome = mgr.deactivate(&["com.example.vpn.tunnel".to_string()], true);
        assert_eq!(outcome.deactivated, 1);
        assert!(outcome.errors.is_empty());
    }

    #[test]
    fn deactivate_unknown_bundle_reports_not_found() {
        let mock = MockRunner::new();
        mock.expect(|p, a| p == SYSTEM_EXTENSIONS_CTL_PATH && a == ["list"])
            .returns(move |_, _| Ok(ok(SAMPLE)));

        let mgr = SystemExtensionManager::with_runner(Arc::new(mock));
        let outcome = mgr.deactivate(&["com.nope.absent".to_string()], false);
        assert_eq!(outcome.deactivated, 0);
        assert!(outcome.errors[0].contains("not found"));
    }

    #[test]
    fn deactivate_runs_admin_uninstall_for_allowed_extension() {
        let mock = MockRunner::new();
        mock.expect(|p, a| p == "/usr/bin/systemextensionsctl" && a == ["list"])
            .returns(move |_, _| Ok(ok(SAMPLE)));
        mock.expect(|p, a| {
            p == "admin_argv"
                && a == [
                    "/usr/bin/systemextensionsctl",
                    "uninstall",
                    "X9E956P446",
                    "com.example.vpn.tunnel",
                ]
        })
        .returns(|_, _| {
            Ok(CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        });

        let mgr = SystemExtensionManager::with_runner(Arc::new(mock));
        let outcome = mgr.deactivate(&["com.example.vpn.tunnel".to_string()], false);
        assert_eq!(outcome.deactivated, 1, "errors: {:?}", outcome.errors);
        assert!(outcome.errors.is_empty());
    }

    #[test]
    fn deactivate_outcome_is_mutually_exclusive_per_bundle() {
        // Contract the GUI relies on: for each requested bundle the outcome is
        // EITHER a deactivation OR an error, never both and never neither. The
        // ViewModel surfaces `errors.first` and only re-scans when there was no
        // error, so a bundle counted in both would corrupt that decision.
        let mock = MockRunner::new();
        mock.expect(|p, a| p == SYSTEM_EXTENSIONS_CTL_PATH && a == ["list"])
            .returns(move |_, _| Ok(ok(SAMPLE)));
        mock.expect(|p, a| {
            p == "admin_argv"
                && a.first() == Some(&SYSTEM_EXTENSIONS_CTL_PATH)
                && a.contains(&"com.example.vpn.tunnel")
        })
        .returns(|_, _| {
            Ok(CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        });

        let mgr = SystemExtensionManager::with_runner(Arc::new(mock));
        let bundles = vec![
            "com.example.vpn.tunnel".to_string(),  // allowed → success
            "com.vendor.falcon.Agent".to_string(), // endpoint security → error
            "com.nope.absent".to_string(),         // not in list → error
        ];
        let outcome = mgr.deactivate(&bundles, false);

        assert_eq!(outcome.deactivated, 1);
        assert_eq!(outcome.errors.len(), 2);
        assert_eq!(
            outcome.deactivated as usize + outcome.errors.len(),
            bundles.len(),
            "every bundle must yield exactly one outcome (deactivated XOR error)"
        );
    }
}
