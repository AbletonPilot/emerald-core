//! Administrative commands — permissions, configuration, activity history.

use anyhow::Result;

use emerald_core::{
    activity::ActivityLog,
    config::Config,
    system_extensions::SystemExtensionManager,
    utils::{format_bytes, PermissionStatus},
};

/// Permissions command handler
pub(super) fn cmd_permissions(grant: bool) -> Result<()> {
    let status = PermissionStatus::check();

    println!("🔐 Permission Status");
    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");

    let fda_status = if status.full_disk_access {
        "✅ Granted"
    } else {
        "❌ Not Granted"
    };
    let ax_status = if status.accessibility {
        "✅ Granted"
    } else {
        "❌ Not Granted"
    };
    println!("Full Disk Access: {fda_status}");
    println!("Accessibility:    {ax_status}");

    if status.all_granted() {
        println!("\n✅ All required permissions are granted!");
    } else {
        println!("\n⚠️  Some permissions are missing.");

        let missing = status.missing();
        for perm in &missing {
            match *perm {
                "Full Disk Access" => {
                    println!("  • Without Full Disk Access, some system files cannot be scanned.");
                }
                "Accessibility" => {
                    println!("  • Without Accessibility, keyboard shortcuts and UI automation are unavailable.");
                }
                _ => {}
            }
        }

        if grant {
            println!("\n📱 Opening System Preferences...");
            if !status.full_disk_access {
                emerald_core::utils::open_full_disk_access_settings()?;
            }
            if !status.accessibility {
                emerald_core::utils::prompt_accessibility_access();
            }
            println!("\nPlease grant the requested permissions and restart the app.");
        } else {
            println!("\nRun 'emerald-core permissions --grant' to request missing permissions.");
        }
    }

    Ok(())
}

/// Config command handler
pub(super) fn cmd_config(show: bool, reset: bool) -> Result<()> {
    let mut config = Config::load()?;

    if reset {
        config.reset();
        config.save()?;
        println!("✅ Configuration reset to defaults");
        return Ok(());
    }

    if show {
        println!("📋 Current Configuration");
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
        println!("{}", serde_json::to_string_pretty(&config)?);
    } else {
        println!("Config file: {}", Config::config_path()?.display());
        println!("\nUse --show to display current configuration");
        println!("Use --reset to reset to defaults");
    }

    Ok(())
}

/// Activity history command handler — show / clear / prune the cleanup log.
pub(super) fn cmd_activity(days: u64, json: bool, clear: bool, prune: Option<u64>) -> Result<()> {
    let log = ActivityLog::new();

    if clear {
        log.clear()?;
        println!("🧹 Activity history cleared.");
        return Ok(());
    }

    if let Some(keep_days) = prune {
        log.prune(keep_days)?;
        println!("✂️  Pruned activity older than {keep_days} days.");
        return Ok(());
    }

    let events = log.recent(days);
    let summary = log.summary(days);

    if json {
        let out = serde_json::json!({
            "days": days,
            "summary": summary,
            "events": events,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    if events.is_empty() {
        println!("📭 No cleanup activity in the last {days} days.");
        return Ok(());
    }

    println!("📜 Cleanup activity — last {days} days\n");
    println!(
        "   {} cleanup(s) · {} freed · {} item(s)\n",
        summary.event_count,
        format_bytes(summary.total_bytes_freed),
        summary.total_items_removed
    );

    for ev in &events {
        let when = chrono::DateTime::from_timestamp(ev.timestamp as i64, 0)
            .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "unknown".to_string());
        println!(
            "   {when}  {:<20} {:>10}  ({} item(s))",
            ev.label,
            format_bytes(ev.bytes_freed),
            ev.items_removed
        );
    }

    if !summary.by_kind.is_empty() {
        println!("\n   By category:");
        for (kind, count, bytes) in &summary.by_kind {
            println!(
                "     {:<20} {:>10}  ({}×)",
                kind,
                format_bytes(*bytes),
                count
            );
        }
    }

    Ok(())
}

/// System-extension management — inventory installed extensions; optionally
/// deactivate one by bundle ID. Scan-only by default; `--deactivate <bundle>`
/// previews (dry-run) and `--apply` performs the privileged uninstall.
pub(super) fn cmd_system_extensions(
    deactivate: Option<String>,
    apply: bool,
    json: bool,
) -> Result<()> {
    let mgr = SystemExtensionManager::new();
    let result = mgr.scan();

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    if result.extensions.is_empty() {
        println!("✨ No system extensions installed.");
        return Ok(());
    }

    println!(
        "🧩 Installed system extensions ({}):\n",
        result.extensions.len()
    );
    for ext in &result.extensions {
        let lock = if ext.category.is_security_critical() {
            "  🔒 security — not removable here"
        } else {
            ""
        };
        println!("  • {} [{}]{}", ext.name, ext.category.display_name(), lock);
        println!(
            "      {} · team {} · {}",
            ext.bundle_id, ext.team_id, ext.state
        );
    }

    let Some(bundle) = deactivate else {
        println!("\n💡 Deactivate one with: system-extensions --deactivate <bundleID> (add --apply to perform it).");
        return Ok(());
    };

    // Endpoint Security extensions are refused by the core; surface that clearly.
    let dry_run = !apply;
    println!();
    let outcome = mgr.deactivate(std::slice::from_ref(&bundle), dry_run);
    if dry_run {
        println!(
            "🔍 Dry run: would deactivate {} extension(s). Re-run with --apply to perform it (requires admin).",
            outcome.deactivated
        );
    } else if outcome.deactivated > 0 {
        println!("✅ Deactivated {} extension(s).", outcome.deactivated);
    } else {
        println!("❌ No extensions were deactivated.");
    }
    if !outcome.errors.is_empty() {
        println!("\n⚠️  Not deactivated:");
        for err in &outcome.errors {
            println!("    • {err}");
        }
    }

    Ok(())
}
