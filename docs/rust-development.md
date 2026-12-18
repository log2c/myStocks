# Rust 开发与验证

## 环境

固定 Rust 1.100.0，edition 2024；终端界面使用 Ratatui/Crossterm，依赖由 `Cargo.lock` 锁定。`rust-toolchain.toml` 与 `Cargo.lock` 随项目提交。

macOS 需要 Command Line Tools；Windows 使用 Visual Studio 2022 C++ Build Tools、Windows SDK 和 MSVC Rust target。无需 GPU、Metal 或桌面 UI toolkit。运行时需要支持 Unicode 与 ANSI 转义序列的交互式终端；终端字体应覆盖中文与方框绘图字符。当前发布与原生 CI 构建目标为 macOS arm64 和 Windows x86_64；Linux 可从源码构建。

macOS Terminal.app 默认页面快捷键依赖“设置 → 描述文件 → 键盘 → 将 Option 键用作 Meta 键”。终端或系统可能截获组合键；可在“样式 → 页面快捷键修饰键”改用 `Ctrl+Alt` 或功能键。功能键也可能需要系统设置或 `Fn` 键配合。字体、字号、窗口大小和透明度由终端设置控制。

## tdx 依赖

行情协议来自上游 `tdx` 协议库：<https://github.com/log2c/tdx> 的 `rust-rewrite` 分支（MIT），以 git 依赖引入。`Cargo.lock` 锁定到具体提交（`source = "git+https://github.com/log2c/tdx.git?branch=rust-rewrite#<sha>"`），因此 `--locked` 的构建与 CI 始终使用同一份代码，分支推进不会悄悄改变构建结果。`crates/tdx` 只保留应用侧内容：DTO、聚合、交易日历、`pool.rs` 连接池、统一代理/网卡拨号与 0x0547 推送；上游库不再以副本形式留在仓库里。

协议修补请直接提交到 `log2c/tdx` 的 `rust-rewrite` 分支，再用下面的步骤升级到这里，不要改成本地 fork。升级前先确认上游能离线测试：

```sh
# 在 tdx 仓库中
cargo test --all-features

# 在本仓库中，把锁定的提交移到 rust-rewrite 的最新提交
cargo update -p tdx
git diff Cargo.lock   # 只应出现 tdx 的 source 行
cargo build -p mystocks --locked
cargo test -p mystocks-tdx --locked
```

只想固定到某个提交而不跟随分支尖端时，用 `cargo update -p tdx --precise <sha>`。首次拉取需要访问 GitHub；之后 git 依赖缓存在 `$CARGO_HOME/git`，`--offline` 可复用该缓存。Cargo 不会自动刷新 git 依赖，换机器或清理缓存后才会重新 clone。

## 构建与运行

```sh
cargo build -p mystocks --locked
cargo run -p mystocks --locked
cargo run -p mystocks --locked -- --settings
```

隔离目录不会读取真实 config.toml/watchlist.yaml，并禁用自动云同步与自动更新检查：

```sh
cargo run -p mystocks --locked -- --data-dir /tmp/mystocks-dev --offline --settings
cargo run -p mystocks --locked -- --data-dir /tmp/mystocks-dev --market --no-cloud-sync
cargo run -p mystocks --locked -- --data-dir /tmp/mystocks-dev --check
```

`--check --offline` 只验证配置和自选；在线 `--check` 验证真实行情链路，不进入 TUI。失败返回非零退出码。调试时不要把真实凭证复制到示例或日志。

`--settings` 在同一个终端会话中直接进入设置页，`--market` 进入市场页；普通启动进入行情首页。程序日志写入文件，不混入 TUI 输出。隔离路径为 `<目录>/config/config.toml`、`<目录>/data/watchlist.yaml` 与 `<目录>/logs/`。

默认页面快捷键为 `Alt+1` 行情、`Alt+2` 设置、`Alt+3` 市场、`Alt+4` 自选、`Alt+5` 分组、`Alt+6` 提醒、`Alt+7` 更新、`Alt+8` 同步、`Alt+9` 诊断、`Alt+0` 指数。可在样式中改用 `Ctrl+Alt+数字` 或 `F1`–`F10`。

其他常用操作：

- 首页普通 `1`–`9`/`0` 切换分组，方向键或 `j`/`k` 选择股票，Enter 打开图表，`i` 进入指数显示选择。
- 图表用 `t`/`5`/`d`/`w`/`m` 切换分时/五日/日K/周K/月K；K 线用 `+`/`-` 缩放、左右键平移。
- 设置页 `Tab`/`Shift-Tab` 切换类别，方向键选择字段，Enter 编辑或确认，Esc 取消；勾选/选择项也可用空格和左右键操作。
- `r` 刷新，Esc 或 `q` 返回上一页/首页；在首页按 `q` 不退出以避免误触，使用 `Ctrl+q`/`Ctrl+c` 从任意页面退出。图表按 `a` 开关均线显示。

“摸鱼伪装 / 简洁模式”是单个选择器：关闭、空白、top/ps、简洁模式。新配置默认空白，只遮蔽行情首页。首页按住空格可临时显示真实行情；支持松开事件的终端会立即恢复；传统终端通常不发送松开事件，会在最后一次空格输入后约 800 毫秒恢复，按住时由键盘重复输入续期。设置等其他页面不被遮蔽。主题可选自动、浅色、深色或自定义，显示列可配置默认文字色或涨跌颜色。

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build -p mystocks --release --locked
```

领域和网络服务可分别测试，不需要交互式终端：

```sh
cargo test -p mystocks-domain -p mystocks-application --locked
cargo test -p mystocks-tdx -p mystocks-infrastructure -p mystocks-platform --locked
```

测试使用本地模拟服务器、固定报文和临时目录，不要求真实 Gist 或行情服务器响应。真实行情连接诊断独立执行。

## 打包

```sh
bash scripts/package-macos.sh arm64
bash scripts/package-macos.sh x86_64
```

```powershell
pwsh -File scripts/package-windows.ps1
```

脚本只生成本地产物，未运行发布或上传。macOS `.app` 使用启动器在 Terminal.app 中运行 TUI，不创建 GPUI 窗口；默认 ad-hoc 签名，不代表 Developer ID 签名或公证。Windows 需要按实际运行环境检查系统运行库。发布资产保留 macos/windows 关键字，同时标识 CPU，避免下载错误架构。

## 发布

`release-build.yml` 同时接受 `v*` 标签推送和手动 `workflow_dispatch`。两者都先由 `scripts/release.sh resolve` 读取构建提交中的 workspace 版本，要求标签等于 `v<版本>`，并检查远端同名标签不存在或已指向同一提交，否则在构建前失败，绝不移动既有标签或覆盖既有附件。

推荐流程：提升版本后先推送分支，再用开发者账号推送 annotated 标签，由标签推送触发工作流（`resolve` 会校验标签与提交一致）。`create-release` 任务里的 `GITHUB_TOKEN` 属于 GitHub App，当构建提交不是分支最新提交且其后的提交改过 `.github/workflows/` 时，App 无法创建指向该提交的标签（会报 `refusing to allow a GitHub App to create or update workflow ... without workflows permission`）；因此不要依赖手动运行来补建标签，先推标签最稳妥。

两个平台固定构建该提交；发布前再次检查标签，缺失时创建 annotated 标签，然后创建 Release 并上传两个 ZIP。附件同名且 SHA-256 相同则视为成功，内容不同则失败；Release 先以 draft 创建，确认资产齐全后公开。发布新版本需先提升 `Cargo.toml` 版本（同步 `Cargo.lock` 与 README），在根目录 `CHANGELOG.md` 添加对应 `## <版本>` 小节，再推送分支和 annotated 标签。发布脚本只将当前版本小节作为 Release notes；缺少时使用 GitHub 自动生成 notes。已发布版本不能复用。

## 终端验收

在 macOS Terminal.app 与 Windows Terminal 中分别验证：

- 调整终端行列数，检查窄布局、中文对齐、设置列表滚动及图表缩放。
- 验证默认 `Alt+数字`、可配置的 `Ctrl+Alt`/功能键、首页数字分组键，确保输入框不会误触页面切换。
- 验证主题、列显示/列宽、表头/边框/网格、普通设置即时保存，以及自选与分组显式保存。
- 新隔离目录启动应默认空白伪装；按住空格显示行情，切换至设置和图表后不遮蔽；关闭、top/ps、简洁模式均可选。
- 验证真实网络报价、分时/五日与日/周/月 K 线、量能、均线图例、成本线及无数据/断网提示。
- 验证返回与退出、退出后终端回显和光标恢复；`--settings`/`--market` 直接进入对应页面。

截图必须来自当前构建在真实终端内的运行结果，使用 `--data-dir` 隔离配置与公开证券演示自选，在线获取报价和图表；不要使用用户凭据、私有持仓或人工填充行情。当前终端截图以 `docs/screenshots/terminal-*.png` 命名，旧桌面 PNG 保留为历史资料。

`docs/behavior-parity.md`、`docs/architecture.md` 与旧验证记录仍包含桌面版本历史，涉及 GPUI 窗口、托盘和全局热键的段落不适用于当前 Ratatui 运行时。
