# 上游同步与移植 Playbook

## 1. 同步上游

```bash
git remote add upstream https://github.com/bensema/gotdx.git 2>/dev/null || true
git fetch upstream
git merge upstream/main
cd rust/tools && go run ./cmd/rustport inventory -out ../parity/inventory.json
cd .. && cargo run -p xtask -- sync
```

`sync` 会重新生成 `parity/inventory.json` 并打印各家族缺失符号。随后：

1. 编辑 `parity/families.toml`：新增 Go 文件必须分族；已移植文件若新增导出符号，会体现在覆盖率与缺失列表中。
2. 更新 `parity/upstream.lock` 的 `go_commit`，并记录到 `parity/CHANGELOG.md`。
3. 按协议移植清单逐项完成，最后运行 `cargo run -p xtask -- check`。

## 2. 新增/更新一个协议

顺序固定：

1. **inventory**：确认 `parity/inventory.json` 中出现新协议类型/命令码。
2. **families**：确认所属 Go 文件在 `families.toml` 中有对应家族；新协议家族状态从 `deferred` 改为 `partial/ported`。
3. **fixtures**：从 Go 侧重新生成该协议夹具（需要网络，仅开发机执行）：
   ```bash
   cd rust/tools
   go run ./cmd/rustport fixtures --online --only <protocol_name> -out ../fixtures/proto
   ```
   夹具包含 `params.json`、`request.hex`（SeqID 归零）、`frame.hex`（真实响应帧，可能压缩）、`expected.json`（Go 解析后的 PascalCase JSON）。
4. **codec**：在 `gotdx-proto` 增加请求/响应结构体、`build_request`、`parse_response`，并实现 `Protocol::is_empty_reply`（有 `Count`/`Returned` 时）。
5. **test**：在 `crates/gotdx-proto/tests/fixtures.rs` 注册该协议的构造与比较；确保请求字节完全一致、响应 JSON 逐字段一致。
6. **client**：在 `gotdx-client/src/low.rs` 增加 `get_*`，需要时在 `high.rs` 增加高阶方法（小数位/换手率/分页）。
7. **docs/examples**：更新 `rust/README.md`、示例、`parity/STATUS.md`（运行 `cargo run -p xtask -- status`）。
8. **验证**：
   ```bash
   cargo fmt --all --check
   cargo clippy --workspace --all-targets --features blocking -- -D warnings
   cargo test --workspace --features blocking
   cargo run -p xtask -- check
   ```

## 3. 命名映射约定

- Go `GetSecurityQuotes` → Rust `get_security_quotes`；`StockQuotesDetail` → `stock_quotes_detail`。
- Go `WithTCPAddress` → builder `tcp_address`；`New`/`NewEx`/`NewMAC`/`NewMACEx` → `Client::main/ex/mac/mac_ex`。
- 类型名保持 PascalCase；字段 snake_case；序列化时 `rename_all = "PascalCase"`，与 Go 字段名一致。
- 缩写字段需要显式 rename 的情况（已遇到）：`EPS`、`IPODate`、`SVol`/`BVol`/`SAmount` 等；以夹具测试为准。
- 与 Go 有意不同的地方（Rust 安全/惯例）：短代码不再 panic 而是返回错误；blocking 内嵌 runtime；模式不匹配返回 `UnsupportedMode`；rebalance/930 等未完成项在 STATUS 标 partial。

## 4. 夹具规则

- 夹具只能由 Go 工具生成，不能手改 `frame.hex`/`expected.json`。
- `request.hex` 的 SeqID 在偏移 1..5（4 字节小端）已归零；Rust 测试使用 `with_seq(..., 0)` 对齐。
- `frame.hex` 是完整 16 字节响应头 + 原始负载；若 `ZipSize != UnZipSize`，测试先 zlib 解压。
- 新增协议测试必须至少覆盖一条真实数据；空数据协议可另补人工构造的边界帧。

## 5. 状态维护

- `parity/STATUS.md` 由 `cargo run -p xtask -- status` 生成，禁止手改。
- `cargo run -p xtask -- check` 会校验：Go 文件是否全部归类；`ported/partial` 家族覆盖率是否达标；`requires_fixtures` 家族夹具数是否足够；`STATUS.md` 是否最新。
- `deferred` 家族必须写 `reason`；不得把未完成能力标成 `ported`。
