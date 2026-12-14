//! System monitoring commands — status, top, battery, devices, network, realtime.

use anyhow::Result;

use emerald_core::{
    monitor::{devices::DeviceType, BatteryMonitor, DeviceMonitor, Monitor, NetworkMonitor},
    protection::RealtimeProtection,
    utils::format_bytes,
};

/// Status command handler
pub(super) async fn cmd_status(watch: bool, json: bool) -> Result<()> {
    let mut monitor = Monitor::new();

    loop {
        let info = monitor.system_info();

        if json {
            println!("{}", serde_json::to_string_pretty(&info)?);
        } else {
            // Clear screen for watch mode
            if watch {
                print!("\x1B[2J\x1B[1;1H");
            }

            println!("💻 System Status - {} ({})", info.hostname, info.os_version);
            println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");

            // CPU
            let cpu_bar = create_bar(info.cpu_usage as f64, 100.0, 20);
            println!("🔲 CPU:    [{}] {:.1}%", cpu_bar, info.cpu_usage);

            // Memory
            let mem_percent = info.memory_usage_percent();
            let mem_bar = create_bar(mem_percent as f64, 100.0, 20);
            println!(
                "💾 Memory: [{}] {} / {}",
                mem_bar,
                format_bytes(info.memory_used),
                format_bytes(info.memory_total)
            );

            // Disk
            let disk_percent = info.disk_usage_percent();
            let disk_bar = create_bar(disk_percent as f64, 100.0, 20);
            println!(
                "💿 Disk:   [{}] {} / {}",
                disk_bar,
                format_bytes(info.disk_used),
                format_bytes(info.disk_total)
            );

            // Battery (if available)
            if let Some(battery) = info.battery_percentage {
                let charging = if info.battery_charging.unwrap_or(false) {
                    "⚡"
                } else {
                    ""
                };
                let battery_bar = create_bar(battery as f64, 100.0, 20);
                println!("🔋 Battery:[{battery_bar}] {battery:.0}% {charging}");
            }

            println!("\n⏱️  Uptime: {}", info.human_readable_uptime());

            // Warnings
            if info.is_memory_critical() {
                println!("\n⚠️  Warning: Memory usage is high!");
            }
            if info.is_disk_critical() {
                println!("⚠️  Warning: Disk space is low!");
            }
        }

        if !watch {
            break;
        }

        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }

    Ok(())
}

/// Top processes command handler
pub(super) async fn cmd_top(
    count: usize,
    sort_by_memory: bool,
    sort_by_network: bool,
) -> Result<()> {
    let mut monitor = Monitor::new();
    // Double-sample so per-process CPU% is real (a single refresh reports 0.0%).
    monitor.processes().refresh_cpu();

    // Only spend the nettop subprocess budget when the user actually
    // asked for network sorting — CPU/Memory paths stay zero-cost.
    if sort_by_network {
        if let Err(e) = monitor.processes().refresh_network_stats() {
            tracing::warn!("network attribution unavailable: {e}");
            eprintln!("⚠️  nettop failed: {e} — falling back to CPU sort");
        }
    }

    let (processes, sort_label) = if sort_by_network {
        (monitor.processes().top_network_processes(count), "Network")
    } else if sort_by_memory {
        (monitor.processes().top_memory_processes(count), "Memory")
    } else {
        (monitor.processes().top_cpu_processes(count), "CPU")
    };

    println!("📊 Top {count} Processes by {sort_label}");
    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    if sort_by_network {
        println!("{:>6} {:>12} {:>12} Name", "PID", "Net In", "Net Out");
    } else {
        println!("{:>6} {:>8} {:>10} Name", "PID", "CPU %", "Memory");
    }
    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");

    for proc in processes {
        if sort_by_network {
            println!(
                "{:>6} {:>12} {:>12} {}",
                proc.pid,
                format_bytes(proc.network_bytes_in),
                format_bytes(proc.network_bytes_out),
                proc.name
            );
        } else {
            println!(
                "{:>6} {:>7.1}% {:>10} {}",
                proc.pid,
                proc.cpu_usage,
                format_bytes(proc.memory_usage),
                proc.name
            );
        }
    }

    Ok(())
}

/// Create a simple text progress bar
fn create_bar(value: f64, max: f64, width: usize) -> String {
    let percentage = (value / max).min(1.0);
    let filled = (percentage * width as f64) as usize;
    let empty = width - filled;

    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

/// Battery command handler
pub(super) async fn cmd_battery(json: bool) -> Result<()> {
    let monitor = BatteryMonitor::new();

    println!("🔋 Reading battery information...\n");
    let info = monitor.get_battery_info()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&info)?);
        return Ok(());
    }

    if !info.available {
        println!("ℹ️  No battery detected (desktop Mac).");
        return Ok(());
    }

    println!("🔋 Battery Status");
    println!("─────────────────────────────────────");
    println!("  Charge:       {:.0}%", info.charge_percent);
    println!(
        "  Health:       {}",
        info.health_percent
            .map_or("N/A".to_string(), |h| format!("{h:.0}%"))
    );
    println!("  Rating:       {}", info.health_rating);
    println!(
        "  Cycle Count:  {} / {}",
        info.cycle_count, info.max_cycle_count
    );
    println!(
        "  Capacity:     {} / {} mAh",
        info.max_capacity, info.design_capacity
    );

    if let Some(temp) = info.temperature_celsius {
        println!("  Temperature:  {temp:.1}°C");
    }

    println!("  Condition:    {}", info.condition);
    println!(
        "  Power:        {}",
        if info.is_plugged_in {
            "AC Power"
        } else {
            "Battery"
        }
    );

    if info.is_charging {
        println!("  Status:       ⚡ Charging");
    } else if let Some(minutes) = info.time_remaining_minutes {
        if minutes > 0 {
            let hours = minutes / 60;
            let mins = minutes % 60;
            println!("  Remaining:    {hours}h {mins}m");
        }
    }

    println!("─────────────────────────────────────");

    // Health advice
    match info.health_rating {
        emerald_core::monitor::battery::BatteryHealthRating::Excellent => {
            println!("\n✅ Battery is in excellent condition.");
        }
        emerald_core::monitor::battery::BatteryHealthRating::Good => {
            println!("\n👍 Battery is in good condition.");
        }
        emerald_core::monitor::battery::BatteryHealthRating::Fair => {
            println!("\n⚠️  Battery health is declining. Consider");
            println!("    optimizing charging habits (keep 20–80%).");
        }
        emerald_core::monitor::battery::BatteryHealthRating::Poor => {
            println!("\n🔴 Battery health is poor. Consider replacement.");
        }
        emerald_core::monitor::battery::BatteryHealthRating::ServiceRecommended => {
            println!("\n⚠️  macOS recommends battery service.");
            println!("    Visit an Apple Store or authorized service provider.");
        }
    }

    Ok(())
}

/// Devices command handler
pub(super) fn cmd_devices(json: bool) -> Result<()> {
    let monitor = DeviceMonitor::new();

    println!("🔌 Scanning connected devices...\n");
    let summary = monitor.get_connected_devices()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
        return Ok(());
    }

    if summary.devices.is_empty() {
        println!("ℹ️  No external devices detected.");
        return Ok(());
    }

    println!("🔌 Connected Devices ({})", summary.devices.len());
    println!("─────────────────────────────────────────────");

    // Group: storage devices first, then peripherals
    let storage_devices: Vec<_> = summary
        .devices
        .iter()
        .filter(|d| {
            matches!(
                d.device_type,
                DeviceType::UsbStorage | DeviceType::ExternalDisk | DeviceType::DiskImage
            )
        })
        .collect();

    let peripherals: Vec<_> = summary
        .devices
        .iter()
        .filter(|d| d.device_type == DeviceType::UsbPeripheral)
        .collect();

    if !storage_devices.is_empty() {
        println!("\n💾 Storage Devices ({})", storage_devices.len());
        for device in &storage_devices {
            println!("  {} {}", device.device_type.emoji(), device.name);
            if let Some(ref mp) = device.mount_point {
                println!("    Mount: {mp}");
            }
            if let Some(ref fs) = device.file_system {
                println!("    FS:    {fs}");
            }
            if let (Some(capacity), Some(used)) = (device.capacity_bytes, device.used_bytes) {
                let cap_gb = capacity as f64 / 1_073_741_824.0;
                let used_gb = used as f64 / 1_073_741_824.0;
                let pct = if capacity > 0 {
                    (used as f64 / capacity as f64) * 100.0
                } else {
                    0.0
                };
                println!("    Usage: {used_gb:.1} GB / {cap_gb:.1} GB ({pct:.0}%)");
            }
            if let Some(ref vendor) = device.vendor {
                println!("    Vendor: {vendor}");
            }
            if device.ejectable {
                println!("    ⏏️  Ejectable");
            }
            println!();
        }
    }

    if !peripherals.is_empty() {
        println!("🔌 USB Peripherals ({})", peripherals.len());
        for device in &peripherals {
            print!("  {} {}", device.device_type.emoji(), device.name);
            if let Some(ref vendor) = device.vendor {
                print!(" ({vendor})");
            }
            println!();
        }
        println!();
    }

    // Summary line
    println!("─────────────────────────────────────────────");
    if summary.total_external_capacity > 0 {
        let total_gb = summary.total_external_capacity as f64 / 1_073_741_824.0;
        let used_gb = summary.total_external_used as f64 / 1_073_741_824.0;
        println!("📊 Total External Storage: {total_gb:.1} GB ({used_gb:.1} GB used)");
    }
    println!(
        "📱 {} storage, {} peripherals, {} external disks, {} images",
        summary.usb_storage_count,
        summary.usb_peripheral_count,
        summary.external_disk_count,
        summary.disk_image_count
    );

    Ok(())
}

/// Network command handler
pub(super) fn cmd_network(_status: bool, speed_test: bool, json: bool) -> Result<()> {
    let monitor = NetworkMonitor::new();

    if speed_test {
        println!("📶 Running network speed test...\n");
        let result = monitor.speed_test();

        if json {
            println!("{}", serde_json::to_string_pretty(&result)?);
            return Ok(());
        }

        if result.success {
            println!("⬇️  Download Speed: {}", result.download_display);
            if let Some(latency) = result.latency_ms {
                println!("📡 Latency:        {latency} ms");
            }
            println!("⏱️  Test Duration:   {:.1}s", result.duration_secs);
        } else {
            println!(
                "❌ Speed test failed: {}",
                result.error.as_deref().unwrap_or("Unknown error")
            );
        }
        return Ok(());
    }

    // Default: show status
    println!("📶 Scanning network...\n");
    let net_status = monitor.get_status()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&net_status)?);
        return Ok(());
    }

    // -- Interfaces --
    println!("🔌 Network Interfaces:");
    println!("{}", "─".repeat(60));
    for iface in &net_status.interfaces {
        if iface.interface_type == emerald_core::monitor::network::InterfaceType::Loopback {
            continue;
        }
        let status_icon = if iface.is_active { "🟢" } else { "⚪" };
        let ip = iface.ipv4.as_deref().unwrap_or("—");
        println!(
            "  {} {} {} ({}): {}",
            status_icon,
            iface.interface_type.icon(),
            iface.display_name,
            iface.name,
            ip
        );
    }

    // -- Connection info --
    println!("\n🌐 Connection:");
    println!("{}", "─".repeat(60));
    if let Some(ref gateway) = net_status.gateway {
        println!("  Gateway:    {gateway}");
    }
    if !net_status.dns_servers.is_empty() {
        println!("  DNS:        {}", net_status.dns_servers.join(", "));
    }
    if let Some(ref ip) = net_status.public_ip {
        println!("  Public IP:  {ip}");
    }
    println!(
        "  Internet:   {}",
        if net_status.internet_reachable {
            "✅ Reachable"
        } else {
            "❌ Unreachable"
        }
    );

    // -- Traffic --
    if !net_status.traffic.is_empty() {
        println!("\n📊 Traffic Statistics:");
        println!("{}", "─".repeat(60));
        for t in &net_status.traffic {
            println!(
                "  {}: ⬇ {} / ⬆ {}",
                t.interface,
                format_bytes(t.bytes_in),
                format_bytes(t.bytes_out)
            );
        }
    }

    // -- Quality --
    println!("\n🏆 Connection Quality:");
    println!("{}", "─".repeat(60));
    println!(
        "  {} {} — Score: {}/100",
        net_status.quality_rating.icon(),
        net_status.quality_rating.display_name(),
        net_status.quality_score,
    );

    Ok(())
}

/// Real-time protection command handler
pub(super) async fn cmd_realtime(duration: u64, json: bool) -> Result<()> {
    use emerald_core::protection::RealTimeEvent;

    let (mut monitor, rx) = RealtimeProtection::new();
    monitor.start()?;

    if !json {
        println!("🛡️  Real-time Protection Active");
        println!("{}", "━".repeat(50));
        let stats = monitor.stats();
        for path in &stats.watched_paths {
            println!("  👁  Watching: {}", path.display());
        }
        println!("{}", "━".repeat(50));
        println!("  Press Ctrl+C to stop\n");
    }

    let deadline = if duration > 0 {
        Some(std::time::Instant::now() + std::time::Duration::from_secs(duration))
    } else {
        None
    };

    loop {
        // Check deadline
        if let Some(end) = deadline {
            if std::time::Instant::now() >= end {
                break;
            }
        }

        // Non-blocking receive with timeout
        match rx.recv_timeout(std::time::Duration::from_millis(500)) {
            Ok(event) => match event {
                RealTimeEvent::ThreatDetected(threat) => {
                    if json {
                        println!("{}", serde_json::to_string(&threat)?);
                    } else {
                        println!(
                            "  🔴 THREAT: {} — {} [{}]",
                            threat.threat_name,
                            threat.path.display(),
                            threat.severity
                        );
                    }
                }
                RealTimeEvent::FileClean(path) => {
                    if !json {
                        tracing::debug!("  ✅ Clean: {}", path.display());
                    }
                }
                RealTimeEvent::Error(e) => {
                    if !json {
                        eprintln!("  ⚠️  Error: {e}");
                    }
                }
                RealTimeEvent::ThreatQuarantined {
                    ref threat,
                    ref quarantine_path,
                } => {
                    if json {
                        println!(
                            "{{\"event\":\"quarantined\",\"threat\":\"{}\",\"path\":\"{}\"}}",
                            threat.threat_name, quarantine_path
                        );
                    } else {
                        println!(
                            "  🟣 QUARANTINED: {} → {}",
                            threat.threat_name, quarantine_path
                        );
                    }
                }
                RealTimeEvent::RateLimited(path) => {
                    tracing::debug!("  ⏳ Rate limited: {}", path.display());
                }
                RealTimeEvent::PermissionLost => {
                    if !json {
                        eprintln!("  ⚠️  Protection permission is unavailable");
                    }
                }
                RealTimeEvent::Started | RealTimeEvent::Stopped => {}
            },
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let stats = monitor.stats();
    monitor.stop();

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "events_received": stats.events_received,
                "files_scanned": stats.files_scanned,
                "threats_detected": stats.threats_detected,
                "threats_quarantined": stats.threats_quarantined,
                "events_rate_limited": stats.events_rate_limited,
                "events_debounced": stats.events_debounced,
                "scan_errors": stats.scan_errors,
                "uptime_seconds": stats.uptime.as_secs(),
            }))?
        );
    } else {
        println!("\n{}", "━".repeat(50));
        println!("  📊 Session Summary");
        println!("  Events:     {}", stats.events_received);
        println!("  Scanned:    {}", stats.files_scanned);
        println!("  Threats:    {}", stats.threats_detected);
        println!("  Quarantined:{}", stats.threats_quarantined);
        println!("  Rate-limit: {}", stats.events_rate_limited);
        println!("  Debounced:  {}", stats.events_debounced);
        println!("  Errors:     {}", stats.scan_errors);
        println!(
            "  Uptime:     {}",
            emerald_core::utils::format_duration(stats.uptime)
        );
    }

    Ok(())
}
