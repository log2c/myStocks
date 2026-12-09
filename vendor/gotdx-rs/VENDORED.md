# Vendored gotdx-rs

Source: https://github.com/log2c/gotdx/tree/rust-port (directory `rust/`)
Commit: 0078f009e6e4c4a15589179d3c4827a363e65b43 (2026-12-09)
License: MIT (see `LICENSE`)

Local patches (kept intentionally small so upstream sync stays mechanical):

1. `gotdx-client`: optional `Connector` hook so myStocks can dial through
   HTTP CONNECT / SOCKS5 proxies and bind a network interface.
2. `gotdx-client`: a request cancelled while a connection is leased discards
   that connection instead of returning a half-read socket to the pool.
3. `gotdx-client`: public `execute_protocol` so callers can run protocol
   structs that have no convenience wrapper.
4. `gotdx-proto`: `MACTickChartsReply` keeps the unsplit raw tick stream, the
   five header dates and the pre-truncation session count so myStocks can apply
   its futures night-session calendar.
5. `gotdx-client`: `prefill()` fills the pool on the current address and the
   pool-acquire wait is 5 s; the original 100 ms burst window caused sporadic
   `NoAvailableConnection` when several UI panels refreshed together.
6. Workspace dependency: `gotdx-client` is built without its default
   `futures-calendar` feature; myStocks owns the SQLite calendar and does not
   need a second bundled rusqlite copy.
7. `gotdx-client`: TCP keepalive retries are applied only on non-Windows
   targets; `socket2::TcpKeepalive::with_retries` is not exposed by socket2 on
   Windows.

8. `gotdx-client`: when an explicit `Connector` fails on every candidate,
   `connect()` preserves the last full-budget concrete error (including its
   type), instead of replacing proxy authentication/interface failures with
   `NoReachableHosts`. The default TCP connector keeps its original error
   semantics. Background rebalance probes also use the explicit connector,
   preventing the 60-second reachability check from bypassing proxy/interface
   routing. Local regressions live in `client.rs::connector_tests` and the
   application's `crates/tdx/tests/mock_server.rs`; proxy diagnostics never
   include credentials or arbitrary proxy response text.

Update procedure: replace this directory with the upstream `rust/` tree, then
re-apply the eight patches listed above and run `cargo test --manifest-path
vendor/gotdx-rs/Cargo.toml --workspace`.
