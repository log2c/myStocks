# gotdx Rust Parity Status

- Module: `github.com/bensema/gotdx`
- Inventory Go version: `go1.27.0`
- Inventory git commit: `c01a48c3d3da60c1242b8a6ef86c72e018ac5483`
- Protocol fixtures: `43`

## Families

| Family | Status | Go symbols | Rust-matched | Coverage | Reason |
| --- | --- | ---: | ---: | ---: | --- |
| types | ported | 237 | 237 | 100.0% |  |
| proto-main | ported | 252 | 252 | 100.0% |  |
| proto-m2 | ported | 103 | 103 | 100.0% | M2 main-market codecs (auction/rank/unusual/encrypted/old-list/orders/files/server/offset/with-trans); chart-sampling live fixture unavailable on tested hosts. |
| proto-experimental | ported | 58 | 58 | 100.0% | Raw main protocols, Feature452 and Ex experiments ported. |
| proto-ex | ported | 130 | 130 | 100.0% | Ex codecs ported with representative live fixtures; full Ex fixture matrix still pending. |
| proto-mac | ported | 151 | 151 | 100.0% | MAC codecs ported with representative live fixtures; full MAC fixture matrix still pending. |
| proto-deferred | ported | 7 | 7 | 100.0% | Only Hello2 compatibility remains here. |
| client-m1 | ported | 149 | 148 | 99.3% | Pool/guard/execute + main-market low/high-level methods ported. |
| client-ex | ported | 37 | 37 | 100.0% | Ex/Goods low/high methods ported. |
| client-mac | ported | 266 | 266 | 100.0% | Core MAC client methods ported; advanced filters/bitmap helpers and file pagination pending. |
| client-files | ported | 19 | 19 | 100.0% | F10/file/block/table helpers ported; futures calendar path is wired into MAC K-lines. |
| client-icfqs | ported | 31 | 31 | 100.0% | ICFQS HTTP raw methods ported behind the `icfqs` feature. |
| client-subscribe | ported | 5 | 5 | 100.0% | Polling Subscriber ported. |
| client-deferred | not_applicable | 0 | 0 | 100.0% | No remaining root Go files after specific families. |

## Deferred / missing symbols (first 80)


### client-m1

- `type:options.go.Option`

## Regeneration

```bash
cd rust/tools && go run ./cmd/rustport inventory -out ../parity/inventory.json
cargo run -p xtask -- status
cargo run -p xtask -- check
```
