# TDX Rust

Rust library for the TongDaXin (TDX) market-data protocol and local quotation files. This `rust-rewrite` branch is Rust-only; the Go implementation remains on the separate `go-upstream` reference branch.

> **Scope/status:** the agreed core scope is implemented: standard 7709 and ExHq 7727 frame models/decoders and async client facades, local `.day`/`.lc1`/`.lc5` read/write, and the minimal `zhb.zip` path used by the Beijing code-list fallback. It is not a port of peripheral Go services (HTTP, crawler, database/cache manager, scheduled puller, finance/F10, or Python integration). Deterministic tests pass; no real TDX-server integration test has been run. Protocol quirks outside the tested fixtures may remain.

## Use as a dependency

After pushing this branch, another project can depend on it from Git:

```toml
[dependencies]
tdx = { git = "https://github.com/log2c/tdx.git", branch = "rust-rewrite" }
```

The crate is named `tdx`. The async network API is primary; the blocking facade is feature-gated. Codecs and local files do not require a Tokio runtime.

## Async standard quotation client

```rust,no_run
use chrono::DateTime;
use tdx::{client::standard::Client, Exchange};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::connect("127.0.0.1:7709").await?;
    client.setup().await?;

    let as_of = DateTime::parse_from_rfc3339("2026-01-01T00:00:00+08:00")?;
    let quotes = client.get_quotes(vec!["sh600000".into()], as_of).await?;
    let count = client.get_count(Exchange::SH).await?;
    let day = client
        .get_kline_all(tdx::protocol::standard::KlineContext::new(
            tdx::Period::Day,
            "sh600000",
        ))
        .await?;

    println!("quotes={}, Shanghai securities={}, daily bars={}",
        quotes.len(), count.count, day.list.len());
    client.close().await?;
    Ok(())
}
```

Connection and setup are explicit: constructors do not connect, handshake, retry, heartbeat, or log globally. `Client::get_codes_all(Exchange::BJ)` reads `zhb.zip` through the report-file protocol and parses `tdxbjmore.cfg`; this requires the default `zhb` feature. If that feature is disabled, the method returns `Unsupported` for Beijing enumeration. The generic report download method is available only with `zhb`.

## Async ExHq client

```rust,no_run
use tdx::client::exhq::Client;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::connect("127.0.0.1:7727").await?;
    client.setup().await?;
    let markets = client.markets().await?;
    let count = client.count().await?;
    println!("markets={}, instruments={}", markets.items.len(), count.count);
    client.close().await?;
    Ok(())
}
```

ExHq market/category values remain explicit because they are not interchangeable with standard exchange/period IDs. Pass the same request context (market/category/date) to the client method that builds and decodes the request.

## Blocking transport facade

With `blocking` enabled, `tdx::blocking::{BlockingStandardClient, BlockingExtendedClient}` provide blocking `connect`, `request`, `write_untracked`, timeout, and `close` methods. Each client owns one persistent background Tokio runtime thread; dropping it shuts that thread down. These calls block the caller and are intended for synchronous applications, not async task bodies.

## Local TDX files

The local APIs are in `tdx::local`:

- `read_day`, `read_minute1`, `read_minute5` read from `<installation>/vipdoc/<market>/...`.
- `read_day_bytes`, `read_minute1_bytes`, `read_minute5_bytes` decode byte slices.
- `write_day`, `write_minute1`, `write_minute5` return encoded bytes and do not persist files.

Each record is 32 bytes. `.day` OHLC values are integer hundredths of a yuan; minute OHLC/amount values are float32 yuan. Internal `Price`/amount use thousandths of a yuan and `Kline.volume` uses lots. File stock volume is shares; index volume is already lots. `.lc1` alone skips/inserts a zero-amount, zero-volume tail placeholder at minute 14:58 or later. `.lc5` does not. Minute timestamps use fixed UTC+08:00 and are independent of the host timezone. Float32 round trips can differ by 1厘.

## Feature flags

- `client` — Tokio-based network transports and typed clients (default).
- `local` — local TDX file APIs (default).
- `zhb` — bounded in-memory ZIP/config parsing and the Beijing fallback (default).
- `blocking` — optional blocking transport facade; enables `client`.
- `serde` — serialization derives where supported.
- `--no-default-features` — protocol models, codecs and common types without optional networking/local/ZIP support.

## Verification

The default suite is offline; no credentials or live server are needed:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo test --locked --no-default-features
cargo test --locked --no-default-features --features client
```

GitHub Actions runs formatting, all-feature tests, protocol-only tests, and Clippy on pushes to `rust-rewrite` and pull requests.

## Following Go upstream

`go-upstream` tracks `https://github.com/injoyai/tdx`. `upstream.toml` records the source revision and migration scope. When upstream advances, review the Go changes since the last verified SHA, map only in-scope changes to the Rust code, add deterministic fixtures, and update the adapted revision only after tests pass. Do **not** merge upstream Go into `rust-rewrite`.

The port follows `rust-anything`'s unit-by-unit behavior capture and comparison approach. Its tooling is not a crate runtime dependency.

## Excluded from this core rewrite

The Go project's web servers, crawlers, database/cache managers, scheduled pullers, Python bindings, generic report parsers, finance/F10 APIs, and standalone Go examples are not included. Only the in-memory ZIP/config path needed for Beijing code enumeration is retained.

## License

MIT; see [LICENSE](LICENSE).
