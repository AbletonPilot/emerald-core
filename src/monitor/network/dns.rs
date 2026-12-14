use anyhow::{Context, Result};

use crate::utils::CommandRunner;

/// Get configured DNS servers from `scutil --dns`.
pub(super) fn get_dns_servers(runner: &dyn CommandRunner) -> Result<Vec<String>> {
    let output = runner
        .run("scutil", &["--dns"])
        .context("Failed to run scutil")?;

    let stdout = output.stdout_str();
    let mut servers = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("nameserver[") {
            // "nameserver[0] : 8.8.8.8"
            if let Some(ip) = rest.split(':').nth(1) {
                let ip = ip.trim().to_string();
                if seen.insert(ip.clone()) {
                    servers.push(ip);
                }
            }
        }
    }

    Ok(servers)
}

/// Get default gateway from `route get default`.
pub(super) fn get_default_gateway(runner: &dyn CommandRunner) -> Option<String> {
    let output = runner.run("route", &["get", "default"]).ok()?;

    let stdout = output.stdout_str();
    stdout
        .lines()
        .find(|l| l.contains("gateway:"))
        .and_then(|l| l.split(':').nth(1))
        .map(|s| s.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    fn ok(stdout: &[u8]) -> CommandOutput {
        CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: stdout.to_vec(),
            stderr: Vec::new(),
        }
    }

    #[test]
    fn get_dns_servers_parses_scutil_output_and_dedups() {
        let body = b"DNS configuration\n\n\
resolver #1\n  search domain[0] : local\n  nameserver[0] : 8.8.8.8\n  nameserver[1] : 1.1.1.1\n\n\
resolver #2\n  nameserver[0] : 8.8.8.8\n  nameserver[1] : 9.9.9.9\n";
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "scutil" && args == ["--dns"])
            .times(1)
            .named("scutil --dns")
            .returns(move |_, _| Ok(ok(body)));

        let servers = get_dns_servers(&mock).unwrap();
        assert_eq!(servers, vec!["8.8.8.8", "1.1.1.1", "9.9.9.9"]);
        mock.verify_all_consumed();
    }

    #[test]
    fn get_default_gateway_extracts_ip() {
        let body = b"   route to: default\n\
destination: default\n       gateway: 192.168.1.1\n  interface: en0\n";
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "route" && args == ["get", "default"])
            .times(1)
            .returns(move |_, _| Ok(ok(body)));

        let gw = get_default_gateway(&mock).unwrap();
        assert_eq!(gw, "192.168.1.1");
        mock.verify_all_consumed();
    }

    #[test]
    fn get_default_gateway_returns_none_when_runner_errors() {
        let mock = MockRunner::new();
        mock.expect(|_, _| true).returns(|_, _| {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "route missing",
            ))
        });

        assert!(get_default_gateway(&mock).is_none());
    }
}
