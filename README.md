<div align="center">

<img src="assets/icons/icon.png" width="96" height="96" alt="myStocks 应用图标" />

# myStocks

**Rust 终端行情与投资组合管理工具**

<sub>所有代码纯 `AI` 驱动，完全没有牛马味儿</sub>

<img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows-0f766e" alt="platform" />
<img src="https://img.shields.io/badge/Rust-1.100-CE422B?logo=rust&logoColor=white" alt="Rust 1.100" />
<img src="https://img.shields.io/badge/UI-Ratatui-4B8BBE" alt="Ratatui" />
<img src="https://img.shields.io/badge/%E8%A1%8C%E6%83%85-%E9%80%9A%E8%BE%BE%E4%BF%A1-dc2626" alt="通达信行情" />
<img src="https://img.shields.io/badge/license-Non--Commercial-orange" alt="license" />

<br />

[下载安装](https://github.com/log2c/myStocks/releases) · [开发说明](docs/rust-development.md) · [旧版迁移](docs/migration.md)

</div>

myStocks 是面向 Windows、macOS 和 Linux 的 Ratatui 终端看盘工具。自选行情、分组、市场概览、分时与 K 线，以及 watchlist、提醒和设置均在同一终端界面中操作。

当前版本：**2.0.0-beta1**（测试版）。新配置保存在平台配置目录 `config.toml`，自选数据保存在 `~/.myStocks/watchlist.yaml`。新版不读取旧版 Qt INI 或旧结构 YAML。

## 终端界面

启动后使用 `Alt+1` 行情、`Alt+2` 设置、`Alt+3` 市场、`Alt+4` 自选、`Alt+5` 分组、`Alt+6` 提醒、`Alt+7` 更新、`Alt+8` 同步、`Alt+9` 诊断、`Alt+0` 指数（行情页也可按 `i` 打开指数显示选择）。页面快捷键可在“样式”中改为 `Ctrl+Alt+数字` 或 `F1`–`F10`；普通数字键保留用于首页分组切换。底部快捷键菜单启动后短暂显示并自动隐藏。方向键选择，Enter 打开/编辑，Esc 返回；图表页用 `t`/`5`/`d`/`w`/`m` 切换分时、五日、日K、周K、月K，`+`/`-` 缩放 K 线，左右方向键平移。设置页用 `Tab`/`Shift-Tab` 切换类别，选项使用勾选/选择列表。

“样式”集中管理主题、颜色、表头、边框、网格、显示列、快捷键和单个“摸鱼伪装 / 简洁模式”选择器。新配置默认空白伪装，**只作用于行情首页**；首页按住空格临时显示真实行情。可选择关闭、空白、top/ps 或简洁模式。支持按键松开事件的终端会立即恢复伪装；多数传统终端不发送松开事件，会在最后一次空格输入后约 800 毫秒恢复（按住时依靠键盘重复输入续期）。设置和图表等页面正常显示。

需要支持 Unicode 和 ANSI 转义序列的交互式终端。macOS Terminal.app 请在“设置 → 描述文件 → 键盘”启用“将 Option 键用作 Meta 键”，以发送默认 `Alt+数字`；若终端或系统截获快捷键，可选择其他修饰键。字体、字号、窗口透明度与窗口大小由终端控制。旧桌面的悬浮窗、托盘和全局热键不再提供。

## 界面预览

以下为当前 Rust/Ratatui 终端版在 macOS Terminal.app 中的真实截图，采集于 2026-12-18。截图使用独立演示目录和公开证券自选；页面中的行情、分时、日 K 与大盘数据来自截图时的网络响应，数值会随交易日和接口响应变化。旧版桌面截图仍保留在仓库中，但不代表当前运行时。

### 行情首页

行情首页显示指数和演示自选，底部提示分组、选择、刷新和退出；页面快捷键菜单启动后短暂显示。默认页面切换为 `Alt+数字`；macOS Terminal.app 需要将 Option 键用作 Meta 键。

![myStocks Ratatui 终端行情首页，含指数与公开演示自选](docs/screenshots/terminal-home.png)

### 分时图

分时页由首页选择证券后按 Enter 打开，显示价格、均价、昨收、右上角持仓成本/盈亏、交易时间轴和按涨跌着色的成交量。截图中的贵州茅台分时数据为实时网络请求结果。

![myStocks Ratatui 终端贵州茅台分时图与成交量](docs/screenshots/terminal-timeline.png)

### 日 K 图

日 K 页按 `d` 切换，显示 OHLC、均线、成本参考线、成交量和可缩放平移的历史区间；按 `a` 可快速开关均线显示。截图中的蜡烛、均线和成交量均来自实际网络历史数据。

![myStocks Ratatui 终端贵州茅台日 K 图、均线与成交量](docs/screenshots/terminal-daily.png)

### 大盘行情

大盘行情页通过页面快捷键进入，显示涨跌趋势、分布、涨跌停池、热门板块/概念和指数卡片。

![myStocks Ratatui 终端大盘行情页面](docs/screenshots/terminal-market.png)

## 功能

| 场景 | 支持内容 |
|---|---|
| 行情 | 自选/指数、数字键分组切换、涨跌方向颜色、可配置显示列与列宽、表头/边框/网格 |
| 图表 | 分时、五日分时、日/周/月 K 线，价格/均价/昨收、成交量与 OHLC；K 线支持均线（`a` 开关）与自适应均线图例，分时量能按涨跌着色 |
| 市场 | 大盘摘要、涨跌趋势/分布/涨跌停池、热门板块/概念/热度榜与固定指数卡片 |
| 自选管理 | 搜索结果与已添加列表分开显示，支持搜索添加、移除、保存 |
| 设置 | 通过 Ratatui 表单编辑网络网卡、TDX、刷新、图表、样式、同步与更新等选项；样式集中管理颜色、表头、边框、网格、列显示、图表样式和摸鱼伪装 |
| 分组与提醒 | 分组增删保存、提醒开关/删除、历史清理 |
| 同步与维护 | Gist watchlist 同步（设置页与同步页提供上传/下载入口，上传/下载前确认，启动自动检查冲突）、服务器连通性配置、更新下载、诊断导出与日志文件 |
| 数据 | 类型化 TOML 配置与类型化 YAML watchlist；原子写入、备份与格式校验；不兼容旧版文件结构 |

终端快捷键和数据路径见 [开发说明](docs/rust-development.md)。


## 下载与运行

在 [GitHub Releases](https://github.com/log2c/myStocks/releases) 下载与系统及架构匹配的压缩包，解压后运行。macOS 本地打包默认采用 ad-hoc 签名，未做 Developer ID 公证。

解压后在终端中执行 `mystocks`（Windows 为 `mystocks.exe`），保持终端打开。macOS 打包的 `.app` 是终端启动器，双击会在 Terminal.app 中启动 TUI，而不是打开原生桌面界面。首页按 `q` 不退出以避免误触，任意页面可用 `Ctrl+q`/`Ctrl+c` 退出；各详情页按 `Esc`/`q` 返回上一页。

## 从源码构建

- **Rust 1.100.0**，版本由 `rust-toolchain.toml` 固定。
- 安装该平台的 Rust target 和 C 编译器工具链。
- 无需 GPU、窗口服务器或桌面 UI toolkit；运行时需要交互式终端。

```sh
cargo build -p mystocks --locked
cargo run -p mystocks --locked
```

应用首次启动使用新配置路径和默认值。它不会导入旧 `settings.ini` 或旧结构 `data.yaml`，旧文件保持原样。

```sh
# 隔离目录运行，不访问真实用户配置
cargo run -p mystocks --locked -- --data-dir ./target/dev-data --offline

# 仅检查配置和行情服务
cargo run -p mystocks --locked -- --data-dir ./target/dev-data --check
```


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

打包产物位于 `target/package/`。更多环境要求与终端验收步骤见 [开发说明](docs/rust-development.md)。

## 配置与自选数据

- 用户配置：平台配置目录中的 `config.toml`，存放网络、TDX、界面、提醒、更新及 Gist 设置；敏感令牌默认不持久化。
- watchlist：`~/.myStocks/watchlist.yaml`，仅包含自选、分组、成本与“所有”组位置。
- 隔离运行：`<目录>/config/config.toml`、`<目录>/data/watchlist.yaml`、`<目录>/logs/`。
- Gist 只同步 `watchlist.yaml`，不包含普通配置或凭据。

`watchlist.yaml` 使用严格 Rust/Serde schema，例如：

```yaml
version: 1
stocks:
  - security: "tdx:main:1:600519"
    name: 贵州茅台
    cost: 1500.0
groups:
  - name: 关注
    stock_codes:
      - "tdx:main:1:600519"
group_all_position: 0
```

配置和 watchlist 由 Serde 直接反序列化为类型化模型；字段未知、格式损坏或数据非法时会报错，不会自动迁移旧版文件，也不会覆盖旧文件。普通设置即时保存；watchlist 和分组采用显式保存。旧文件不会自动删除或导入。


## 日志与诊断

设置页、同步、诊断和更新入口都在 Ratatui 页面中；应用日志写入文件，不写到 TUI 的 stderr/stdout。

- Windows 日志：`%LOCALAPPDATA%/myStocks/logs`。
- macOS 日志：`~/Library/Logs/myStocks`。
- 隔离模式：指定目录下的 `logs/`。

普通日志按日期和约 10 MiB 大小滚动，保留 14 天，目标总量约 100 MiB；Rust panic 和 Windows 原生未处理异常单独记录。macOS 原生崩溃报告可在系统 Console 中查看。

诊断导出在本机生成，不自动上传；包含近期日志的受限尾部、崩溃文本及版本/平台摘要。导出会再次脱敏，不收集原始配置、自选、环境变量或内存转储。

## 工程结构与资源控制

| 路径 | 职责 |
|---|---|
| `apps/mystocks` | 终端入口、服务组装和启动诊断 |
| `crates/domain` | 证券、配置、交易时段、报价合并、金融及图表计算 |
| `crates/application` | 业务端口、状态机、命令和 UI 快照 |
| `crates/tdx` | 行情适配、连接池策略、证券目录、报价推送及行情聚合 |
| `crates/infrastructure` | TOML/YAML、HTTP（TDX 之外的同花顺/东方财富数据）、Gist、更新与日志 |
| `crates/platform` | 网卡、进程实例、崩溃诊断和系统服务 |
| `crates/ui-ratatui` | Ratatui 页面、表单、终端图表、主题与键盘输入 |

MIT 许可的上游 Rust 行情协议库 [`log2c/tdx`](https://github.com/log2c/tdx/tree/rust-rewrite)（`rust-rewrite` 分支）作为 git 依赖引入，由 `Cargo.lock` 锁定到具体提交；升级使用 `cargo update -p tdx`。

业务层与 UI 分离；界面通过 `Arc` 共享快照，绘制时借用图表数据。图表缓存最多保留 32 项，命令、事件及日志队列均有容量上限。

当前 Cargo workspace 使用 Ratatui，不再依赖 GPUI 或桌面窗口运行时。旧 Qt/Go/GPUI 实现可在 Git 历史中查阅；`docs/screenshots/` 中未使用 `terminal-` 前缀的图片是旧桌面版本存档。

架构见 [architecture.md](docs/architecture.md)，tdx 依赖的锁定与升级步骤见 [rust-development.md](docs/rust-development.md#tdx-依赖)。

## 授权与鸣谢

项目采用 [仓库 LICENSE](LICENSE)，允许个人、学习和其他非商业用途，禁止商业用途。

- [ratatui/ratatui](https://github.com/ratatui/ratatui)：Rust 终端 UI。
- [log2c/tdx](https://github.com/log2c/tdx/tree/rust-rewrite)：行情协议 Rust 库（MIT）。
- [bensema/gotdx](https://github.com/bensema/gotdx)：协议字段与行情行为的参考实现。
- 通达信、同花顺与东方财富：行情及市场统计数据。
- 爱盯盘、摸鱼看盘：产品形态与体验参考。
- 托盘素材版权归各自作者所有。

本项目与上述服务和品牌无官方关联。行情展示不构成投资建议，第三方接口可用性由对应服务决定。
