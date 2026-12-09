//! Redis-backed cache layer for the gotdx Rust client.
//!
//! This is the Rust counterpart of the Go `cache` package. It provides the
//! mechanisms (key-value cache, time-series cache, empty markers, distributed
//! lock and source circuit breaker) plus a few main-market capability methods.

#![deny(unsafe_code)]

pub mod breaker;
pub mod client;
pub mod kv;
pub mod ts;

pub use breaker::{Breaker, BreakerState};
pub use client::{CacheClient, CacheOptions, CacheStats};
pub use kv::{empty_flag, kv_key};
pub use ts::{live_value, ts_key, TimeSeriesItem, TsRange};
