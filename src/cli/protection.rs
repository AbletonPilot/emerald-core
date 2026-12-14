//! Protection scan command — malware detection.

use anyhow::{Context, Result};

use emerald_core::protection::{FeedSource, MalwareScanner, RuleFeed};

/// Protection scan command handler
pub(super) async fn cmd_protection(
    depth: emerald_core::models::protection::ScanDepth,
    json: bool,
) -> Result<()> {
    let scanner = MalwareScanner::new();

    println!("🛡️  Running {depth} Protection Scan...\n");

    let result = scanner.scan(depth)?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
        match &result.status {
            emerald_core::models::protection::ProtectionStatus::Clean => {
                println!("\n✅ No threats detected — your system is clean!\n");
            }
            emerald_core::models::protection::ProtectionStatus::ThreatsFound(count) => {
                println!("\n🔴 {count} threat(s) detected!\n");
                for threat in &result.threats {
                    let severity_icon = match threat.severity {
                        emerald_core::models::protection::ThreatSeverity::Critical => "🔴",
                        emerald_core::models::protection::ThreatSeverity::High => "🟠",
                        emerald_core::models::protection::ThreatSeverity::Medium => "🟡",
                        emerald_core::models::protection::ThreatSeverity::Low => "🟢",
                    };
                    println!(
                        "{} {} [{:?}]",
                        severity_icon, threat.threat_name, threat.severity
                    );
                    println!("   Category: {:?}", threat.category);
                    println!("   Path:     {}", threat.path.display());
                    println!("   {}", threat.description);
                    println!();
                }
                println!("💡 Run 'emerald-core clean' to remove detected threats.");
            }
            emerald_core::models::protection::ProtectionStatus::ScanIncomplete(reason) => {
                println!("\n⚠️  Scan incomplete: {reason}\n");
            }
        }
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
        println!("📊 Files scanned: {}", result.files_scanned);
        println!("📁 Directories:   {}", result.directories_scanned);
        println!("⏱️  Scan time:     {:?}", result.scan_duration);
    }

    Ok(())
}

/// Manage the signed malware rule feed — install / update / clear / show status.
#[allow(clippy::too_many_arguments)]
pub(super) fn cmd_malware_feed(
    install: Option<String>,
    sig: Option<String>,
    update: bool,
    update_url: Option<String>,
    sig_url: Option<String>,
    clear: bool,
    json: bool,
) -> Result<()> {
    let feed = RuleFeed::new();

    if clear {
        feed.clear()?;
        println!("🧹 Rule feed cleared — reverted to built-in rules.");
        return Ok(());
    }

    // Trigger an update for any of the update flags — including a lone
    // --sig-url, which then surfaces a "not configured" message rather than
    // being silently ignored.
    if update || update_url.is_some() || sig_url.is_some() {
        let manifest_url = update_url
            .as_deref()
            .unwrap_or(emerald_core::protection::DEFAULT_FEED_MANIFEST_URL);
        let signature_url = sig_url
            .as_deref()
            .unwrap_or(emerald_core::protection::DEFAULT_FEED_SIGNATURE_URL);
        match emerald_core::protection::update_feed(&feed, manifest_url, signature_url) {
            Ok(bundle) => println!(
                "✅ Updated rule feed to v{} (built {}).",
                bundle.bundle_version, bundle.created_unix
            ),
            Err(e) => {
                // A network/verification failure must not crash the command; the
                // previously installed (or built-in) feed remains in effect.
                println!("⚠️  Feed update failed: {e}");
            }
        }
    }

    if let Some(manifest_path) = install.as_deref() {
        let sig_path = sig.context("--install requires --sig <signature file>")?;
        // Cap the file size before reading it into memory.
        let meta = std::fs::metadata(manifest_path)
            .with_context(|| format!("cannot read bundle {manifest_path}"))?;
        anyhow::ensure!(
            meta.len() <= emerald_core::protection::rule_feed::MAX_BUNDLE_BYTES,
            "rule bundle too large ({} bytes, max {})",
            meta.len(),
            emerald_core::protection::rule_feed::MAX_BUNDLE_BYTES
        );
        let manifest_bytes = std::fs::read(manifest_path)
            .with_context(|| format!("cannot read bundle {manifest_path}"))?;
        let signature = std::fs::read_to_string(&sig_path)
            .with_context(|| format!("cannot read signature {sig_path}"))?;
        let bundle = feed.install(&manifest_bytes, signature.trim())?;
        println!(
            "✅ Installed rule feed v{} (built {}).",
            bundle.bundle_version, bundle.created_unix
        );
    }

    let status = feed.status();
    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }

    println!("🛡️  Malware rule feed");
    println!("   Source:  {}", status.source);
    if let Some(v) = status.bundle_version {
        println!("   Version: {v}");
    }
    println!("   Rules:   {}", status.rule_count);
    if status.source == FeedSource::Builtin && install.is_none() && !clear {
        println!("\n   Install a signed bundle with: malware-feed --install <bundle.json> --sig <bundle.sig>");
    }
    Ok(())
}
