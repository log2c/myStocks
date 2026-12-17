# Rust 开发与验证

## 环境

固定 Rust 1.100.0，edition 2024；界面固定 `gpui-kit = 0.13.0`，默认 GPUI Pre。`rust-toolchain.toml` 与 `Cargo.lock` 随项目提交，不追踪 UI 仓库 main。

macOS 需要 Xcode（含 Metal 编译工具）及 Command Line Tools。Windows 使用 Visual Studio 2022 C++ Build Tools、Windows SDK 和 MSVC Rust target。GPUI 需要可用 GPU/图形驱动，系统框架属于正常原生构建依赖。当前发布与原生 CI 构建目标为 macOS arm64 和 Windows x86_64。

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

`--check --offline` 只验证配置和自选；在线 `--check` 验证真实行情链路，不打开窗口。失败返回非零退出码。调试时不要把真实凭证复制到示例或日志。

`--settings` 只打开原生设置窗口，不自动打开悬浮行情窗；设置页中的“终端显示”与“悬浮窗外观”是同级页面。普通启动仍遵循配置中的悬浮窗启动选项。

默认 TUI 快捷键：`1`–`9`/`0` 切换底部分组，方向键或 `j`/`k` 选择股票，Enter 打开图表；图表页用 `t`/`5`/`d`/`w`/`m` 切换分时/五日/日K/周K/月K，Esc 返回，`r` 刷新，`q` 退出。终端显示设置可逐列配置默认文字色或涨跌颜色。

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build -p mystocks --release --locked
```

领域和网络服务可分别测试，不需要打开桌面窗口：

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

脚本只生成本地产物，未运行发布或上传。macOS 默认 ad-hoc 签名，不代表 Developer ID 签名或公证。Windows 需要按实际运行环境检查系统运行库。发布资产保留 macos/windows 关键字，同时标识 CPU，避免下载错误架构。

## 发布

`release-build.yml` 同时接受 `v*` 标签推送和手动 `workflow_dispatch`。两者都先由 `scripts/release.sh resolve` 读取构建提交中的 workspace 版本，要求标签等于 `v<版本>`，并检查远端同名标签不存在或已指向同一提交，否则在构建前失败，绝不移动既有标签或覆盖既有附件。

推荐流程：提升版本后先推送分支，再用开发者账号推送 annotated 标签，由标签推送触发工作流（`resolve` 会校验标签与提交一致）。`create-release` 任务里的 `GITHUB_TOKEN` 属于 GitHub App，当构建提交不是分支最新提交且其后的提交改过 `.github/workflows/` 时，App 无法创建指向该提交的标签（会报 `refusing to allow a GitHub App to create or update workflow ... without workflows permission`）；因此不要依赖手动运行来补建标签，先推标签最稳妥。

两个平台固定构建该提交；发布前再次检查标签，缺失时创建 annotated 标签，然后创建 Release 并上传两个 ZIP。附件同名且 SHA-256 相同则视为成功，内容不同则失败；Release 先以 draft 创建，确认资产齐全后公开。发布新版本需先提升 `Cargo.toml` 版本（同步 `Cargo.lock` 与 README），在根目录 `CHANGELOG.md` 添加对应 `## <版本>` 小节，再推送分支和 annotated 标签。发布脚本只将当前版本小节作为 Release notes；缺少时使用 GitHub 自动生成 notes。已发布版本不能复用。

## 桌面验收

在两种桌面上分别验证：透明/阅读主题、置顶/置底、托盘常驻、热键冲突、物理 Ctrl/Command、穿透点击、拖动/右键/双击/悬停、日周月切换、图表滚轮与 pinch、多屏负坐标及缩放、退出与重新启动。关闭窗口不等于退出应用。

普通图表（分时、日/周/月等）共用 `ui/chartWindowRect` 的逻辑坐标位置和尺寸，默认 `(120,120,810,510)`，最小 `540×340`，内容比例固定为 `27:17`；旧尺寸在恢复时归一化，Windows 拖动通过原生候选矩形约束，macOS 使用内容比例约束；拖动或缩放经 Geometry 队列静默保存，关闭重开和重启后恢复，越界时沿用屏幕 clamp。缺少历史或尺寸无效时回退默认值。悬停图表默认 `540×340`，保持不可缩放及贴靠悬浮窗，不写入普通图表几何。几何保存与普通设置草稿隔离，在途设置保存完成时保留较新的图表几何，不产生保存提示或网络重配。

设置窗口默认 `840×595`、最小 `816×578`，允许按 `24:17` 内容比例拖动缩放；列表区域独立滚动。图表接近最小尺寸时使用紧凑布局，但保留普通详情的命令语义。多屏悬停预览优先读取浮窗实时所属显示器，在该屏工作区内先右后左摆放，并向 GPUI 显式传递同一 display ID。

业务与数据兼容验收记录在 [behavior-parity.md](behavior-parity.md)，架构约束见 [architecture.md](architecture.md)。
