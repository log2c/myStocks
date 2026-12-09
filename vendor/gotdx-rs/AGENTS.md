# rust/AGENTS

Rust 子目录的执行手册。根目录 `AGENTS.md`/`RULES.md` 仍适用；冲突时以用户当前要求为准。

## 必读

1. `rust/README.md`
2. `rust/PORTING.md`
3. `rust/parity/STATUS.md`
4. 对应 Go 源文件与 `gotdx-proto` 现有实现

## 命令

```bash
cargo fmt --all
cargo clippy --workspace --all-targets --features blocking -- -D warnings
cargo test --workspace --features blocking
cargo run -p xtask -- check
```

Go 侧工具：

```bash
cd rust/tools
go run ./cmd/rustport inventory -out ../parity/inventory.json
go run ./cmd/rustport hosts -out ../crates/gotdx-client/src/generated/hosts.rs
```

## 规则

- 协议正确性优先：请求字节与 Go 完全一致，响应解析字段与夹具 `expected.json` 一致；不得为了“更 Rust”改变线上字段语义。
- 夹具（`fixtures/`）与 `parity/inventory.json`、`parity/STATUS.md` 是生成物，不手改。
- 新增 Go 文件或 Go 导出符号后，必须更新 `families.toml` 与 inventory，并让 `xtask check` 通过。
- 库代码不得用 `panic!` 处理业务错误；错误用 `crate::Error` 返回。
- 除少量已验证的 socket 选项外不使用 `unsafe`（workspace 已 `deny(unsafe_code)`）。
- blocking 代码不得在 async 运行时内执行，必须返回错误而不是 panic。
- 不引入重量级依赖；新增依赖需说明收益并更新 `Cargo.toml` 注释/文档。
- 未完成能力在 `families.toml` 标 `partial/deferred` 并写原因，不得谎报 `ported`。
