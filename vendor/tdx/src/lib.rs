//! A Rust library for the TongdaXin (TDX) market-data protocol.
//!
//! The crate exposes runtime-independent protocol and data types, an optional
//! Tokio client, and readers/writers for local TDX market-data files.

mod error;

pub mod protocol;
pub mod types;

#[cfg(feature = "client")]
pub mod client;

#[cfg(feature = "local")]
pub mod local;

#[cfg(feature = "blocking")]
pub mod blocking;

pub use error::{Error, Result};
pub use types::{decode_code, is_index, Exchange, Kline, Period, Price};
