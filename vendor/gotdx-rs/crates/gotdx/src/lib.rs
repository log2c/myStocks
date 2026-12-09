//! Rust client for the TDX (通达信) market-data protocol.
//!
//! The crate mirrors the Go implementation at
//! <https://github.com/bensema/gotdx>: wire codecs are byte-compatible and the
//! high-level `stock_*` methods follow the same semantics. See
//! `rust/README.md` and `rust/PORTING.md` for the parity workflow.

#![deny(unsafe_code)]

pub use gotdx_client as client;
pub use gotdx_proto as proto;
pub use gotdx_types as types;

pub use gotdx_client::{
    broker_host_addresses, broker_hosts, ex_host_addresses, ex_hosts, fastest_address,
    fastest_host, icfqs_host_addresses, icfqs_hosts, mac_ex_host_addresses, mac_ex_hosts,
    mac_host_addresses, mac_hosts, main_host_addresses, main_hosts, probe_addresses, probe_hosts,
    Client, ClientBuilder, ClientOptions, Error, HostInfo, HostProbeResult, Mode, Result,
};

/// Optional blocking façade. Requires the default `blocking` feature.
#[cfg(feature = "blocking")]
pub mod blocking {
    pub use gotdx_client::blocking::*;
}

#[cfg(feature = "icfqs")]
pub use gotdx_client::icfqs::{IcfqsClient, IcfqsCode, IcfqsTable};

/// Upstream Go commit this port was generated from.
pub const UPSTREAM_COMMIT: &str = env!("GOTDX_UPSTREAM_COMMIT");

#[cfg(feature = "cache")]
pub use gotdx_cache as cache;
