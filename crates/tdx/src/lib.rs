//! Tokio-based TongDaXin market data adapter for myStocks.
//!
//! `TdxClient` is UI independent. Its clones share small per-family pools of
//! vendored `tdx` transports, while `PushSubscription` owns an additional
//! independent 0x0547 connection. Configuration and DTOs are serde-compatible;
//! proxy secrets are redacted.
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
//! Wire codecs come from <https://github.com/log2c/tdx/tree/rust-rewrite>
//! (MIT, vendored under `vendor/tdx`); this crate keeps the connection pools,
//! proxy/interface dialing, DTOs, aggregation policy, calendar handling and the
//! 0x0547 push socket. No Go, Qt, dynamic library or helper process.

pub mod calendar;
mod catalog;
mod client;
mod config;
mod dto;
mod error;
mod map;
pub mod market;
mod network;
mod pool;
pub mod projection;
pub mod push;
mod wire;

pub use client::TdxClient;
pub use config::*;
pub use dto::*;
pub use error::{Error, ErrorClass, Result};
pub use push::PushSubscription;
pub use tokio_util::sync::CancellationToken;
