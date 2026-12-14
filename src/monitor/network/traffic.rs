use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::utils::CommandRunner;

/// A single `netstat -ib` sample for an interface.
///
/// NOTE: every counter here is a **cumulative lifetime total** (since the
/// interface came up), NOT a rate. To show throughput, sample twice and divide
/// the delta by the elapsed time — a single value is not Mbps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkTraffic {
    /// Interface name
    pub interface: String,
    /// Cumulative bytes received since the interface came up
    pub bytes_in: u64,
    /// Cumulative bytes sent since the interface came up
    pub bytes_out: u64,
    /// Cumulative packets received since the interface came up
    pub packets_in: u64,
    /// Cumulative packets sent since the interface came up
    pub packets_out: u64,
    /// Cumulative input errors
    pub errors_in: u64,
    /// Cumulative output errors
    pub errors_out: u64,
}

/// Get per-interface traffic statistics via `netstat -ib`.
pub(super) fn get_traffic_stats(runner: &dyn CommandRunner) -> Result<Vec<NetworkTraffic>> {
    debug!("Reading traffic stats from netstat");

    let output = runner
        .run("netstat", &["-ib"])
        .context("Failed to run netstat")?;

    let stdout = output.stdout_str();
    let mut stats: Vec<NetworkTraffic> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for line in stdout.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // Name Mtu Network Address Ipkts Ierrs Ibytes Opkts Oerrs Obytes
        if cols.len() >= 10 {
            let name = cols[0].to_string();
            // Skip duplicates (netstat shows link-level + inet rows)
            if !seen.insert(name.clone()) {
                continue;
            }
            // Skip loopback in traffic display
            if name == "lo0" {
                continue;
            }
            let packets_in = cols[4].parse::<u64>().unwrap_or(0);
            let errors_in = cols[5].parse::<u64>().unwrap_or(0);
            let bytes_in = cols[6].parse::<u64>().unwrap_or(0);
            let packets_out = cols[7].parse::<u64>().unwrap_or(0);
            let errors_out = cols[8].parse::<u64>().unwrap_or(0);
            let bytes_out = cols[9].parse::<u64>().unwrap_or(0);

            stats.push(NetworkTraffic {
                interface: name,
                bytes_in,
                bytes_out,
                packets_in,
                packets_out,
                errors_in,
                errors_out,
            });
        }
    }

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn get_traffic_stats_parses_netstat_and_skips_loopback() {
        // Header + 3 rows: loopback (skipped), en0 link, en0 inet (dup, skipped).
        let body = b"Name  Mtu   Network       Address            Ipkts Ierrs     Ibytes    Opkts Oerrs     Obytes  Coll
lo0   16384 <Link#1>                       1000     0      2000     1000     0      2000     0
en0   1500  <Link#5>    f4:d4:88:aa:bb:cc  5000     1    120000     4200     2     98000     0
en0   1500  192.168.1/24  192.168.1.42     5001     1    120100     4201     2     98100     0
";
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "netstat" && args == ["-ib"])
            .times(1)
            .named("netstat -ib")
            .returns(move |_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: body.to_vec(),
                    stderr: Vec::new(),
                })
            });

        let stats = get_traffic_stats(&mock).unwrap();
        assert_eq!(stats.len(), 1, "lo0 must be skipped, en0 dup dedup'd");
        assert_eq!(stats[0].interface, "en0");
        assert_eq!(stats[0].bytes_in, 120000);
        assert_eq!(stats[0].bytes_out, 98000);
        assert_eq!(stats[0].errors_in, 1);
        mock.verify_all_consumed();
    }
}
