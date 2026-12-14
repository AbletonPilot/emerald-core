use std::time::Instant;

use serde::{Deserialize, Serialize};
use tracing::info;

use super::format_speed;
use crate::utils::CommandRunner;

/// Speed test result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedTestResult {
    /// Download speed in bytes per second
    pub download_bps: u64,
    /// Download speed formatted (e.g. "45.2 Mbps")
    pub download_display: String,
    /// Latency to test server in milliseconds
    pub latency_ms: Option<u64>,
    /// Test duration
    pub duration_secs: f64,
    /// Whether the test completed successfully
    pub success: bool,
    /// Error message if test failed
    pub error: Option<String>,
}

/// Run a basic download speed test.
///
/// Downloads a small payload from Apple's captive portal detection endpoint
/// and measures throughput. This avoids external dependencies while giving
/// a reasonable estimate.
pub(super) fn speed_test(runner: &dyn CommandRunner) -> SpeedTestResult {
    info!("Running network speed test");

    // Use curl to download a known file and measure speed.
    // Try multiple endpoints in case one is blocked (e.g. China/Iran).
    const SPEED_TEST_URLS: &[&str] = &[
        "https://captive.apple.com/hotspot-detect.html",
        "https://1.1.1.1/cdn-cgi/trace",
        "https://www.gstatic.com/generate_204",
    ];

    let start = Instant::now();

    let result = SPEED_TEST_URLS
        .iter()
        .find_map(|url| {
            runner
                .run(
                    "curl",
                    &[
                        "-o",
                        "/dev/null",
                        "-w",
                        "%{speed_download} %{time_total} %{http_code}",
                        "-s",
                        "-m",
                        "10",
                        url,
                    ],
                )
                .ok()
                .filter(|o| o.success)
        })
        .map_or_else(
            || {
                runner.run(
                    "curl",
                    &[
                        "-o",
                        "/dev/null",
                        "-w",
                        "%{speed_download} %{time_total} %{http_code}",
                        "-s",
                        "-m",
                        "10",
                        SPEED_TEST_URLS[0],
                    ],
                )
            },
            Ok::<_, std::io::Error>,
        );

    match result {
        Ok(output) if output.success => {
            let stdout = output.stdout_str();
            let parts: Vec<&str> = stdout.split_whitespace().collect();

            if parts.len() >= 2 {
                // speed_download is bytes/sec
                let speed_bps = parts[0].parse::<f64>().unwrap_or(0.0) as u64;
                let duration = parts[1].parse::<f64>().unwrap_or(0.0);

                // For a better estimate, also try a larger file
                let (final_speed, final_duration) =
                    speed_test_large(runner).unwrap_or((speed_bps, duration));

                SpeedTestResult {
                    download_bps: final_speed,
                    download_display: format_speed(final_speed),
                    latency_ms: measure_latency(runner),
                    duration_secs: final_duration,
                    success: true,
                    error: None,
                }
            } else {
                let elapsed = start.elapsed().as_secs_f64();
                SpeedTestResult {
                    download_bps: 0,
                    download_display: "N/A".to_string(),
                    latency_ms: None,
                    duration_secs: elapsed,
                    success: false,
                    error: Some("Failed to parse curl output".to_string()),
                }
            }
        }
        Ok(output) => {
            let stderr = output.stderr_str();
            SpeedTestResult {
                download_bps: 0,
                download_display: "N/A".to_string(),
                latency_ms: None,
                duration_secs: start.elapsed().as_secs_f64(),
                success: false,
                error: Some(format!("curl failed: {}", stderr.trim())),
            }
        }
        Err(e) => SpeedTestResult {
            download_bps: 0,
            download_display: "N/A".to_string(),
            latency_ms: None,
            duration_secs: start.elapsed().as_secs_f64(),
            success: false,
            error: Some(format!("Failed to run curl: {e}")),
        },
    }
}

/// Attempt a larger download for more accurate speed measurement.
pub(super) fn speed_test_large(runner: &dyn CommandRunner) -> Option<(u64, f64)> {
    // Use Apple's software update catalog (larger payload)
    let output = runner
        .run(
            "curl",
            &[
                "-o",
                "/dev/null",
                "-w",
                "%{speed_download} %{time_total} %{http_code}",
                "-s",
                "-m",
                "15",
                // Cloudflare's speed endpoint returns exactly `bytes` of payload
                // — a real bandwidth sample. The previous URL was a dead 2019
                // Apple CDN package that 403'd, so curl "succeeded" on the tiny
                // error page and the test reported ~1 Kbps.
                "https://speed.cloudflare.com/__down?bytes=10000000",
            ],
        )
        .ok()?;

    if !output.success {
        return None;
    }

    let stdout = output.stdout_str();
    let parts: Vec<&str> = stdout.split_whitespace().collect();
    if parts.len() >= 3 {
        let speed = parts[0].parse::<f64>().ok()? as u64;
        let duration = parts[1].parse::<f64>().ok()?;
        let http_code = parts[2].parse::<u32>().ok()?;
        // Require a real 200 with a non-trivial transfer — reject error pages.
        if http_code == 200 && speed > 0 && duration > 0.1 {
            return Some((speed, duration));
        }
    }
    None
}

/// Measure latency to a well-known host via ping.
pub(super) fn measure_latency(runner: &dyn CommandRunner) -> Option<u64> {
    let output = runner
        .run("ping", &["-c", "3", "-t", "5", "8.8.8.8"])
        .ok()?;

    let stdout = output.stdout_str();
    // Parse "round-trip min/avg/max/stddev = 12.345/13.456/14.567/0.890 ms"
    stdout
        .lines()
        .find(|l| l.contains("round-trip"))
        .and_then(|l| {
            l.split('=')
                .nth(1)?
                .trim()
                .split('/')
                .nth(1) // avg
                .and_then(|s| s.trim().parse::<f64>().ok())
                .map(|ms| ms as u64)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn measure_latency_extracts_avg_from_ping_summary() {
        let body = b"PING 8.8.8.8 (8.8.8.8): 56 data bytes
64 bytes from 8.8.8.8: icmp_seq=0 ttl=117 time=12.5 ms
--- 8.8.8.8 ping statistics ---
3 packets transmitted, 3 packets received, 0.0% packet loss
round-trip min/avg/max/stddev = 12.345/13.456/14.567/0.890 ms
";
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "ping" && args == ["-c", "3", "-t", "5", "8.8.8.8"])
            .times(1)
            .named("ping")
            .returns(move |_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: body.to_vec(),
                    stderr: Vec::new(),
                })
            });

        // avg = 13.456 ms → truncated to u64 = 13
        assert_eq!(measure_latency(&mock), Some(13));
        mock.verify_all_consumed();
    }

    #[test]
    fn measure_latency_returns_none_on_missing_summary_line() {
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "ping")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    // 100% packet loss — no round-trip line.
                    stdout: b"3 packets transmitted, 0 packets received, 100.0% packet loss\n"
                        .to_vec(),
                    stderr: Vec::new(),
                })
            });

        assert!(measure_latency(&mock).is_none());
    }

    #[test]
    fn speed_test_large_returns_none_when_output_has_no_reasonable_duration() {
        // curl success but duration too small → method rejects as unreliable.
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "curl")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    // http 200, real speed, but duration too small to trust.
                    stdout: b"15625000 0.05 200\n".to_vec(),
                    stderr: Vec::new(),
                })
            });

        assert!(speed_test_large(&mock).is_none());
    }

    #[test]
    fn speed_test_large_rejects_non_200_error_page() {
        // The old dead URL 403'd; curl "succeeds" on the tiny error body and
        // would otherwise report its trickle as the bandwidth. Reject non-200.
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "curl")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: b"161 0.20 403\n".to_vec(),
                    stderr: Vec::new(),
                })
            });
        assert!(speed_test_large(&mock).is_none());
    }

    #[test]
    fn speed_test_large_parses_reasonable_measurement() {
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "curl")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: b"15625000 0.134 200\n".to_vec(),
                    stderr: Vec::new(),
                })
            });

        let (speed, duration) = speed_test_large(&mock).expect("parsed");
        assert_eq!(speed, 15_625_000);
        assert!((duration - 0.134).abs() < 0.001);
    }
}
