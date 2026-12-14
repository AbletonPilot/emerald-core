//! File-management commands — uninstall, extensions, updates, cloud.

use anyhow::Result;

use super::mutation::operation_label;

use emerald_core::{
    cleaner::CleanupFeature,
    cloud::CloudScanner,
    extensions::ExtensionsManager,
    uninstaller::{AppFilter, ResetCategory, Uninstaller},
    updater::Updater,
    utils::format_bytes,
};

/// Uninstall command handler
pub(super) fn cmd_uninstall(
    list: bool,
    filter: Option<String>,
    app_name: Option<String>,
    remove_leftovers: bool,
    dry_run: bool,
) -> Result<()> {
    let uninstaller = Uninstaller::new();

    if list {
        // `--filter` switches to the classified view (vendor / signature /
        // last-used). Without it, keep the fast plain list — classification
        // runs one `codesign` per app, which we don't want to pay unasked.
        if let Some(spec) = filter {
            return cmd_uninstall_filtered(&uninstaller, &spec);
        }

        println!("📱 Scanning installed applications...\n");
        let apps = uninstaller.list_installed_apps()?;

        println!("Found {} installed applications:\n", apps.len());
        for app in apps {
            let source = if app.is_app_store { " [App Store]" } else { "" };
            println!("  • {}{}", app.name, source);
            println!("    Path: {}", app.path.display());
            println!(
                "    Version: {}",
                app.version.unwrap_or_else(|| "Unknown".to_string())
            );
            println!("    Size: {}", format_bytes(app.size));
            println!();
        }
        return Ok(());
    }

    if let Some(app_name) = app_name {
        // Find the app first
        let apps = uninstaller.list_installed_apps()?;
        let app = apps
            .iter()
            .find(|a| a.name.to_lowercase() == app_name.to_lowercase())
            .ok_or_else(|| anyhow::anyhow!("App not found: {app_name}"))?;

        let capability = uninstaller.capture_uninstall_preview(app)?;
        let preview = capability.preview();
        let selected_count = if remove_leftovers {
            preview.paths.len()
        } else {
            1
        };
        let selected_bytes = if remove_leftovers {
            preview.total_size
        } else {
            app.size
        };
        println!(
            "Action: {} {} item(s) ({})",
            operation_label(CleanupFeature::UninstallLeftovers),
            selected_count,
            format_bytes(selected_bytes)
        );

        if dry_run {
            // Preview the exact captured capability — NEVER mutate.
            println!("🔍 Dry-run preview for {app_name} (pass --yes to execute):\n");
            println!("   Items to remove: {selected_count}");
            println!("   Space to free:   {}", format_bytes(selected_bytes));
            for warning in &preview.warnings {
                println!("   ⚠️  {warning}");
            }
            println!("\n💡 Nothing was removed. Re-run with --yes to uninstall.");
        } else {
            println!("🗑️  Uninstalling {app_name}...");
            let result = uninstaller.execute_uninstall_capability(capability, remove_leftovers)?;
            if result.app_bundle_removed {
                println!("\n✅ Successfully uninstalled {app_name}");
                println!("   Freed: {}", format_bytes(result.bytes_freed));
                let incomplete = result
                    .target_results
                    .iter()
                    .filter(|target| {
                        target.terminal
                            != emerald_core::uninstaller::UninstallTargetTerminal::Removed
                    })
                    .count();
                if incomplete > 0 {
                    println!("   ⚠️  {incomplete} selected leftover item(s) were not removed");
                }
            } else {
                println!("\n❌ {app_name} was not removed");
                for target in &result.target_results {
                    println!(
                        "   {:?}: {:?}{}",
                        target.kind,
                        target.terminal,
                        target
                            .reason
                            .map(|reason| format!(" ({reason:?})"))
                            .unwrap_or_default()
                    );
                }
                anyhow::bail!("uninstall did not remove the application bundle");
            }
        }
    } else {
        println!("❌ Please specify an app name or use --list to see available apps");
    }

    Ok(())
}

/// `uninstall --list --filter <id>` — classify every app, then show only the
/// ones matching the filter with vendor / signature / last-used columns.
fn cmd_uninstall_filtered(uninstaller: &Uninstaller, spec: &str) -> Result<()> {
    let filter = AppFilter::from_id(spec).ok_or_else(|| {
        anyhow::anyhow!("Unknown filter: {spec} (use all|unused|unsigned|appstore)")
    })?;

    println!(
        "📱 Classifying installed applications (filter: {})...\n",
        spec
    );
    let mut classified = uninstaller.classify_apps()?;
    classified.retain(|c| c.matches(filter));
    classified.sort_by_key(|c| std::cmp::Reverse(c.app.size));

    println!("Found {} matching applications:\n", classified.len());
    for c in &classified {
        let vendor = c.metadata.vendor.as_deref().unwrap_or("Unknown vendor");
        let used = match c.metadata.days_since_used {
            Some(d) => format!("{d}d ago"),
            None => "never opened".to_string(),
        };
        let store = if c.app.is_app_store {
            " [App Store]"
        } else {
            ""
        };
        let unused = if c.metadata.is_unused {
            " ⏳ unused"
        } else {
            ""
        };
        println!("  • {}{}{}", c.app.name, store, unused);
        println!("    Vendor:    {vendor}");
        println!(
            "    Signature: {}    Last used: {used}",
            c.metadata.signature.id()
        );
        println!("    Size: {}", format_bytes(c.app.size));
        println!();
    }

    Ok(())
}

/// Parse the `--categories` flag into reset tiers.
///
/// `None` ⇒ the safe defaults (caches + saved state + logs). An explicit list
/// is comma-separated tier ids; an unknown id is a hard error so a typo never
/// silently widens or narrows the blast radius.
fn parse_reset_categories(spec: Option<&str>) -> Result<Vec<ResetCategory>> {
    let Some(spec) = spec else {
        return Ok(ResetCategory::all()
            .into_iter()
            .filter(|c| c.is_safe_default())
            .collect());
    };
    let mut tiers = Vec::new();
    for raw in spec.split(',') {
        let id = raw.trim();
        if id.is_empty() {
            continue;
        }
        let tier = ResetCategory::from_id(id)
            .ok_or_else(|| anyhow::anyhow!("Unknown reset tier: {id}"))?;
        if !tiers.contains(&tier) {
            tiers.push(tier);
        }
    }
    if tiers.is_empty() {
        anyhow::bail!("No valid reset tiers in --categories");
    }
    Ok(tiers)
}

/// Reset-application command handler — preview by default, `--apply` to
/// permanently delete the selected reset tiers.
pub(super) fn cmd_reset_app(
    app: Option<String>,
    list: bool,
    categories: Option<String>,
    apply: bool,
    json: bool,
) -> Result<()> {
    let uninstaller = Uninstaller::new();

    if list {
        let apps = uninstaller.list_installed_apps()?;
        println!("🧩 {} apps available to reset:\n", apps.len());
        for app in apps {
            println!("  • {}  ({})", app.name, app.bundle_id);
        }
        return Ok(());
    }

    let Some(query) = app else {
        println!("❌ Specify an app name or bundle ID, or pass --list to enumerate.");
        return Ok(());
    };

    let apps = uninstaller.list_installed_apps()?;
    let needle = query.to_lowercase();
    let installed = apps
        .iter()
        .find(|a| a.name.to_lowercase() == needle || a.bundle_id.to_lowercase() == needle)
        .ok_or_else(|| anyhow::anyhow!("App not found: {query}"))?;

    let tiers = parse_reset_categories(categories.as_deref())?;
    let capability = uninstaller.capture_reset_preview(installed)?;
    let preview = capability.preview();
    let selected_tiers = tiers
        .into_iter()
        .filter(|tier| {
            preview
                .categories
                .iter()
                .any(|category| category.category == *tier)
        })
        .collect::<Vec<_>>();
    if selected_tiers.is_empty() {
        anyhow::bail!("none of the selected reset tiers had an item in the captured preview");
    }

    if !apply {
        // Preview the exact captured capability — NEVER mutate.
        if json {
            println!("{}", serde_json::to_string_pretty(&preview)?);
            return Ok(());
        }
        println!(
            "🔍 Reset preview for {} ({}) — pass --apply to execute:\n",
            preview.app_name, preview.bundle_id
        );
        let mut selected_bytes = 0u64;
        for cat in &preview.categories {
            let chosen = selected_tiers.contains(&cat.category);
            let marker = if chosen { "✓" } else { " " };
            let tag = if cat.category.is_safe_default() {
                "safe"
            } else {
                "opt-in"
            };
            if chosen {
                selected_bytes += cat.total_size;
            }
            println!(
                "  [{}] {:<13} {:>10}  ({} item(s), {})",
                marker,
                cat.category.id(),
                format_bytes(cat.total_size),
                cat.items.len(),
                tag
            );
        }
        for warning in &preview.warnings {
            println!("\n   ⚠️  {warning}");
        }
        println!(
            "\n   Selected tiers free {} of {} total.",
            format_bytes(selected_bytes),
            format_bytes(preview.total_size)
        );
        println!(
            "💡 Nothing was removed. Re-run with --apply to {}.",
            reset_apply_hint()
        );
        return Ok(());
    }

    // Execute the exact identity-bound preview shown above.
    println!(
        "🗑️  {} selected reset tiers for {} ({})...",
        operation_label(CleanupFeature::AppReset),
        installed.name,
        installed.bundle_id
    );
    let result = uninstaller.execute_reset_capability(capability, &selected_tiers, false)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    println!(
        "\n✅ Reset {} — {} freed, {} item(s) deleted permanently.",
        result.app_name,
        format_bytes(result.bytes_freed),
        result.succeeded.len()
    );
    if !result.failed.is_empty() {
        println!(
            "   ⚠️  {} item(s) could not be removed:",
            result.failed.len()
        );
        for (path, reason) in &result.failed {
            println!("      • {} — {reason}", path.display());
        }
    }
    Ok(())
}

/// Extensions command handler
pub(super) fn cmd_extensions(
    list: bool,
    category: Option<String>,
    remove: Option<String>,
    json: bool,
) -> Result<()> {
    let manager = ExtensionsManager::new();

    // Parse category filter if provided
    let cat_filter = if let Some(ref cat_str) = category {
        Some(parse_category(cat_str)?)
    } else {
        None
    };

    // Remove an extension
    if let Some(ref name) = remove {
        println!("🗑️  Removing extension: {name}...");

        let result = manager.scan_all()?;
        let ext = result
            .extensions
            .iter()
            .find(|e| e.name.to_lowercase().contains(&name.to_lowercase()))
            .ok_or_else(|| anyhow::anyhow!("Extension not found: {name}"))?;

        if ext.is_system {
            anyhow::bail!("Cannot remove system extension: {} — only user-installed extensions can be removed.", ext.name);
        }

        manager.remove_extension(ext)?;
        println!("✅ Removed {} (moved to trash)", ext.name);
        return Ok(());
    }

    // List / scan extensions
    if list || category.is_some() || remove.is_none() {
        println!("🧩 Scanning macOS extensions...\n");

        let result = manager.scan_all()?;

        if json {
            let output = if let Some(ref cat) = cat_filter {
                let filtered: Vec<_> = result
                    .extensions
                    .iter()
                    .filter(|e| &e.category == cat)
                    .collect();
                serde_json::to_string_pretty(&filtered)?
            } else {
                serde_json::to_string_pretty(&result)?
            };
            println!("{output}");
            return Ok(());
        }

        if result.extensions.is_empty() {
            println!("No extensions found.");
            return Ok(());
        }

        // Group and display by category
        let categories_to_show: Vec<_> = if let Some(ref cat) = cat_filter {
            vec![cat.clone()]
        } else {
            emerald_core::extensions::ExtensionCategory::all().to_vec()
        };

        let mut shown_count = 0;

        for cat in &categories_to_show {
            let exts: Vec<_> = result
                .extensions
                .iter()
                .filter(|e| &e.category == cat)
                .collect();
            if exts.is_empty() {
                continue;
            }

            println!("{} {} ({}개)", cat.icon(), cat.display_name(), exts.len());
            println!("{}", "─".repeat(50));

            for ext in &exts {
                let system_tag = if ext.is_system { " [System]" } else { "" };
                let version_str = ext
                    .version
                    .as_deref()
                    .map(|v| format!(" v{v}"))
                    .unwrap_or_default();

                println!(
                    "  {} {}{}  ({}){}",
                    if ext.is_system { "📌" } else { "📦" },
                    ext.name,
                    version_str,
                    bytesize::ByteSize(ext.size),
                    system_tag,
                );

                if let Some(ref bid) = ext.bundle_id {
                    println!("     └─ {bid}");
                }
            }
            println!();
            shown_count += exts.len();
        }

        // Summary
        let user_count = result.extensions.iter().filter(|e| !e.is_system).count();
        let total_size: u64 = result.extensions.iter().map(|e| e.size).sum();
        println!(
            "📊 Summary: {} extensions found ({} user, {} system) — total {}",
            shown_count,
            user_count,
            shown_count - user_count,
            bytesize::ByteSize(total_size),
        );

        if user_count > 0 {
            println!(
                "\n💡 Use `emerald-core extensions --remove \"name\"` to remove user extensions."
            );
        }
    }

    Ok(())
}

/// Parse a category string into ExtensionCategory
fn parse_category(s: &str) -> Result<emerald_core::extensions::ExtensionCategory> {
    use emerald_core::extensions::ExtensionCategory;
    match s.to_lowercase().as_str() {
        "safari" => Ok(ExtensionCategory::SafariExtension),
        "spotlight" => Ok(ExtensionCategory::SpotlightPlugin),
        "quicklook" | "ql" => Ok(ExtensionCategory::QuickLookPlugin),
        "internet" | "web" => Ok(ExtensionCategory::InternetPlugin),
        "prefpane" | "preference" | "pref" => Ok(ExtensionCategory::PreferencePane),
        "chrome" | "chromium" | "brave" | "edge" | "opera" | "arc" => {
            Ok(ExtensionCategory::ChromeExtension)
        }
        "firefox" | "ff" | "mozilla" => Ok(ExtensionCategory::FirefoxAddon),
        _ => anyhow::bail!(
            "Unknown category: '{s}'. Use: safari, spotlight, quicklook, internet, prefpane, chrome, firefox"
        ),
    }
}

fn reset_apply_hint() -> &'static str {
    "permanently delete the ✓ tiers"
}

/// Updates command handler
pub(super) fn cmd_updates(
    brew: bool,
    mas: bool,
    sparkle: bool,
    update: bool,
    name: Option<String>,
    json: bool,
) -> Result<()> {
    let updater = Updater::new();

    // If no specific flag, check all sources
    let (check_brew, check_mas, check_sparkle) = if !brew && !mas && !sparkle {
        (true, true, true)
    } else {
        (brew, mas, sparkle)
    };

    println!("🔄 Checking for app updates...");
    if check_brew {
        println!("   🍺 Homebrew Cask");
    }
    if check_mas {
        println!("   🏪 Mac App Store");
    }
    if check_sparkle {
        println!("   ✨ Sparkle (in-app updater)");
    }
    println!();

    let result = updater.check_updates(check_brew, check_mas, check_sparkle);

    // ── Execute updates ─────────────────────────────────────────
    if update {
        let apps_to_update: Vec<_> = if let Some(ref filter_name) = name {
            let filter_lower = filter_name.to_lowercase();
            result
                .updatable_apps
                .iter()
                .filter(|a| a.name.to_lowercase().contains(&filter_lower))
                .cloned()
                .collect()
        } else {
            result.updatable_apps.clone()
        };

        if apps_to_update.is_empty() {
            if let Some(ref filter_name) = name {
                println!("❌ No updatable app matching '{filter_name}' found.");
            } else {
                println!("✅ All apps are up to date!");
            }
            return Ok(());
        }

        println!("🔧 Processing {} app(s)...\n", apps_to_update.len());

        let batch = updater.update_all(&apps_to_update);
        let mas_handoff = check_mas
            .then(|| {
                apps_to_update.iter().any(|app| {
                    app.update_source == emerald_core::updater::UpdateSource::MacAppStore
                })
            })
            .filter(|has_mas| *has_mas)
            .map(|_| updater.handoff_mac_app_store());

        if json {
            println!("{}", serde_json::to_string_pretty(&batch)?);
            return Ok(());
        }

        println!("📊 Update Results");
        println!("{}", "━".repeat(60));
        for r in &batch.results {
            let icon = match &r.outcome {
                emerald_core::updater::UpdateOutcome::Success => "✅",
                emerald_core::updater::UpdateOutcome::Skipped { .. } => "⏭️ ",
                emerald_core::updater::UpdateOutcome::Failed { .. } => "❌",
            };
            match &r.outcome {
                emerald_core::updater::UpdateOutcome::Success => {
                    println!("  {} {} — updated successfully", icon, r.name);
                }
                emerald_core::updater::UpdateOutcome::Skipped { reason } => {
                    println!("  {} {} — {:?}", icon, r.name, reason);
                }
                emerald_core::updater::UpdateOutcome::Failed { reason } => {
                    println!("  {} {} — {:?}", icon, r.name, reason);
                }
            }
        }
        if let Some(outcome) = mas_handoff {
            println!("  🏪 App Store-managed apps — {outcome}");
        }
        println!("{}", "━".repeat(60));
        println!(
            "  ✅ {} succeeded  ⏭️  {} skipped  ❌ {} failed  ⏱️  {}ms",
            batch.succeeded, batch.skipped, batch.failed, batch.duration_ms
        );
        return Ok(());
    }

    // ── Display-only mode (no --update) ─────────────────────────
    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    // Summary
    println!("📊 Update Check Results");
    println!("{}", "━".repeat(60));
    println!("  🔍 Sources checked:     {}", {
        let mut sources = Vec::new();
        if check_brew {
            sources.push("Brew Cask");
        }
        if check_mas {
            sources.push("Mac App Store");
        }
        if check_sparkle {
            sources.push("Sparkle");
        }
        sources.join(", ")
    });
    println!("  📦 Updatable apps:      {}", result.updatable_apps.len());
    if result.brew_cask_outdated > 0 {
        println!("    🍺 Homebrew Cask:     {}", result.brew_cask_outdated);
    }
    if result.mas_outdated > 0 {
        println!("    🏪 Mac App Store:     {}", result.mas_outdated);
    }
    if result.sparkle_capable > 0 {
        println!("    ✨ Sparkle-capable:   {}", result.sparkle_capable);
    }
    println!("  ⏱️  Scan time:           {}ms", result.scan_duration_ms);

    if result.updatable_apps.is_empty() {
        println!("\n✅ All apps are up to date!");
        return Ok(());
    }

    // Group by source
    let brew_apps: Vec<_> = result
        .updatable_apps
        .iter()
        .filter(|a| a.update_source == emerald_core::updater::UpdateSource::HomebrewCask)
        .collect();
    let mas_apps: Vec<_> = result
        .updatable_apps
        .iter()
        .filter(|a| a.update_source == emerald_core::updater::UpdateSource::MacAppStore)
        .collect();
    let sparkle_apps: Vec<_> = result
        .updatable_apps
        .iter()
        .filter(|a| a.update_source == emerald_core::updater::UpdateSource::Sparkle)
        .collect();

    if !brew_apps.is_empty() {
        println!("\n🍺 Homebrew Cask Updates:");
        println!("{}", "─".repeat(60));
        for app in &brew_apps {
            let current = app.current_version.as_deref().unwrap_or("?");
            let latest = app.latest_version.as_deref().unwrap_or("?");
            println!("  📦 {} : {} → {}", app.name, current, latest);
        }
        println!("\n  💡 Run `emerald-core updates --update --brew` to update.");
    }

    if !mas_apps.is_empty() {
        println!("\n🏪 App Store-managed Apps:");
        println!("{}", "─".repeat(60));
        for app in &mas_apps {
            let current = app.current_version.as_deref().unwrap_or("unknown");
            println!("  📦 {} (installed v{})", app.name, current);
        }
        println!("\n  💡 Availability and installation remain in App Store Updates.");
        println!("     Run `emerald-core updates --update --mas` for the official UI handoff.");
    }

    if !sparkle_apps.is_empty() {
        println!("\n✨ Sparkle-capable Apps (check in-app for updates):");
        println!("{}", "─".repeat(60));
        for app in sparkle_apps.iter().take(30) {
            let version = app.current_version.as_deref().unwrap_or("?");
            println!("  📦 {} (v{})", app.name, version);
        }
        if sparkle_apps.len() > 30 {
            println!("  ... and {} more", sparkle_apps.len() - 30);
        }
        println!("\n  💡 Open each app and use its documented in-app update command.");
    }

    Ok(())
}

/// Cloud storage cleanup handler
pub(super) fn cmd_cloud(provider_filter: Option<String>, json: bool) -> Result<()> {
    let scanner = CloudScanner::new();

    println!("☁️  Scanning cloud storage...\n");
    let result = scanner.scan_all()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    if result.providers.is_empty() {
        println!("  No cloud storage providers detected on this Mac.");
        return Ok(());
    }

    // Optionally filter by provider name
    let providers: Vec<_> = if let Some(ref filter) = provider_filter {
        let filter_lower = filter.to_lowercase();
        result
            .providers
            .iter()
            .filter(|p| match filter_lower.as_str() {
                "icloud" => p.provider == emerald_core::cloud::CloudProvider::ICloudDrive,
                "gdrive" | "google" => {
                    p.provider == emerald_core::cloud::CloudProvider::GoogleDrive
                }
                "onedrive" => p.provider == emerald_core::cloud::CloudProvider::OneDrive,
                "dropbox" => p.provider == emerald_core::cloud::CloudProvider::Dropbox,
                _ => true,
            })
            .collect()
    } else {
        result.providers.iter().collect()
    };

    for summary in &providers {
        println!(
            "{} {} ({})",
            summary.provider.icon(),
            summary.provider.display_name(),
            summary.root_path.display()
        );
        println!("{}", "─".repeat(60));
        println!("  📁 Files:      {:>8}", summary.total_files);
        println!("  💾 Total size: {:>8}", format_bytes(summary.total_size));
        if summary.supports_direct_eviction {
            // iCloud: emerald-core can reclaim this space itself.
            if summary.evictable_files > 0 {
                println!(
                    "  ☁️  Evictable:  {:>8} ({} files, freed directly)",
                    format_bytes(summary.evictable_size),
                    summary.evictable_files
                );
            }
        } else if summary.reclaimable_files > 0 {
            // Vendor-managed (Google Drive / OneDrive / Dropbox): report the
            // recoverable size but make clear we cannot evict it ourselves,
            // and show the exact menu path the user should follow instead.
            println!(
                "  ♻️  Reclaimable:{:>8} ({} files, vendor app only)",
                format_bytes(summary.reclaimable_size),
                summary.reclaimable_files
            );
            println!("     ↳ {}", summary.provider.free_up_space_hint());
        }

        if !summary.large_files.is_empty() {
            println!("\n  📦 Large files (>50 MB): {}", summary.large_files.len());
            for f in summary.large_files.iter().take(5) {
                let name = f.path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
                println!("    📄 {} ({})", name, format_bytes(f.size));
            }
            if summary.large_files.len() > 5 {
                println!("    ... and {} more", summary.large_files.len() - 5);
            }
        }

        if !summary.old_files.is_empty() {
            println!("\n  📅 Old files (>6 months): {}", summary.old_files.len());
            for f in summary.old_files.iter().take(5) {
                let name = f.path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
                println!("    📄 {} ({} days old)", name, f.age_days);
            }
            if summary.old_files.len() > 5 {
                println!("    ... and {} more", summary.old_files.len() - 5);
            }
        }
        println!();
    }

    // Summary
    println!("☁️  Cloud Storage Summary");
    println!("{}", "━".repeat(60));
    println!("  Providers:      {}", providers.len());
    println!(
        "  Total size:     {}",
        format_bytes(result.total_cloud_size)
    );
    println!(
        "  Evictable:      {}",
        format_bytes(result.total_evictable_size)
    );
    println!("  Large files:    {}", result.total_large_files);
    println!("  Old files:      {}", result.total_old_files);
    println!("  Scan time:      {}ms", result.scan_duration_ms);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_preview_does_not_claim_unbound_permanent_policy() {
        assert_eq!(reset_apply_hint(), "permanently delete the ✓ tiers");
    }
}
