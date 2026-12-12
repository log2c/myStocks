# MEMORY.md — Rust rewrite branch

## Project and branches

- `rust-rewrite` is the Rust-only library migration branch; `go-upstream` is a separate reference branch tracking `upstream/master` (`https://github.com/injoyai/tdx`). No Go source is retained in the Rust branch.
- Initial migration source baseline: `2a9000681f5a9896ea98e4de8bc4904f1dce78ba`. This is the locally recorded Go reference SHA; branch creation did not fetch upstream anew.
- Keep `AGENTS.md` unchanged. Rust-specific migration facts live here and in `README.md`.

## Scope and architecture

- One Rust library crate named `tdx`, Tokio async-first standard/ExHq clients, optional blocking wrappers.
- In scope: standard and ExHq frame models/decoders and typed clients; common protocol/domain types; local `.day`/`.lc1`/`.lc5` readers/writers; minimum in-memory report ZIP/config path for `tdxbjmore.cfg`.
- Out of scope: crawlers, HTTP server, database/cache manager, scheduled pullers, Python bindings, finance/F10 and generic report parsers, standalone Go examples.
- Build outputs and generated test/consumer data stay under `./output/`; `.cargo/config.toml` directs Cargo target output to `output/cargo-target`.
- `rust-anything` informs the unit-by-unit behavior capture/comparison method; it is not a crate/runtime dependency and was not installed.

## Data invariants

- `Price` is integer thousandths of a yuan (厘); public K-line `Volume` is lots (手).
- Standard mainland trade timestamps use fixed UTC+08:00, independent of host timezone.
- Local `.day`, `.lc1`, `.lc5` records are 32 bytes. `.day` OHLC is integer hundredths of yuan; minute OHLC/amount uses float32 yuan. File stock volume is shares (divide/multiply by 100 to/from lots); index volume is already lots.
- `.lc1` alone filters/inserts the 14:58-or-later zero-amount/zero-volume tail placeholder; keep ordinary intraday zero-volume bars. `.lc5` has no placeholder rule. Minute float32 round-trips may differ by 1厘.
- Verified standard period IDs: 5m=0, 15m=1, 30m=2, 60m=3, week=5, month=6, minute=7, day=9, quarter=10, year=11. IDs 4 and 8 remain intentionally unsupported because Go semantics are ambiguous.

## Migration and verification status (2026-12-12)

- Rust crate implements frame codecs, shared types, standard and ExHq request/response models, async transports/high-level clients, optional blocking facade, local files and Beijing metadata fallback.
- Verified with Rust 1.100.1/Cargo 1.100.0: `cargo fmt --all -- --check`; strict all-target/all-feature Clippy; all-feature, protocol-only, and client-only tests; API documentation with warnings denied; downstream path-dependency compile. The all-feature test set includes local mock-TCP integration (not a real market server).
- Declared MSRV is Rust 1.80, but this exact version was not separately installed/tested. Live TDX server behavior is not verified.
- GitHub Actions workflow runs formatting, all-feature tests, protocol-only tests, docs with warnings denied, and Clippy on pushes to `rust-rewrite` and pull requests.

## Upstream maintenance

- Review Go changes between the last reviewed SHA and fetched `upstream/master`; map in-scope changes into Rust and add deterministic fixtures/tests.
- Advance `adapted_sha` in `upstream.toml` only when the corresponding Rust changes pass available tests. Never merge Go files into `rust-rewrite`.
