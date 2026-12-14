//! System optimization commands — speed, startup, tips, schedule.

use anyhow::Result;

use emerald_core::{
    scheduler::SchedulerManager,
    speed::SpeedOptimizer,
    startup::{BrokenLoginItemsScanner, StartupManager},
    tips::TipsEngine,
};

use super::SpeedCommand;

pub(super) fn cmd_speed(command: SpeedCommand) -> Result<()> {
    let optimizer = SpeedOptimizer::new();

    match command {
        SpeedCommand::Optimize { json } => {
            // Run all optimizations
            println!("⚡ Running all speed optimizations...\n");
            let results = optimizer.optimize_all()?;

            if json {
                println!("{}", serde_json::to_string_pretty(&results)?);
            } else {
                for result in results {
                    if result.success {
                        println!("✅ {}: {}", result.task, result.message);
                    } else {
                        println!("❌ {}: {}", result.task, result.message);
                    }
                }
            }
        }
        SpeedCommand::Ram => {
            println!("💾 Freeing up RAM...\n");
            let result = optimizer.free_up_ram()?;

            if result.success {
                println!("✅ {}", result.message);
            } else {
                println!("❌ {}", result.message);
            }
        }
        SpeedCommand::Dns => {
            println!("🌐 Flushing DNS cache...\n");
            let result = optimizer.flush_dns_cache()?;

            if result.success {
                println!("✅ {}", result.message);
            } else {
                println!("❌ {}", result.message);
            }
        }
        SpeedCommand::Maintenance { period } => {
            println!("🔧 Running {period} maintenance scripts...\n");
            let result = optimizer.run_maintenance(&period)?;

            if result.success {
                println!("✅ {}", result.message);
            } else {
                println!("❌ {}", result.message);
            }
        }
        SpeedCommand::Spotlight => {
            println!("🔍 Reindexing Spotlight...\n");
            let result = optimizer.reindex_spotlight()?;

            if result.success {
                println!("✅ {}", result.message);
            } else {
                println!("❌ {}", result.message);
            }
        }
        SpeedCommand::Mail => {
            println!("📧 Speeding up Mail.app...\n");
            let result = optimizer.speed_up_mail()?;

            if result.success {
                println!("✅ {}", result.message);
            } else {
                println!("❌ {}", result.message);
            }
        }
        SpeedCommand::Disk => {
            println!("🔧 Repairing disk permissions...\n");
            let result = optimizer.repair_disk_permissions()?;

            if result.success {
                println!("✅ {}", result.message);
            } else {
                println!("❌ {}", result.message);
            }
        }
        SpeedCommand::Timemachine => {
            println!("⏰ Thinning Time Machine snapshots...\n");
            let result = optimizer.thin_time_machine_snapshots()?;

            if result.success {
                println!("✅ {}", result.message);
            } else {
                println!("❌ {}", result.message);
            }
        }
        SpeedCommand::Launchservices => {
            println!("🚀 Rebuilding Launch Services database...\n");
            let result = optimizer.rebuild_launch_services()?;

            if result.success {
                println!("✅ {}", result.message);
            } else {
                println!("❌ {}", result.message);
            }
        }
    }

    Ok(())
}

/// Startup command handler
pub(super) fn cmd_startup(
    list: bool,
    disable: Option<String>,
    delete: Option<String>,
    broken: bool,
) -> Result<()> {
    let manager = StartupManager::new();

    if broken {
        println!("⚙️  Scanning for broken login items...\n");
        let result = BrokenLoginItemsScanner::new().scan()?;

        if result.items.is_empty() {
            println!(
                "✨ No broken login items found ({} inspected).",
                result.total_scanned
            );
        } else {
            println!(
                "Found {} broken login item(s) of {} inspected:\n",
                result.items.len(),
                result.total_scanned
            );
            for item in &result.items {
                let status = if item.enabled { "enabled" } else { "disabled" };
                println!("  ⚠️  {} ({}, {})", item.name, item.item_type, status);
                if let Some(dev) = &item.developer {
                    println!("      Developer: {dev}");
                }
                println!("      Missing target: {}", item.missing_path.display());
                if let Some(src) = &item.source {
                    println!("      Remove via: {}", src.display());
                }
                println!();
            }
        }
        return Ok(());
    }

    if list {
        println!("⚙️  Scanning startup items...\n");
        let items = manager.list_startup_items()?;

        if items.is_empty() {
            println!("No startup items found.");
        } else {
            println!("Found {} startup items:\n", items.len());

            for item in items {
                let status = if item.enabled { "✓" } else { "✗" };
                println!("  {} {}", status, item.name);
                println!("    Type: {:?}", item.item_type);
                if !item.path.as_os_str().is_empty() {
                    println!("    Path: {}", item.path.display());
                }
                if let Some(program) = item.program {
                    println!("    Program: {program}");
                }
                println!();
            }
        }
        return Ok(());
    }

    if let Some(name) = disable {
        println!("🛑 Disabling startup item: {name}...");

        let items = manager.list_startup_items()?;
        let item = items
            .iter()
            .find(|i| i.name.to_lowercase().contains(&name.to_lowercase()))
            .ok_or_else(|| anyhow::anyhow!("Startup item not found: {name}"))?;

        manager.disable_item(item)?;
        println!("✅ Disabled {name}");
        return Ok(());
    }

    if let Some(name) = delete {
        println!("🗑️  Deleting startup item: {name}...");

        let items = manager.list_startup_items()?;
        let item = items
            .iter()
            .find(|i| i.name.to_lowercase().contains(&name.to_lowercase()))
            .ok_or_else(|| anyhow::anyhow!("Startup item not found: {name}"))?;

        manager.delete_item(item)?;
        println!("✅ Deleted {name}");
        return Ok(());
    }

    println!("Use --list to show all startup items, or --broken to find orphaned login items");
    Ok(())
}

pub(super) fn cmd_tips(json: bool) -> Result<()> {
    let engine = TipsEngine::new();

    println!("💡 Analyzing system for optimization tips...\n");
    let report = engine.generate_tips()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    // Health score
    let score_emoji = if report.health_score >= 80 {
        "🟢"
    } else if report.health_score >= 60 {
        "🟡"
    } else if report.health_score >= 40 {
        "🟠"
    } else {
        "🔴"
    };
    println!(
        "{} System Health Score: {}/100\n",
        score_emoji, report.health_score
    );

    if report.tips.is_empty() {
        println!("✅ Your system is in great shape! No optimization needed.");
        return Ok(());
    }

    println!("📋 Optimization Tips ({}):", report.tips.len());
    println!("─────────────────────────────────────────────");

    for (i, tip) in report.tips.iter().enumerate() {
        println!(
            "\n  {}  {} [{}] {}",
            tip.priority.icon(),
            tip.category,
            tip.priority,
            tip.title
        );
        println!("     {}", tip.description);
        if !tip.action.starts_with("Consider") && !tip.action.starts_with("Open") {
            println!("     → Run: {}", tip.action);
        } else {
            println!("     → {}", tip.action);
        }

        if i < report.tips.len() - 1 {
            println!();
        }
    }

    println!("\n─────────────────────────────────────────────");

    // Count by priority
    let critical = report
        .tips
        .iter()
        .filter(|t| t.priority == emerald_core::tips::TipPriority::Critical)
        .count();
    let high = report
        .tips
        .iter()
        .filter(|t| t.priority == emerald_core::tips::TipPriority::High)
        .count();

    if critical > 0 {
        println!("🚨 {critical} critical issue(s) need immediate attention");
    }
    if high > 0 {
        println!("⚠️  {high} high-priority recommendation(s)");
    }

    Ok(())
}

/// Schedule command handler
pub(super) fn cmd_schedule(
    enable: Option<String>,
    disable: bool,
    _status: bool,
    hour: u8,
    minute: u8,
    json: bool,
) -> Result<()> {
    use emerald_core::config::AutoCleanupSchedule;

    let manager = SchedulerManager::new();

    if disable {
        manager.disable()?;
        if json {
            println!(r#"{{"action":"disabled","success":true}}"#);
        } else {
            println!("⏹️  Cleanup schedule disabled.");
        }
        return Ok(());
    }

    if let Some(interval) = enable {
        let schedule = match interval.to_lowercase().as_str() {
            "daily" => AutoCleanupSchedule::Daily,
            "weekly" => AutoCleanupSchedule::Weekly,
            "monthly" => AutoCleanupSchedule::Monthly,
            _ => {
                anyhow::bail!("Invalid schedule: '{interval}'. Use: daily, weekly, monthly");
            }
        };

        manager.enable(&schedule, hour, minute)?;

        if json {
            println!(
                r#"{{"action":"enabled","schedule":"{}","hour":{},"minute":{}}}"#,
                interval.to_lowercase(),
                hour,
                minute
            );
        } else {
            println!("✅ Cleanup schedule enabled:");
            println!("   Interval:  {}", interval.to_lowercase());
            println!("   Time:      {hour:02}:{minute:02}");
            println!("   Plist:     {}", manager.plist_path().display());
        }
        return Ok(());
    }

    // Default: show status
    let sched_status = manager.status();

    if json {
        println!("{}", serde_json::to_string_pretty(&sched_status)?);
    } else {
        println!("📅 Scheduler Status");
        println!("{}", "━".repeat(40));
        println!("  {sched_status}");
        println!("  Plist:  {}", sched_status.plist_path.display());
        if sched_status.enabled {
            println!("  Loaded: ✅");
        }
    }

    Ok(())
}
