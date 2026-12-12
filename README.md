<div align="center">

<img src="assets/icons/icon.png" width="96" height="96" alt="myStocks 应用图标" />

# myStocks

**常驻桌面的看盘悬浮窗，工作时随手看行情。**

Rust · GPUI Kit · 通达信行情

[下载安装](https://github.com/log2c/myStocks/releases) · [开发说明](docs/rust-development.md) · [旧版迁移](docs/migration.md)

</div>

myStocks 是面向 **Windows x64** 和 **macOS Apple Silicon（ARM64）** 的原生桌面看盘工具。自选与指数放在悬浮窗中，大盘、分时和 K 线按需打开；支持系统托盘、快捷键、置顶、鼠标穿透和阅读增强。

当前版本：**1.0.0-beta.8**。测试版仍在迭代，升级前请备份 `data.yaml` 和 `settings.ini`。

## 界面预览

以下为 Rust 版在 Windows 上的真实窗口截图，采集于 2026-12-11；行情数字仅反映截图当时的接口响应。

### 悬浮自选窗

指数、自选价格、涨跌幅和成本收益集中展示，窗口随内容调整大小。

![myStocks 悬浮窗：指数、自选行情与成本收益](docs/screenshots/main.png)

### 大盘行情

涨平跌、涨跌停、成交额、全天涨跌趋势与常用指数集中查看。支持切换涨跌分布、涨跌停池、行业、概念及人气榜。

![myStocks 大盘行情窗口](docs/screenshots/market.png)

> 截图保留了行业和概念榜单接口的传输失败提示；其余已取得的数据继续显示。第三方接口失败或缺失的数据不会补成模拟行情。

### 设置

普通设置自动保存；自选股票与分组通过各自的保存按钮确认。列表区域支持独立滚动。

![myStocks 设置窗口：刷新与交易时段](docs/screenshots/settings.png)

## 功能

| 场景 | 支持内容 |
|---|---|
| 自选管理 | 自选、常用指数、自定义名称、成本、分组和批量成员管理；缺少名称时从行情回填显示 |
| 图表 | 单日与最近最多 5 个有效交易日分时；日、周、月 K 线；MA、成交量、成本线、十字线、缩放与平移 |
| 行情信息 | 分时极值优先使用有效接口快照；可信行情时间可显示数据年龄；K 线支持选中柱至今涨幅 |
| 大盘 | 涨跌家数、涨跌停、分布、全天趋势、成交额及预测、热门行业/概念、个股人气、成分列表 |
| 桌面交互 | 托盘常驻、全局快捷键、透明悬浮、置顶/置底、鼠标穿透、悬停图表和阅读增强 |
| 网络 | 通达信主/扩展行情连接池与独立价格推送；HTTP CONNECT、SOCKS5 或指定网卡 |
| 数据 | 兼容旧 Qt INI 与 YAML；配置原子写入和备份；GitHub Gist 仅同步自选文件 |
| 维护 | 稳定版/测试版更新检查、下载进度与取消；滚动日志、崩溃记录、本地诊断导出 |

代理与指定网卡互斥；失效网卡直接报错。行情身份使用 `tdx:main|ex:市场号:代码`。K 线使用不复权价格，最多加载 1049 根历史用于显示和均线预热。完整行为与验收边界见 [行为对照](docs/behavior-parity.md)。

## 下载与运行

在 [GitHub Releases](https://github.com/log2c/myStocks/releases) 下载与系统及架构匹配的压缩包，解压后运行。macOS 本地打包默认采用 ad-hoc 签名，未做 Developer ID 公证。

关闭功能窗口后，应用仍可通过系统托盘运行；退出请使用托盘菜单。

## 从源码构建

- **Rust 1.100.0**，版本由 `rust-toolchain.toml` 固定。
- **Windows**：Visual Studio C++ Build Tools、Windows SDK、MSVC 工具链。
- **macOS**：完整 Xcode、Command Line Tools 和 Metal 编译工具。
- 图形界面需要可用的 GPU 与图形驱动。

```sh
cargo build -p mystocks --locked
cargo run -p mystocks --locked
```

推荐使用隔离目录调试，自动禁用 Gist 自动同步与自动更新检查：

```sh
# 离线打开设置，不连接行情服务器
cargo run -p mystocks --locked -- --data-dir ./target/dev-data --offline --settings

# 在线打开大盘
cargo run -p mystocks --locked -- --data-dir ./target/dev-data --market

# 只验证配置及真实行情链路，不打开窗口
cargo run -p mystocks --locked -- --data-dir ./target/dev-data --check
```

隔离模式的文件分别位于 `<目录>/data/data.yaml`、`<目录>/config/settings.ini` 和 `<目录>/logs/`。`--check --offline` 只验证本地配置与自选。

### 检查与打包

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build -p mystocks --release --locked
```

```sh
# macOS ARM64
bash scripts/package-macos.sh arm64
```

```powershell
# Windows x64
pwsh -File scripts/package-windows.ps1
```

打包产物位于 `target/package/`。更多环境要求与桌面验收步骤见 [开发说明](docs/rust-development.md)，实际执行记录见 [验证记录](docs/rust-validation.md)。

## 自选与配置

默认数据位置：

| 内容 | 位置 |
|---|---|
| 自选与分组 | `~/.myStocks/data.yaml`（Windows 为用户主目录下的 `.myStocks`） |
| Windows 设置 | 通常为 `%LOCALAPPDATA%/myStocks/myStocks/cache/settings.ini` |
| macOS 设置 | 通常为 `~/Library/Caches/myStocks/myStocks/settings.ini` |
| 常用指数 | `settings.ini` 中的 `watch/indexes`，独立于自选文件 |

自选示例：

```yaml
ver: 1
stocks:
  - code: tdx:main:1:600519
    name: 贵州茅台
    cost: 1500.0
groups:
  - name: 关注
    stocks:
      - tdx:main:1:600519
group_all_position: 0
```

`name` 和 `cost` 可以省略。名称优先显示自定义别名，其次使用接口名称；名称暂缺时显示证券短代码。接口名称不会自动写成用户别名。

普通设置和常用指数自动保存，文本在按 Enter 或结束编辑且校验通过后提交。自选和分组草稿分别点击“保存自选”“保存分组”写入。未支持的数据源条目会保留，保存其他内容不会删除它们。

Gist 仅同步 `data.yaml`，不包含网络、令牌或普通设置。旧证券代码、Qt 配置键和编码兼容规则见 [迁移说明](docs/migration.md)。

## 日志与诊断

设置 → 关于可打开日志目录或导出诊断资料：

- Windows 日志：`%LOCALAPPDATA%/myStocks/logs`。
- macOS 日志：`~/Library/Logs/myStocks`。
- 隔离模式：指定目录下的 `logs/`。

普通日志按日期和约 10 MiB 大小滚动，保留 14 天，目标总量约 100 MiB；Rust panic 和 Windows 原生未处理异常单独记录。macOS 原生崩溃报告可在系统 Console 中查看。

诊断导出在本机生成，不自动上传；包含近期日志的受限尾部、崩溃文本及版本/平台摘要。导出会再次脱敏，不收集原始配置、自选、环境变量或内存转储。

## 工程结构与资源控制

| 路径 | 职责 |
|---|---|
| `apps/mystocks` | 桌面入口、服务组装和启动诊断 |
| `crates/domain` | 证券、配置、交易时段、报价合并、金融及图表计算 |
| `crates/application` | 业务端口、状态机、命令和 UI 快照 |
| `crates/tdx` | tdx 适配、连接池策略、推送及行情聚合 |
| `crates/infrastructure` | INI/YAML、HTTP、Gist、更新与日志 |
| `crates/platform` | 托盘、热键、窗口、网卡和系统服务 |
| `crates/ui-gpui` | GPUI 窗口、控件、图表绘制与输入 |

MIT 许可的上游 Rust 行情协议库 [`log2c/tdx`](https://github.com/log2c/tdx/tree/rust-rewrite)（`rust-rewrite` 分支）作为 git 依赖引入，由 `Cargo.lock` 锁定到具体提交。

业务层与 UI 分离；界面通过 `Arc` 共享快照，更新视口时直接借用图表数据，避免每个窗口重复复制分时和 K 线数组。图表缓存最多保留 32 项，命令、事件及日志队列均有容量上限。

工程已移除不参与 Cargo 构建的旧 Qt/Go 源码、CMake 构建文件，以及未接入应用的文件监听模块；同时收紧 Tokio、Futures、tracing-subscriber 和 UI 后端特性。旧实现保留在 Git 历史中，托盘兼容素材仍保留供旧配置使用。源码和依赖清理会减少维护及构建负担；运行内存下降比例需要在相同负载下另行测量。

架构见 [architecture.md](docs/architecture.md)，tdx 依赖的锁定与升级步骤见 [rust-development.md](docs/rust-development.md#tdx-依赖)。

## 授权与鸣谢

项目采用 [仓库 LICENSE](LICENSE)，允许个人、学习和其他非商业用途，禁止商业用途。

- [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)：原生 Rust UI 与组件。
- [log2c/tdx](https://github.com/log2c/tdx/tree/rust-rewrite)：行情协议 Rust 库；vendored 部分保留 MIT 许可。
- [bensema/gotdx](https://github.com/bensema/gotdx)：协议字段与行情行为的参考实现。
- 通达信、同花顺与东方财富：行情及市场统计数据。
- 爱盯盘、摸鱼看盘：产品形态与体验参考。
- 托盘素材版权归各自作者所有。

本项目与上述服务和品牌无官方关联。行情展示不构成投资建议，第三方接口可用性由对应服务决定。
