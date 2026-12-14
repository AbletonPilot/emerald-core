use std::fmt;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::utils::CommandRunner;

/// A single network interface
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkInterface {
    /// Interface name (e.g. "en0")
    pub name: String,
    /// Human-readable display name (e.g. "Wi-Fi", "Ethernet")
    pub display_name: String,
    /// Interface type
    pub interface_type: InterfaceType,
    /// Whether the interface is currently up
    pub is_active: bool,
    /// IPv4 address (if any)
    pub ipv4: Option<String>,
    /// IPv6 address (if any)
    pub ipv6: Option<String>,
    /// MAC address
    pub mac_address: Option<String>,
}

/// Network interface type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterfaceType {
    WiFi,
    Ethernet,
    Loopback,
    Bridge,
    VPN,
    Other,
}

impl InterfaceType {
    pub fn icon(&self) -> &'static str {
        match self {
            Self::WiFi => "📶",
            Self::Ethernet => "🔌",
            Self::Loopback => "🔄",
            Self::Bridge => "🌉",
            Self::VPN => "🔒",
            Self::Other => "🌐",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::WiFi => "Wi-Fi",
            Self::Ethernet => "Ethernet",
            Self::Loopback => "Loopback",
            Self::Bridge => "Bridge",
            Self::VPN => "VPN",
            Self::Other => "Other",
        }
    }
}

impl fmt::Display for InterfaceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Classify interface name to type
pub(super) fn classify_interface(name: &str) -> InterfaceType {
    match name {
        "lo0" => InterfaceType::Loopback,
        n if n.starts_with("en0") => InterfaceType::WiFi,
        n if n.starts_with("en") => InterfaceType::Ethernet,
        n if n.starts_with("bridge") => InterfaceType::Bridge,
        n if n.starts_with("utun") || n.starts_with("ipsec") => InterfaceType::VPN,
        _ => InterfaceType::Other,
    }
}

/// Scan all network interfaces via `ifconfig`.
pub(super) fn get_interfaces(runner: &dyn CommandRunner) -> Result<Vec<NetworkInterface>> {
    debug!("Scanning network interfaces");

    let output = runner
        .run("ifconfig", &[])
        .context("Failed to run ifconfig")?;

    let stdout = output.stdout_str();
    let mut interfaces = Vec::new();
    let mut current: Option<NetworkInterface> = None;

    for line in stdout.lines() {
        // New interface block: "en0: flags=..."
        if !line.starts_with('\t') && !line.starts_with(' ') && line.contains(": flags=") {
            if let Some(iface) = current.take() {
                interfaces.push(iface);
            }
            let name = line.split(':').next().unwrap_or("").to_string();
            let is_active = line.contains("status: active") || line.contains("<UP,");
            let interface_type = classify_interface(&name);
            let display_name = interface_type.display_name().to_string();

            current = Some(NetworkInterface {
                name,
                display_name,
                interface_type,
                is_active,
                ipv4: None,
                ipv6: None,
                mac_address: None,
            });
        } else if let Some(ref mut iface) = current {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("inet ") {
                // IPv4 line: "inet 192.168.1.5 netmask ..."
                iface.ipv4 = rest.split_whitespace().next().map(|s| s.to_string());
            } else if let Some(rest) = trimmed.strip_prefix("inet6 ") {
                // Only take the first non-link-local IPv6
                if iface.ipv6.is_none() {
                    let addr = rest.split_whitespace().next().unwrap_or("");
                    // Strip %interface suffix
                    let addr = addr.split('%').next().unwrap_or(addr);
                    iface.ipv6 = Some(addr.to_string());
                }
            } else if let Some(rest) = trimmed.strip_prefix("ether ") {
                iface.mac_address = Some(rest.trim().to_string());
            } else if trimmed.contains("status: active") {
                iface.is_active = true;
            } else if trimmed.contains("status: inactive") {
                iface.is_active = false;
            }
        }
    }
    if let Some(iface) = current.take() {
        interfaces.push(iface);
    }

    Ok(interfaces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn get_interfaces_parses_ifconfig_full() {
        // Two interfaces: loopback + en0 (Wi-Fi) with ipv4/ipv6/ether.
        let body = b"lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384
\tinet6 ::1 prefixlen 128
\tinet 127.0.0.1 netmask 0xff000000
en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tether f4:d4:88:aa:bb:cc
\tinet6 fe80::cafe:babe%en0 prefixlen 64 scopeid 0x5
\tinet 192.168.1.42 netmask 0xffffff00 broadcast 192.168.1.255
\tstatus: active
";
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "ifconfig" && args.is_empty())
            .times(1)
            .named("ifconfig")
            .returns(move |_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: body.to_vec(),
                    stderr: Vec::new(),
                })
            });

        let ifaces = get_interfaces(&mock).unwrap();
        let en0 = ifaces.iter().find(|i| i.name == "en0").expect("en0");
        assert_eq!(en0.interface_type, InterfaceType::WiFi);
        assert!(en0.is_active);
        assert_eq!(en0.ipv4.as_deref(), Some("192.168.1.42"));
        assert_eq!(en0.ipv6.as_deref(), Some("fe80::cafe:babe"));
        assert_eq!(en0.mac_address.as_deref(), Some("f4:d4:88:aa:bb:cc"));

        let lo = ifaces.iter().find(|i| i.name == "lo0").expect("lo0");
        assert_eq!(lo.interface_type, InterfaceType::Loopback);
        mock.verify_all_consumed();
    }

    #[test]
    fn get_interfaces_surfaces_ifconfig_failure() {
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "ifconfig")
            .times(1)
            .returns(|_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "ifconfig missing",
                ))
            });

        assert!(get_interfaces(&mock).is_err());
    }
}
