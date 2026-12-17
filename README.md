<div align="center">

<img src="assets/icons/icon.png" width="96" height="96" alt="myStocks 应用图标" />

# myStocks

**常驻桌面的轻量看盘悬浮窗**

<sub>所有代码纯 `AI` 驱动，完全没有牛马味儿</sub>

<img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows-0f766e" alt="platform" />
<img src="https://img.shields.io/badge/Rust-1.100-CE422B?logo=rust&logoColor=white" alt="Rust 1.100" />
<img src="https://img.shields.io/badge/GPUI-Kit-4B8BBE" alt="GPUI Kit" />
<img src="https://img.shields.io/badge/%E8%A1%8C%E6%83%85-%E9%80%9A%E8%BE%BE%E4%BF%A1-dc2626" alt="通达信行情" />
<img src="https://img.shields.io/badge/license-Non--Commercial-orange" alt="license" />

<br />

[下载安装](https://github.com/log2c/myStocks/releases) · [开发说明](docs/rust-development.md) · [旧版迁移](docs/migration.md)

</div>

myStocks 是面向 **Windows x64** 和 **macOS Apple Silicon（ARM64）** 的原生桌面看盘工具。自选与指数放在透明悬浮窗中，大盘、分时和 K 线按需打开；支持系统托盘、全局快捷键、置顶、鼠标穿透和阅读增强。

当前版本：**1.0.1-beta.10**（测试版）。升级前请备份 `data.yaml` 和 `settings.ini`。

## 界面预览

以下为 Rust 版在 macOS 上的真实窗口截图，采集于 2026-12-13（周六，最近交易日为 12-11）；行情数字只反映截图当时的接口响应。截图使用独立的演示自选，不包含任何本地配置。

### 悬浮自选窗

顶部是涨跌家数对比条和常用指数，下方是自选列表。窗口随内容自适应大小，背景透明、默认置顶。

![myStocks 悬浮窗：常用指数、自选行情与涨跌家数](docs/screenshots/main.png)

### 分时与 K 线

双击自选或点击大盘榜单即可打开。分时按整点分段并叠加均价线与量能；日、周、月 K 线支持均线、成本线、十字线和拖动缩放。

![myStocks 分时窗口：寒武纪 688256](docs/screenshots/chart.png)

### 大盘行情

涨平跌、涨跌停、成交额与预测、全天涨跌趋势集中查看；左栏可切换涨跌分布和涨跌停池（含现价、成交额与封板形态），右侧是热门板块、热门概念、1 小时与 24 小时人气榜。

![myStocks 大盘行情窗口：涨跌分布与热门板块](docs/screenshots/market.png)

### 设置

普通设置自动保存；自选股票、常用指数与自选分组在各自区域保存。各列表独立滚动。

![myStocks 设置窗口：刷新与交易时段](docs/screenshots/settings.png)

## 功能

| 场景 | 支持内容 |
|---|---|
| 自选管理 | 自选、常用指数、自定义名称、成本、分组和批量成员管理；代码搜索添加；缺少名称时从行情回填显示 |
| 悬浮窗 | 涨跌家数对比条、透明背景、字体/行高/颜色/列宽与列显隐、置顶与鼠标穿透、悬停阅读增强 |
| 图表 | 单日分时与最多 5 个有效交易日五日分时；日、周、月 K 线（最多 1049 根历史）；MA、成交量、成本线、十字线、拖动平移与滚轮/触控板缩放；空心或实心蜡烛 |
| 行情信息 | 分时最高/最低/开盘/均价与数据年龄；K 线选中柱起涨跌与成交额、换手率、振幅、市值 |
| 大盘 | 涨跌家数、涨跌停、成交额与预测、全天涨跌趋势悬停读数、涨跌分布、涨跌停池、热门行业/概念、个股人气、成分列表与分时预览 |
| 行情提醒 | 自选与常用指数的价格、当日涨跌幅和成本穿越提醒；规则启停、单次触发、冷却时间与本次运行提醒记录，默认静默 |
| 桌面交互 | 托盘常驻、全局快捷键与分组切换、一键隐藏/恢复全部窗口、按住快捷键临时查看、窗口置顶/置底、鼠标穿透、右键关闭窗口、双击打开图表 |
| 离开摘要 | 恢复窗口后查看离开期间的自选涨跌、观察到的高低价、提醒条数与数据缺口；仅记录明确隐藏前后已有的自选和指数 |
| 网络 | 通达信主行情与扩展行情三线路连接、独立报价推送、服务器测速；HTTP CONNECT、SOCKS5 或指定网卡 |
| 数据 | 兼容旧 Qt INI 与 YAML；配置原子写入和备份；GitHub Gist 仅同步自选文件 |
| 维护 | 稳定版/测试版更新检查、直连或国内加速下载、MB/百分比/速度显示、自动安装并重启、进度与取消；滚动日志、崩溃记录、本地诊断导出 |

代理与指定网卡互斥；失效网卡直接报错。行情身份使用 `tdx:main|ex:市场号:代码`。K 线使用不复权价格。条件提醒在“设置 → 条件提醒”管理；一键隐藏与按住查看快捷键可在“设置 → 交互与快捷键”修改，默认分别为 `Ctrl+Shift+H` 和 `Ctrl+Shift+Space`。隐藏后恢复时，浮窗提供离开摘要入口；摘要只比较隐藏时已关注的证券，并标注无法连续观察的数据缺口。完整行为与验收边界见 [行为对照](docs/behavior-parity.md)。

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

条件提醒在设置的“条件提醒”页管理，可为已添加的自选或常用指数设置价格、当日涨跌幅和成本穿越规则。规则自动保存到本地设置，默认静默、冷却 60 秒；首次有效报价只建立基准，之后从未满足变为满足时触发。支持单次触发后停用。浮窗提醒入口与设置页可查看本次运行最近 100 条记录，记录不跨重启保留。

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
| `crates/tdx` | 行情适配、连接池策略、证券目录、报价推送及行情聚合 |
| `crates/infrastructure` | INI/YAML、HTTP（TDX 之外的同花顺/东方财富数据）、Gist、更新与日志 |
| `crates/platform` | 托盘、热键、窗口、网卡和系统服务 |
| `crates/ui-gpui` | GPUI 窗口、控件、图表绘制与输入 |

MIT 许可的上游 Rust 行情协议库 [`log2c/tdx`](https://github.com/log2c/tdx/tree/rust-rewrite)（`rust-rewrite` 分支）作为 git 依赖引入，由 `Cargo.lock` 锁定到具体提交；升级使用 `cargo update -p tdx`。

业务层与 UI 分离；界面通过 `Arc` 共享快照，更新视口时直接借用图表数据，避免每个窗口重复复制分时和 K 线数组。图表缓存最多保留 32 项，命令、事件及日志队列均有容量上限。

工程已移除不参与 Cargo 构建的旧 Qt/Go 源码、CMake 构建文件，以及未接入应用的文件监听模块；同时收紧 Tokio、Futures、tracing-subscriber 和 UI 后端特性。旧实现保留在 Git 历史中，托盘兼容素材仍保留供旧配置使用。源码和依赖清理会减少维护及构建负担；运行内存下降比例需要在相同负载下另行测量。

架构见 [architecture.md](docs/architecture.md)，tdx 依赖的锁定与升级步骤见 [rust-development.md](docs/rust-development.md#tdx-依赖)。

## 授权与鸣谢

项目采用 [仓库 LICENSE](LICENSE)，允许个人、学习和其他非商业用途，禁止商业用途。

- [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)：原生 Rust UI 与组件。
- [log2c/tdx](https://github.com/log2c/tdx/tree/rust-rewrite)：行情协议 Rust 库（MIT）。
- [bensema/gotdx](https://github.com/bensema/gotdx)：协议字段与行情行为的参考实现。
- 通达信、同花顺与东方财富：行情及市场统计数据。
- 爱盯盘、摸鱼看盘：产品形态与体验参考。
- 托盘素材版权归各自作者所有。

本项目与上述服务和品牌无官方关联。行情展示不构成投资建议，第三方接口可用性由对应服务决定。
