# gotdx-rs（Rust 客户端，主行情 + Ex/MAC + ICFQS + 缓存）

这是 [`github.com/bensema/gotdx`](https://github.com/bensema/gotdx) 的 Rust 重写。目标是提供与 Go 版**协议字节级兼容**的 async 客户端，并建立一套可长期运行的“上游变更 → 漂移检测 → 移植”机制。

当前进度见 [`parity/STATUS.md`](parity/STATUS.md)。M1 已覆盖：

- 主行情连接池、Hello1 握手、超时/重试、熔断、空数据换节点、后台补连/心跳；
- 主行情核心协议：证券数量、证券列表、五档报价、排序行情、批量行情、K 线、指数 K 线、分时、历史分时、逐笔、历史逐笔、指数概况、指数动量、成交分布、财务/流通股本；
- M2 主行情补全：集合竞价、排行榜、异动监控、加密行情、旧版列表、历史委托、F10 目录/正文/除权除息与财务、文件元信息/分块下载/板块解析/表格/CSV、服务端公告/心跳/信息、实验原始协议与 Feature452、偏移 K 线、带方向历史成交、图表抽样协议（请求/解析已实现）、轮询订阅 Subscriber；
- 高阶 `stock_*` 方法（小数位修正、流通股本换手率回填）；
- async API 与可选 blocking API；
- M3 扩展市场：Ex 登录/服务信息/数量/分类/列表/报价/K 线/历史成交/分时/抽样/板块/映射/表格/文件/实验协议，以及 Ex/Goods 高阶入口；
- M4 MAC 协议族：板块/成分/动态字段报价/单只与批量报价/逐笔/竞价/分时/K 线/资金流/服务信息/文件/市场监控；
- M5：ICFQS TQLEX HTTP 客户端（feature `icfqs`）、Redis 缓存基座（独立 crate `gotdx-cache`）与期货交易日历修正（feature `futures-calendar`，默认开启）；
- 43 个协议夹具（请求字节 + 真实响应帧 + Go 解析结果），由 Rust 测试逐字段对比；全部 14 个 parity 家族已标记 ported/not_applicable（见 STATUS）。

尚未覆盖：Web Viewer、Ex/MAC 全量协议夹具矩阵、图表抽样真实夹具；这些项在 STATUS/README 中单独说明。它们已在 `parity/families.toml` 中标记为 deferred。

## 快速开始

```toml
[dependencies]
gotdx = { path = "rust/crates/gotdx" }
tokio = { version = "1", features = ["full"] }
```

```rust
use gotdx::types::Market;

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::main()
        .timeout_secs(6)
        .pool_size(3)
        .build();

    let count = client.stock_count(Market::SZ.as_u8()).await?;
    let quotes = client
        .stock_quotes_detail(&[Market::SZ.as_u8()], &["000001"])
        .await?;
    println!("count={count} first={:?}", quotes.first());

    client.disconnect().await?;
    Ok(())
}
```

阻塞调用（默认 `blocking` feature）：

```rust
fn main() -> gotdx::Result<()> {
    let client = gotdx::blocking::Client::main().timeout_secs(6).build()?;
    let count = client.stock_count(0)?;
    println!("count={count}");
    client.disconnect()?;
    Ok(())
}
```

示例：

```bash
cargo run -p gotdx --example stock_count
cargo run -p gotdx --example stock_quotes
cargo run -p gotdx --example stock_kline
cargo run -p gotdx --example host_probe
cargo run -p gotdx --example blocking
cargo run -p gotdx --example m2_tools
cargo run -p gotdx --example stock_f10
cargo run -p gotdx --example m2_files
cargo run -p gotdx --example ex_market
cargo run -p gotdx --example mac_market
cargo run -p gotdx --features icfqs --example icfqs
```

## 工作区结构

| 目录 | 职责 |
| --- | --- |
| `crates/gotdx-types` | Market/KLineType/分类常量、代码解析、板块判定 |
| `crates/gotdx-proto` | 报文头、变长价格、GBK、日期、16 个协议编解码 |
| `crates/gotdx-client` | 选项、连接池、`execute`、熔断、空数据换节点、高阶方法、blocking |
| `crates/gotdx` | 门面 crate 与 examples |
| `crates/xtask` | parity 检查、STATUS/DRIFT 生成、同步入口 |
| `tools/` | 独立 Go module：`rustport inventory/fixtures/hosts` |
| `fixtures/proto/` | Go 生成的协议夹具，Rust 测试只读 |
| `parity/` | inventory、families、upstream.lock、STATUS.md |

## 验证

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --features blocking -- -D warnings
cargo test --workspace --features blocking
cargo run -p xtask -- check
```

真实站点集成示例会联网；CI 只跑离线测试与夹具。

## 持续追踪上游

本仓库的 Rust 代码与 Go 代码放在同一分支，因此上游 Go 变更不会自动消失。追踪闭环：

1. `rust/tools/cmd/rustport inventory` 生成 Go 导出 API 全量清单 `parity/inventory.json`（提交号固定为 `upstream.lock`，Rust-only 提交不会让清单漂移）。
2. `parity/families.toml` 把每个 Go 文件分族并标注 `ported/partial/deferred`；`xtask check` 校验分类、符号覆盖率、夹具数量与 `STATUS.md` 是否为最新。
3. `fixtures/proto/` 保存真实响应帧与 Go 解析结果；Rust 测试对比请求字节与解析 JSON。
4. 上游更新后执行 `cargo xtask sync`，重新生成清单并输出缺失符号；按 [`PORTING.md`](PORTING.md) 逐项移植，最后 `cargo xtask check` 全绿。

命名映射规则：Go 导出符号 → Rust snake_case/PascalCase 的规范化比较（忽略大小写与下划线）；确需改名的在 `PORTING.md` 记录。协议结构体用 `serde(rename_all = "PascalCase")` 输出与 Go 字段名一致的 JSON，便于夹具对比。

## 限制

- M1 的 rebalance 只更新可达候选集，尚未实现“显著更快节点切换”的完整策略；
- `StockKLine930` 的 09:30 首线重建已实现；期货交易日历已接入 MAC K 线；部分图表抽样真实夹具仍未完成；
- Ex/MAC 已有代表性真实夹具，但完整协议矩阵仍需继续补齐；
- 缓存 crate 已覆盖 Go cache 的全部 12 个公开方法：K 线存储/读取/实时槽、主行情 K 线、指数 K 线、Ex K 线/K 线二、MAC K 线、板块文件解析缓存与统计；
- 图表抽样（`get_chart_sampling`）的真实响应夹具未捕获成功，目前由请求/解析单元测试覆盖；
- 期货日历、Web Viewer 与缓存全能力族仍在后续路线中，`STATUS.md` 会持续更新；
- blocking 客户端不能在已有 Tokio runtime 内调用，会返回明确错误。

## License

MIT，与上游一致。
