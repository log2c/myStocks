//! Tokio-based TongDaXin market data adapter for myStocks.
//!
//! `TdxClient` is UI independent. Its clones share the vendored gotdx-rs
//! connection pools, while `PushSubscription` owns an additional independent
//! 0x0547 connection. Configuration and DTOs are serde-compatible; proxy
//! secrets are redacted.
//!
//! ```no_run
//! use mystocks_tdx::{Config, Symbol, TdxClient, KlineRequest};
//! # async fn example() -> mystocks_tdx::Result<()> {
//! let client = TdxClient::new(Config::default())?;
//! let symbol = Symbol::main(1, "600519")?;
//! let quotes = client.quotes(std::slice::from_ref(&symbol)).await?;
//! let timeline = client.timeline(&symbol).await?;
//! let bars = client.klines(&symbol, KlineRequest::default()).await?;
//! client.shutdown().await;
//! # Ok(()) }
//! ```
//!
//! The protocol client and codecs come from
//! <https://github.com/log2c/gotdx/tree/rust-port> (MIT, vendored under
//! `vendor/gotdx-rs`); this crate keeps the myStocks DTOs, aggregation policy,
//! proxy/interface connector, calendar handling and the 0x0547 push socket.
//! No Go, Qt, dynamic library or helper process.

pub mod calendar;
mod catalog;
mod client;
mod config;
mod dto;
mod error;
mod map;
pub mod market;
mod network;
pub mod projection;
pub mod push;
mod wire;

pub use client::TdxClient;
pub use config::*;
pub use dto::*;
pub use error::{Error, ErrorClass, Result};
pub use push::PushSubscription;
pub use tokio_util::sync::CancellationToken;
