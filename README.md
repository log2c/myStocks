<div align="center">

<img src="assets/icons/icon.png" width="96" height="96" alt="myStocks" />

# myStocks

**常驻桌面的轻量看盘悬浮窗**

<img src="https://img.shields.io/badge/version-1.0.0--beta.8-609bff" alt="1.0.0-beta.8" />
<img src="https://img.shields.io/badge/platform-macOS%20ARM64%20%7C%20Windows%20x64-0f766e" alt="macOS ARM64 and Windows x64" />
<img src="https://img.shields.io/badge/Rust-1.100-CE422B" alt="Rust" />
<img src="https://img.shields.io/badge/UI-GPUI%20Kit-609bff" alt="GPUI Kit" />
<img src="https://img.shields.io/badge/license-Non--Commercial-orange" alt="license" />

</div>

![myStocks 悬浮自选窗与大盘行情的原版截图](docs/screenshots/main.png)

> 此图保留原版真实截图，用于悬浮窗迁移对照；Rust 版的大盘、设置和详情页面采用新布局。原图未作修改。

myStocks 使用 **Rust + [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)**，业务与界面分离。行情协议、计算、配置、同步和调度独立于 GPUI，可复用到其他界面。悬浮窗沿用现有布局与操作，其他页面重新设计。

## 1.0.0 Beta

当前版本为 **1.0.0-beta.8**，发布包面向 **macOS Apple Silicon（ARM64）** 和 **Windows x64**。前往 [GitHub Releases](https://github.com/log2c/myStocks/releases) 选择带有 Beta 标识、与系统和架构匹配的安装包；测试版可能继续调整交互和配置，升级前建议备份 `data.yaml` 与 `settings.ini`。

本次 Beta 新增窗口白色关闭按钮、分时摘要单行显示、按同花顺规则动态缩放的涨跌幅 Y 轴、大盘趋势午休分隔线，并修复热门板块/概念成分列表为空的问题。

本次 Beta 包含设置自动保存、两栏分组与批量成员管理、可见滚动条、大盘和行情详情新布局、5日分时、日/周/月 K 成本线与至今涨幅、图表窗口尺寸记忆，以及本地崩溃日志和诊断导出。Windows 指定网卡连接同时约束接口与源地址，网络改选后会重新验证启动线路。

## 功能

- 自选、常用指数、成本和分组；支持名称自动回填、两栏分组管理、批量加入/移出和旧证券代码迁移。
- 通达信快照与独立价格推送；主/扩展行情使用 gotdx-rs 连接池，目录扫描不阻塞行情。
- 单日/5日分时、日/周/月 K 线、MA、成交量、成本线、选中柱至今涨幅、十字线及缩放平移；图表窗口大小与位置自动记忆。
- 分时最高/最低价优先使用有效接口快照；有可信 API 时间时显示行情年龄，缺失时不伪造。
- 大盘涨平跌、涨跌停、分布与全天时间线、成交额与量能预测、行业/概念和人气榜、成分与涨跌停池。
- 原生托盘、全局快捷键、透明浮窗、置顶/置底、鼠标穿透和阅读增强。
- HTTP CONNECT/SOCKS5 代理或指定网卡，两者互斥；失效网卡显式报错，启动错误保留节点与失败阶段。
- 兼容原 Qt INI 和 YAML，写入备份与原子替换；普通设置自动保存，自选和分组手动确认；Gist 仅同步 data.yaml。
- 版本检查、稳定/测试版选择、普通及国内加速下载、进度和取消。
- 按日期/大小滚动的普通日志、Rust panic 和 Windows 原生异常记录，以及只在本机生成的诊断资料导出。

各功能的实现和验收边界见 [行为对照](docs/behavior-parity.md)。平台原生交互需真机验收，构建成功不代表所有桌面行为已验证。

## 快速开始

安装 Rust 1.100.0。macOS 需要完整 Xcode 和 Metal 工具；Windows 需要 MSVC C++ Build Tools 与 Windows SDK。

```sh
cargo build -p mystocks --locked
cargo run -p mystocks --locked
```

调试建议使用隔离目录，避免接触已有用户配置：

```sh
cargo run -p mystocks --locked -- --data-dir /tmp/mystocks-dev --offline --settings
cargo run -p mystocks --locked -- --data-dir /tmp/mystocks-dev --market --no-cloud-sync
```

`--data-dir` 自动禁用云同步及自动更新检查。`--check` 运行行情/配置诊断而不打开界面，配合 `--offline` 只验证本地数据。

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

本地打包：

```sh
bash scripts/package-macos.sh arm64
```

```powershell
pwsh -File scripts/package-windows.ps1
```

详细依赖和桌面验收步骤见 [Rust 开发说明](docs/rust-development.md)，本次实际执行结果见 [验收记录](docs/rust-validation.md)。gotdx-rs 的 vendored 补丁与同步方式见 [`vendor/gotdx-rs/VENDORED.md`](vendor/gotdx-rs/VENDORED.md)。发布版仍在 [GitHub Releases](https://github.com/log2c/myStocks/releases)，历史发布包可能采用 Qt/Go 技术栈。

## 数据与配置

自选固定保存在 `~/.myStocks/data.yaml`。常用指数独立存于 settings 的 `watch/indexes`。程序兼容原平台 QSettings 路径、旧配置键、颜色/矩形/列表编码，以及科创50和科创综指迁移。

证券的 `name` 可以省略。界面优先使用自定义名称，否则显示行情或图表接口返回的名称；暂未取得名称时显示短代号（如 `688256`）。接口名称和显示兜底不会自动写成用户名称，内部证券 ID 仍保留完整 `tdx:...` 格式用于请求和持久化。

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

未支持的数据源条目保留在文件中，保存其他修改不会删除。普通设置与常用指数自动保存，文本在按 Enter 或结束编辑且校验通过后提交；保存完成后窗口底部显示提示。自选股票、分组仍通过各自的保存按钮写入，普通设置自动保存不会提交这些草稿。市场页加减自选和手动 Gist 操作立即生效。迁移细节见 [迁移说明](docs/migration.md)。

行情身份使用 `tdx:main|ex:市场号:代码`，不把不同服务的市场号混用。竞价结合本机上海时区和服务端时间戳，未知数值保持缺失；K 线使用不复权价格，加载 1049 根历史用于视图和 MA 预热。

设置成本后，日 K、周 K、月 K 都显示成本线；成本超出当前可见行情范围时会扩展价格轴。选中 K 柱信息栏的“至今涨幅”以选中柱收盘价对比完整已加载数据的最新收盘价计算，沿用当前不复权口径。分时最高／最低价优先使用所展示交易日的有效接口快照，缺失的一侧才从分钟价格回退，均价不参与这组极值计算。

“5日”为最近最多五个有效交易日的分时线，仅展示服务器实际返回的数据。分时角落的“行情 1s前”等提示基于可信 API 行情时间持续计时，刷新失败或缓存命中不会让时间归零；接口未提供时间、日期无法关联或时间位于未来时隐藏。

## 日志与诊断

设置 → 关于提供“打开日志目录”和“导出诊断资料”。普通日志覆盖启动、主要操作及失败，按日期和约 10 MiB 大小分段，保留 14 天、目标总量约 100 MiB。Windows 日志位于 `%LOCALAPPDATA%/myStocks/logs`，macOS 位于 `~/Library/Logs/myStocks`；`--data-dir` 模式仅写指定目录下的 `logs`。

Rust panic 单独记录线程、源码位置和 backtrace。Windows 原生未处理异常另写异常码、地址及进程/线程信息；崩溃文本最多保留 20 份。macOS 原生异常可在系统 Console 的 Crash Reports 或 `~/Library/Logs/DiagnosticReports` 查看。强制终止、断电或严重内存损坏不能保证生成完整记录。

“导出诊断资料”在本机生成并打开诊断目录，包含最近 7 天日志的受限尾部、崩溃文本和版本/平台摘要。导出会再次脱敏，排除原始配置、自选文件、环境变量和内存转储；不自动上传。文件及总量截断情况记录在 `manifest.json`。

## 工程结构

| 路径 | 职责 |
|---|---|
| `crates/domain` | 证券、配置、交易时段、报价合并、金融与图表算法 |
| `crates/application` | 端口、用例、状态机、命令与中立快照 |
| `crates/tdx` | gotdx-rs 适配、连接池策略、推送及 TDX 聚合 |
| `vendor/gotdx-rs` | 上游 gotdx `rust-port` 客户端（少量本地补丁，见 `VENDORED.md`） |
| `crates/infrastructure` | INI/YAML、HTTP、THS、Gist、更新、日志与监听 |
| `crates/platform` | 托盘、热键、窗口、网卡、单实例与系统服务 |
| `crates/ui-gpui` | GPUI Kit 窗口、组件、绘图和输入 |
| `apps/mystocks` | 桌面入口及服务组装 |

架构与线程约束见 [architecture.md](docs/architecture.md)。迁移期间原 `src/include/bridge/tests/cmake` 作为行为对照保留，不参与 Cargo 运行时；清理以完整验收为条件。

## 授权与鸣谢

项目使用仓库 [LICENSE](LICENSE)，允许个人、学习和其他非商业用途，禁止商业用途。它属于源码公开项目，Rust 重写不改变原授权。

- [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)：原生 Rust 界面组件及 GPUI 集成。
- [bensema/gotdx](https://github.com/bensema/gotdx)：协议实现和测试参考；Rust 客户端来自 [log2c/gotdx `rust-port`](https://github.com/log2c/gotdx/tree/rust-port)，以 MIT 许可 vendored 在 `vendor/gotdx-rs`。
- 通达信：实时行情、分时、K 线和板块数据。
- 同花顺：涨跌分布、成交额、涨跌停池及个股人气数据。
- 爱盯盘、摸鱼看盘：产品形态与体验参考。
- 原托盘素材的版权归各自作者所有，沿用资源保留原来源说明。

本项目与上述服务和品牌无官方关联。行情展示不构成投资建议，第三方接口可用性由对应服务决定。
