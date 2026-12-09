use std::net::SocketAddr;
use std::time::{Duration, Instant};

use tokio::net::TcpStream;

use crate::error::{Error, Result};
use crate::generated::hosts::{
    BROKER_HOSTS, EX_HOSTS, ICFQS_HOSTS, MAC_EX_HOSTS, MAC_HOSTS, MAIN_HOSTS,
};

/// One built-in TDX quote server entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostInfo {
    pub name: String,
    pub ip: String,
    pub port: u16,
}

impl HostInfo {
    /// Returns the `host:port` address, bracketing IPv6 literals.
    pub fn address(&self) -> String {
        if self.ip.contains(':') {
            format!("[{}]:{}", self.ip, self.port)
        } else {
            format!("{}:{}", self.ip, self.port)
        }
    }
}

/// Result of one TCP dial probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostProbeResult {
    pub name: String,
    pub ip: String,
    pub port: u16,
    pub address: String,
    pub latency: Duration,
    pub reachable: bool,
    pub error: String,
}

fn from_static(entries: &'static [(&'static str, &'static str, u16)]) -> Vec<HostInfo> {
    entries
        .iter()
        .map(|(name, ip, port)| HostInfo {
            name: (*name).to_string(),
            ip: (*ip).to_string(),
            port: *port,
        })
        .collect()
}

pub fn main_hosts() -> Vec<HostInfo> {
    from_static(MAIN_HOSTS)
}

pub fn broker_hosts() -> Vec<HostInfo> {
    from_static(BROKER_HOSTS)
}

pub fn ex_hosts() -> Vec<HostInfo> {
    from_static(EX_HOSTS)
}

pub fn mac_hosts() -> Vec<HostInfo> {
    from_static(MAC_HOSTS)
}

pub fn mac_ex_hosts() -> Vec<HostInfo> {
    from_static(MAC_EX_HOSTS)
}

pub fn icfqs_hosts() -> Vec<HostInfo> {
    from_static(ICFQS_HOSTS)
}

fn addresses(hosts: Vec<HostInfo>) -> Vec<String> {
    hosts.iter().map(HostInfo::address).collect()
}

pub fn main_host_addresses() -> Vec<String> {
    addresses(main_hosts())
}

pub fn broker_host_addresses() -> Vec<String> {
    addresses(broker_hosts())
}

pub fn ex_host_addresses() -> Vec<String> {
    addresses(ex_hosts())
}

pub fn mac_host_addresses() -> Vec<String> {
    addresses(mac_hosts())
}

pub fn mac_ex_host_addresses() -> Vec<String> {
    addresses(mac_ex_hosts())
}

pub fn icfqs_host_addresses() -> Vec<String> {
    addresses(icfqs_hosts())
}

/// Probes hosts concurrently, returning one result per host in input order.
pub async fn probe_hosts(hosts: &[HostInfo], timeout: Duration) -> Vec<HostProbeResult> {
    let mut handles = Vec::with_capacity(hosts.len());
    for host in hosts {
        let host = host.clone();
        handles.push(tokio::spawn(async move { probe_one(&host, timeout).await }));
    }
    let mut out = Vec::with_capacity(hosts.len());
    for handle in handles {
        match handle.await {
            Ok(result) => out.push(result),
            Err(err) => out.push(HostProbeResult {
                name: String::new(),
                ip: String::new(),
                port: 0,
                address: String::new(),
                latency: Duration::ZERO,
                reachable: false,
                error: format!("probe task failed: {err}"),
            }),
        }
    }
    out
}

/// Probes raw `host:port` addresses concurrently.
pub async fn probe_addresses(addresses: &[String], timeout: Duration) -> Vec<HostProbeResult> {
    let mut handles = Vec::with_capacity(addresses.len());
    for address in addresses {
        let address = address.clone();
        handles.push(tokio::spawn(async move {
            let started = Instant::now();
            match tokio::time::timeout(timeout, TcpStream::connect(&address)).await {
                Ok(Ok(_)) => HostProbeResult {
                    name: String::new(),
                    ip: host_part(&address),
                    port: port_part(&address),
                    address,
                    latency: started.elapsed(),
                    reachable: true,
                    error: String::new(),
                },
                Ok(Err(err)) => HostProbeResult {
                    name: String::new(),
                    ip: host_part(&address),
                    port: port_part(&address),
                    address,
                    latency: started.elapsed(),
                    reachable: false,
                    error: err.to_string(),
                },
                Err(_) => HostProbeResult {
                    name: String::new(),
                    ip: host_part(&address),
                    port: port_part(&address),
                    address,
                    latency: started.elapsed(),
                    reachable: false,
                    error: "timeout".to_string(),
                },
            }
        }));
    }
    let mut out = Vec::with_capacity(addresses.len());
    for handle in handles {
        if let Ok(result) = handle.await {
            out.push(result);
        }
    }
    out
}

async fn probe_one(host: &HostInfo, timeout: Duration) -> HostProbeResult {
    let address = host.address();
    let started = Instant::now();
    match tokio::time::timeout(timeout, TcpStream::connect(&address)).await {
        Ok(Ok(_)) => HostProbeResult {
            name: host.name.clone(),
            ip: host.ip.clone(),
            port: host.port,
            address,
            latency: started.elapsed(),
            reachable: true,
            error: String::new(),
        },
        Ok(Err(err)) => HostProbeResult {
            name: host.name.clone(),
            ip: host.ip.clone(),
            port: host.port,
            address,
            latency: started.elapsed(),
            reachable: false,
            error: err.to_string(),
        },
        Err(_) => HostProbeResult {
            name: host.name.clone(),
            ip: host.ip.clone(),
            port: host.port,
            address,
            latency: started.elapsed(),
            reachable: false,
            error: "timeout".to_string(),
        },
    }
}

/// Returns the fastest reachable host, or [`Error::NoReachableHosts`].
pub async fn fastest_host(hosts: &[HostInfo], timeout: Duration) -> Result<HostProbeResult> {
    let results = probe_hosts(hosts, timeout).await;
    results
        .into_iter()
        .filter(|result| result.reachable)
        .min_by_key(|result| result.latency)
        .ok_or(Error::NoReachableHosts)
}

/// Returns the fastest reachable address, or [`Error::NoReachableHosts`].
pub async fn fastest_address(addresses: &[String], timeout: Duration) -> Result<HostProbeResult> {
    let results = probe_addresses(addresses, timeout).await;
    results
        .into_iter()
        .filter(|result| result.reachable)
        .min_by_key(|result| result.latency)
        .ok_or(Error::NoReachableHosts)
}

fn host_part(address: &str) -> String {
    match address.parse::<SocketAddr>() {
        Ok(addr) => addr.ip().to_string(),
        Err(_) => address
            .rsplit_once(':')
            .map(|(host, _)| host.trim_matches(['[', ']']).to_string())
            .unwrap_or_else(|| address.to_string()),
    }
}

fn port_part(address: &str) -> u16 {
    match address.parse::<SocketAddr>() {
        Ok(addr) => addr.port(),
        Err(_) => address
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse().ok())
            .unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_host_counts() {
        assert_eq!(main_hosts().len(), 51);
        assert_eq!(broker_hosts().len(), 23);
        assert_eq!(ex_hosts().len(), 16);
        assert_eq!(mac_hosts().len(), 3);
        assert_eq!(mac_ex_hosts().len(), 2);
        assert_eq!(icfqs_hosts().len(), 12);
        assert_eq!(main_host_addresses().len(), 51);
    }

    #[test]
    fn address_formatting() {
        let host = HostInfo {
            name: "x".into(),
            ip: "127.0.0.1".into(),
            port: 7709,
        };
        assert_eq!(host.address(), "127.0.0.1:7709");
        let host = HostInfo {
            name: "x".into(),
            ip: "::1".into(),
            port: 7709,
        };
        assert_eq!(host.address(), "[::1]:7709");
    }
}
