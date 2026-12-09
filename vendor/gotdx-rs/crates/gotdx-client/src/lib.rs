//! Async TDX quote client with a dynamic connection pool and main-market APIs.
//!
//! The wire codecs live in `gotdx-proto`; this crate adds options, TCP pool,
//! circuit breaking, empty-reply node switching and the high-level `Stock*`
//! convenience methods.

#![deny(unsafe_code)]

pub mod block;
#[cfg(feature = "blocking")]
pub mod blocking;
pub mod client;
mod conn;
pub mod error;
pub mod ex_client;
#[cfg(feature = "futures-calendar")]
pub mod futures_calendar;
mod generated;
mod guard;
pub mod high;
pub mod hosts;
#[cfg(feature = "icfqs")]
pub mod icfqs;
mod low;
pub mod mac_client;
pub mod options;
pub mod subscribe;
pub mod table;

pub use block::{parse_block_flat, parse_block_groups, BlockFlatItem, BlockGroup};
pub use client::Client;
pub use error::{Error, Result};
pub use hosts::{
    broker_host_addresses, broker_hosts, ex_host_addresses, ex_hosts, fastest_address,
    fastest_host, icfqs_host_addresses, icfqs_hosts, mac_ex_host_addresses, mac_ex_hosts,
    mac_host_addresses, mac_hosts, main_host_addresses, main_hosts, probe_addresses, probe_hosts,
    HostInfo, HostProbeResult,
};
#[cfg(feature = "icfqs")]
pub use icfqs::{IcfqsClient, IcfqsCode, IcfqsTable};
pub use options::{ClientBuilder, ClientOptions, Mode};
pub use subscribe::{Subscriber, Subscription};

pub use gotdx_proto as proto;
pub use gotdx_types as types;

/// Go-compatible goods history count default.
pub const DEFAULT_GOODS_HISTORY_TRANSACTION_COUNT: u32 = 2000;
/// Go-compatible maximum goods varieties count.
pub const MAX_GOODS_VARIETIES_COUNT: u32 = 1000;

pub const DEFAULT_MAC_BOARD_LIST_COUNT: u32 = 10_000;
pub const DEFAULT_MAC_BOARD_PAGE_SIZE: u16 = 150;
pub const DEFAULT_MAC_BOARD_STOCK_COUNT: u32 = 10_000;
pub const DEFAULT_MAC_BOARD_STOCK_PAGE: u8 = 80;
pub const DEFAULT_MAC_TRANSACTIONS_COUNT: u32 = 1000;
pub const DEFAULT_MAC_TRANSACTIONS_PAGE: u16 = 1000;
pub const DEFAULT_MAC_AUCTION_COUNT: u32 = 500;
pub const DEFAULT_MAC_AUCTION_PAGE: u32 = 500;
pub const DEFAULT_MAC_SYMBOL_BARS_COUNT: u32 = 800;
pub const DEFAULT_MAC_SYMBOL_BARS_PAGE: u16 = 700;
pub const DEFAULT_MAC_MARKET_MONITOR_COUNT: u32 = 600;
pub const DEFAULT_MAC_MARKET_MONITOR_PAGE: u16 = 600;
pub const DEFAULT_MAC_KLINE_OFFSET_COUNT: u32 = 128_000;

/// Go-compatible error message constants.
pub const ERR_CIRCUIT_OPEN: &str = "circuit open";
pub const ERR_MARKET_CODE_COUNT: &str = "market code count error";
pub const ERR_NO_REACHABLE_HOSTS: &str = "no reachable hosts";

/// Go-compatible ICFQS constructors.
#[cfg(feature = "icfqs")]
#[allow(non_snake_case)]
pub fn NewICFQS() -> crate::icfqs::IcfqsClient {
    crate::icfqs::IcfqsClient::new()
}

#[cfg(feature = "icfqs")]
#[allow(non_snake_case)]
pub fn NewICFQSHot() -> crate::icfqs::IcfqsClient {
    crate::icfqs::IcfqsClient::hot()
}
