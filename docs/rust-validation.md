# Rust 重写验收记录

记录日期：2026-12-08。行为基线：`feat/rust` 的 d512531f；工具链 Rust 1.100.0，GPUI Kit 0.13.0。以下区分实际执行与尚未验证的范围。

## 自动检查

- `cargo fmt --all -- --check`：通过。
- `cargo clippy --workspace --all-targets --locked --offline -- -D warnings`：通过。
- `cargo test --workspace --locked --offline`：**151 passed，0 failed，3 ignored**。
  - 桌面服务适配：19。
  - 应用设置与状态机：2 + 14。
  - 领域规则：32。
  - 基础设施：31 + 7 本地 HTTP 模拟。
  - 平台：13。
  - TDX：10 单元 + 12 模拟服务器 + 10 协议回归 + 1 文档测试。
  - 默认跳过项：需要真实网络的期货测试、大盘 HTTP 聚合测试、平台 GPUI 接入文档示例。两项联网测试已另外显式执行并通过。
- `cargo build -p mystocks --release --locked --offline`：通过。
- `cargo test -p mystocks-ui-gpui --features visual-tests --test rendering --locked --offline`：通过。

## 渲染与控件

通过 GPUI 自带的真实 Metal renderer 生成悬浮窗、大盘、设置和 K 线四类窗口，检查并修复页面布局留白、摘要条比例、可视高低标记和标题拖动区域。

渲染测试同时派发真实控件点击，验证设置复选框与总保存、板块成分入口、市场标签页、周 K 切换产生对应应用命令。输入夹具明确标识为非实时行情，仅存在于测试功能，生产路径不使用假数据。

生成图位于忽略的 `target/verification/rendered/`，不替换 README 原图。直接运行未打包程序时系统截图 API 未能捕获窗口；最终签名 `.app` 的设置和市场窗口系统截图已成功，保存为 `target/verification/settings-final-native.png` 和 `market-final-native.png`，与真实渲染器布局一致。

## 真实行情

最终 release 在独立数据目录下执行 `--no-cloud-sync --check`，返回 0：

- 主行情和扩展行情真实协议测速、验证通过。
- 5/5 个订阅证券有有效价格。
- 上证指数分时 240 点。
- 上证指数日 K **1049 根**。联测发现的 699 根截断已修复并有跨页前收连续性回归。
- 市场宽度返回有效涨平跌计数。

期货可选联网测试显式执行通过：AGL8/AUL8 下一交易日夜盘正确还原为前一自然日 21:00 开始；前交易日完整分时各 555 点、4 个区间；日/周/月各 5 根，零点保留交易日语义。内嵌日历截止 2027-12-31，缺失日期明确失败。

真实大盘 HTTP 聚合测试显式执行通过：约 1.1 秒结束加载，涨/平/跌 5235/32/312、241 个趋势点、11 档 THS 直接分布、成交额 1,568,604,400,000、行业/概念各 5 条、人气榜各 30 条、涨跌停池 108/4 条，快照无错误。联测发现并修复 THS 首尾同名误标签的兼容问题，以及不同计数来源的整组合并；回归新增真实响应 fixture，未使用 TDX 回退掩盖 THS 失败。

没有执行真实 Gist 上传；云同步通过本地 HTTP 模拟测试验证。调试使用 `--data-dir`，不读取或修改既有用户的自选与配置。

## 原生运行与交付

macOS arm64：完整二进制实际启动，系统窗口列表证实悬浮窗、设置窗口显示，悬浮窗透明度 0.9、层级 3；已生成 `.app` 和 ZIP，Info.plist、ad-hoc 签名与严格签名校验通过，包内二进制离线诊断通过。动态依赖仅为 macOS 系统库和系统框架，没有 Qt 或 Go 桥接库。

Windows：`mystocks-platform` 使用真实 `x86_64-pc-windows-msvc` target 执行 `cargo check` 及 `--all-targets`，均通过，修复两处平台 cfg 问题。**没有在 Windows 上链接、运行完整 GUI 或验收焦点、穿透、多屏等行为。** CI 已配置 Windows 原生构建和回归，但本次未推送或触发远端工作流。

macOS 的全局热键、跨 Space、穿透点击、多屏热拔插等组合仍需用户桌面交互验收；渲染及纯逻辑测试不能替代。Mac 包为本地 ad-hoc 签名，未做 Developer ID 签名或公证。

最终包：`target/package/MyStocks-macos-release-v0.0.7.beta7-arm64.zip`，约 13 MB，release 可执行文件约 32 MB。SHA-256：`c919c555e8c03f0361528f64add6f98a3b4a3301aff123ccade4d4deb200fb56`。

旧 Qt/Go 源码及其原测试已从工作树移除，完整历史保留在 Git（`223fe29` 及之前），Cargo 从未加载它们。

## gotdx-rs 迁移复验（2026-12-09，已被 tdx 迁移取代）

> 本节为历史记录：2026-12-12 起行情客户端改为 vendored `tdx`，见下文「tdx 迁移复验」。

行情客户端从手写 `crates/tdx` 协议/连接层切换为 vendored 的上游 Rust 客户端：`vendor/gotdx-rs`，来源 `log2c/gotdx` 的 `rust-port` 分支，提交 `0078f009e6e4c4a15589179d3c4827a363e65b43`。`crates/tdx` 保留应用 DTO、聚合、交易日历、代理/网卡拨号器和独立 0x0547 推送；本地补丁清单见 `vendor/gotdx-rs/VENDORED.md`。

实际执行：

- `cargo fmt --all -- --check`：通过。
- `cargo clippy --workspace --all-targets -- -D warnings`：通过。
- `cargo test --workspace`：**149 passed，0 failed，3 ignored**。
  - TDX：15 单元 + 10 模拟服务器 + 5 协议/推送回归 + 1 文档测试；其中帧碎片/压缩、传输重试、期货分时跨午夜与 K 线夜盘回归保留。
  - 其余模块数量与上一节一致，应用状态机与基础设施无回归。
- `cargo test --manifest-path vendor/gotdx-rs/Cargo.toml --workspace --exclude xtask`：通过（含上游夹具测试；该目录随后已被 `vendor/tdx` 取代）。
- 在线 `--check --no-cloud-sync`，独立数据目录，返回 0：
  - 主行情 121.37.207.165:7709，协议已验证；扩展行情 116.205.135.205:7727，146 ms，协议已验证。
  - 5/5 个订阅证券有有效价格；上证分时 155 点；日 K 1049 根；市场宽度 955 / 70 / 4562（实时快照，仅证明链路）。
- 额外显式联网 smoke（未提交）：港股 `tdx:ex:31:00700` 报价、20 根日 K、161 点分时均正常；`600519` 0x0547 推送在 1 帧内返回价格并通过独立 socket 校验。
- 目录与期货联网 smoke：上证证券数 28046、证券列表、板块 560、扩展目录 112349、搜索命中均通过；AGL8/AUL8 夜盘分时按交易日正确归并，日/周/月 K 线各 5 根通过。

本次网络复验覆盖主/扩展行情、分时、K 线、宽度和推送。macOS 原生窗口、代理真实上游、Windows 与发布打包未在本次迁移中重新执行；连接池替换后的桌面交互仍需按上文桌面验收项人工确认。

## 窗口、节点池与托盘修复（2026-12-09 晚）

- 启动 splash 改为 420×210 紧凑窗口，保留悬浮窗已保存位置；启动完成后由悬浮窗内容恢复尺寸。
- 设置、大盘、图表、成分、更新窗口移除系统标题栏，统一使用应用内关闭按钮；标题块占满按钮左侧区域。macOS 通过 GPUI 拖动；Windows 改为鼠标按下后由后台线程轮询 `GetCursorPos`/`SetWindowPos`，避免在 GPUI 输入回调中进入系统模态移动循环导致卡死。
- 设置窗口固定为 960×680，不再允许缩放。
- 新建窗口显式 order-front/activate；macOS 实测窗口进入 WindowServer 屏幕列表（此前只存在窗口对象但在屏幕外/不可见）。
- 空节点池在加载时物化为内置主行情 3 个、扩展行情 2 个节点，并恢复节点名称；设置页与测速结果可显示同一组节点。
- 网卡选择：设置页不再在代理启用时禁用网卡按钮；选择网卡会按既有配置规则关闭代理。TDX 链路实测 `en0` 正常、`lo0` 无可用服务器，启动与运行时 re-configure 均生效。
- 托盘退出直接触发 GPUI quit，并安装菜单事件处理器与 2 秒看门狗；即使只剩托盘、轮询停摆也能退出。
- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked`（151 passed，3 ignored）通过；Rust checks 与 Windows/macOS release 构建均成功。

## 工程清理与内存分配优化（2026-12-11，Windows x64）

- 移除不参与 Cargo 构建的旧 Qt/Go/CMake 实现，以及未被应用使用的 `FileWatcher` 模块；共 95 个文件、1,608,241 bytes。旧实现仍可从 `223fe29` 及之前的 Git 历史查阅。
- 收紧 Tokio、Futures、tracing-subscriber 和 GPUI 后端特性，移除应用入口中未使用的直接依赖。锁文件包数从 893 减至 879。托盘兼容素材与 vendored 上游验证资料保留。
- `AppView::set_snapshot` 更新图表视口时直接借用快照内的图表，取消每个窗口每次快照更新时对分时、K 线及相关字符串的深拷贝。缓存容量与图表选择规则保持原样；未测量相同负载下的 RSS 下降比例。
- README 使用当前 Rust 版的悬浮窗、大盘和设置真实截图，保留大盘榜单接口传输失败提示；截图未填入模拟数据。
- `cargo fmt --all -- --check`：通过。
- `cargo clippy --workspace --all-targets --locked --offline -- -D warnings`：通过。补齐 Windows 原生调用的安全注释，修正测试模块 cfg 和既有 Clippy 提示。
- `cargo test --workspace --locked --offline`：**366 passed，0 failed，3 ignored**。跳过项为两项显式联网验证及一项平台文档示例。
- `cargo build -p mystocks --locked --offline`：通过，Windows MSVC 调试构建；本次未构建 release 包或验证 macOS。
- README 本地链接、三张截图路径和 `git diff --check`：通过。

当前 Windows/RDP 环境下，后续悬浮窗捕获曾返回停留在启动页的画面，但应用日志显示准备完成且内容渲染分支已执行。此现象的根因未确定，不能据此认定真实桌面渲染有缺陷或捕获正常。基于该现象尝试的启动状态与重绘修改已撤回，未将其作为修复保留。Windows headless 渲染测试因缺少 `HeadlessRenderer` 失败，未计入通过项；本次没有完成全部原生桌面交互验收。

## tdx 迁移复验（2026-12-12）

行情客户端从 vendored `gotdx-rs` 改为 vendored `tdx`（上游 `log2c/tdx` 的 `rust-rewrite` 分支）。`vendor/tdx` 原样镜像 `.crates/tdx` 依赖的协议库，`crates/tdx` 保留应用 DTO、聚合、交易日历、`pool.rs` 轻量连接池、统一代理/网卡拨号与独立 0x0547 推送。

上游 `rust-rewrite` 当时没有 MAC（0x12xx）与证券目录协议，因此在 `tdx` 的 `feat/mac-protocol` 分支补齐：`protocol::mac`（批量行情 0x122b、板块行情 0x122c、板块列表 0x1231、K 线 0x122e、多日分时 0x123e 及 160 位动态字段表）、`protocol::directory`（0x044e/0x044d）、`protocol::exhq` 分类表（0x23f2）、`client::mac` 门面，以及可克隆共享传输的 `StandardClient`/`ExtendedClient` 与 ExHq `login`。差异与同步步骤见 `vendor/tdx/VENDORED.md`。

实际执行：

- `cargo test --manifest-path vendor/tdx/Cargo.toml --all-features`：通过（63 单元 + 4 客户端 + 3 MAC 客户端 + 6 帧/传输 + 14 夹具）。
- `cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`（`vendor/tdx`）：通过。
- `cargo clippy -p mystocks-tdx --all-targets -- -D warnings`：通过。
- `cargo test --workspace`：通过；其中 `mystocks-tdx` 为 29 单元 + 15 本地模拟服务器 + 18 协议/推送回归 + 1 文档测试。
- 真实服务器联调（2026-12-12，离线测试之外另行执行）：
  - 主行情 `121.37.207.165:7709`、扩展行情 `116.205.135.205:7727` 均通过协议验证。
  - 报价：`600519`、`000001`、`HSI`（扩展族）均返回价格与涨跌幅，无缺失、无失败。
  - 分时、日 K（含扩展族 HSI）、板块列表、扩展目录计数与分页均正常。
  - 证券目录：深 24945、沪 28068、京 397 条，单市场扫描约 2–3 秒；预热完成后检索「茅台」命中 `600519`。
- 联调中发现并修复的协议差异（详见 `vendor/tdx/VENDORED.md`）：扩展族必须用 `0x01` 前缀、扩展 setup 应答异步且 `msg_id` 不固定、标准目录需先 Hello1、`0x044e`/`0x044d` 的长度声明与实际负载不一致、证券列表记录为 37 字节、服务端在服务过目录后会主动断开该连接。

