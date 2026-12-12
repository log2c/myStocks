# Vendored tdx

Source: <https://github.com/log2c/tdx/tree/rust-rewrite> (branch `rust-rewrite`)
Local branch that contributed the changes below: `feat/mac-protocol`
License: MIT (see `LICENSE`)

`vendor/tdx` mirrors the `tdx` crate only: protocol framing plus the standard
(7709), ExHq (7727) and MAC (0x12xx) clients. The repository's Go-era `extend/`
directory is not part of the crate and is not vendored. myStocks compiles this
path so the workspace builds offline and CI never follows a moving branch.

## What myStocks added upstream

The upstream `rust-rewrite` branch had no MAC (通达信移动端, `0x12xx`) support and
no security-directory protocols, which myStocks needs for quotes, K-lines,
minute timelines and the board/security catalogs:

- `protocol::mac` — batch quotes (`0x122b`), board quotes (`0x122c`), the board
  directory (`0x1231`), K-lines (`0x122e`) and multi-day tick charts (`0x123e`),
  including the 160-bit dynamic-field table.
- `protocol::directory` — standard security count (`0x044e`) and list (`0x044d`).
- `protocol::exhq` — the category table (`0x23f2`) request type.
- `client::mac` — a typed facade over MAC requests and the directory frames.
- Clients are `Clone` and share one transport; `Transport` closes only when its
  last handle is dropped, so a throwaway client cannot kill a pooled socket.
  `Frame::declared_length` exists for the legacy directory length quirks.

## Protocol facts confirmed against live servers

Each of these was found by probing the public 7709/7727 servers; the Go model
disagrees with several of them.

- Extended (7727) sockets drop any request whose first byte is the standard
  `0x0c`; every frame from an extended connection must use `0x01`.
- The extended setup reply (`0x2454`) is asynchronous and echoes whatever
  `msg_id` the transport stamped, not a fixed `seq_id` 1.
- Extended directory requests (`0x23f0` count, `0x23f5` pages) are only answered
  on a socket that has completed the setup frame.
- `0x23f2` (categories) and `0x23f4` (Go's "markets") are not answered by the
  public extended servers, so family verification uses setup + count only.
- Standard directory requests are only answered after the Hello1 handshake
  (`0x000d`). The count request (`0x044e`) writes seven payload bytes but
  declares a length covering six; the list request (`0x044d`) declares sixteen
  bytes for a fourteen-byte payload.
- Security-list records are 37 bytes, not the 40-byte stride gotdx assumes:
  code 6, volume unit 2, GBK name 16, a `u32`, one decimal byte, a `f32`
  previous close, then three trailing bytes.
- A socket that has served a directory or board page is closed by the server,
  so a full scan owns one dedicated socket and closes it when done.

## Deliberate differences from gotdx (the previous dependency)

- K-lines: `MacBarsRequest::exact` (`template = 0`) asks for exactly `count`
  bars. The decoder keeps every row it receives and chains each bar's previous
  close; myStocks repeats the previous page's close on a page's first bar.
- Unknown dynamic fields are decoded as `uint32` under
  `unknown_field_<bit>`; documented fields keep their names and bit numbers.
- No connection pooling, retry loop or reconnect lives in `tdx`: those stay in
  `crates/tdx/src/pool.rs` so myStocks keeps its proxy/interface dialing,
  failover policy and cancellation semantics.

## Updating

Replace `src/`, `tests/`, `examples/`, `Cargo.toml` and `Cargo.lock` with the
upstream crate, keeping this file, then run
`cargo test --manifest-path vendor/tdx/Cargo.toml --all-features` and the
workspace tests. `vendor/` is tracked by git, so the mirror and the code that
uses it must be committed together.
