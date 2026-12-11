# Rust 开发与验证

## 环境

固定 Rust 1.100.0，edition 2024；界面固定 `gpui-kit = 0.13.0`，默认 GPUI Pre。`rust-toolchain.toml` 与 `Cargo.lock` 随项目提交，不追踪 UI 仓库 main。

macOS 需要 Xcode（含 Metal 编译工具）及 Command Line Tools。Windows 使用 Visual Studio 2022 C++ Build Tools、Windows SDK 和 MSVC Rust target。GPUI 需要可用 GPU/图形驱动，系统框架属于正常原生构建依赖。当前发布与原生 CI 构建目标为 macOS arm64 和 Windows x86_64。

## gotdx-rs 依赖

行情协议与连接池来自 vendored 的 gotdx Rust 客户端：`vendor/gotdx-rs`（上游 `log2c/gotdx` 的 `rust-port` 分支，MIT）。它作为独立 Cargo workspace 保留，根 workspace 通过 `exclude` 排除它，`crates/tdx` 以 path 依赖引入。

本地只保留 `VENDORED.md` 中列出的少量补丁：代理/网卡拨号器、取消时丢弃半读连接、公开 `execute_protocol`、保留 MAC 分时未分组原始点、连接池预填充/等待窗口，以及关闭上游默认的期货日历特性。升级步骤：

```sh
rm -rf vendor/gotdx-rs
cp -R /path/to/gotdx/rust vendor/gotdx-rs
rm -rf vendor/gotdx-rs/target
# 重新应用 VENDORED.md 的补丁，然后：
cargo test --manifest-path vendor/gotdx-rs/Cargo.toml --workspace --exclude xtask
```

## 构建与运行

```sh
cargo build -p mystocks --locked
cargo run -p mystocks --locked
```

隔离目录不会读取真实 settings.ini/data.yaml，并禁用自动云同步与自动更新检查：

```sh
cargo run -p mystocks --locked -- --data-dir /tmp/mystocks-dev --offline --settings
cargo run -p mystocks --locked -- --data-dir /tmp/mystocks-dev --market --no-cloud-sync
cargo run -p mystocks --locked -- --data-dir /tmp/mystocks-dev --check
```

`--check --offline` 只验证配置和自选；在线 `--check` 验证真实行情链路，不打开窗口。失败返回非零退出码。调试时不要把真实凭证复制到示例或日志。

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
cargo test --manifest-path vendor/gotdx-rs/Cargo.toml --workspace --exclude xtask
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

两个平台固定构建该提交；发布前再次检查标签，缺失时创建 annotated 标签，然后创建 Release 并上传两个 ZIP。附件同名且 SHA-256 相同则视为成功，内容不同则失败；Release 先以 draft 创建，确认资产齐全后公开。发布新版本需先提升 `Cargo.toml` 版本（同步 `Cargo.lock` 与 README），再推送标签或手动运行工作流；已发布版本不能复用。

## 桌面验收

在两种桌面上分别验证：透明/阅读主题、置顶/置底、托盘常驻、热键冲突、物理 Ctrl/Command、穿透点击、拖动/右键/双击/悬停、日周月切换、图表滚轮与 pinch、多屏负坐标及缩放、退出与重新启动。关闭窗口不等于退出应用。

普通图表（分时、日/周/月等）共用 `ui/chartWindowRect` 的逻辑坐标位置和尺寸，默认 `(120,120,810,510)`，最小 `540×340`，内容比例固定为 `27:17`；旧尺寸在恢复时归一化，Windows 拖动通过原生候选矩形约束，macOS 使用内容比例约束；拖动或缩放经 Geometry 队列静默保存，关闭重开和重启后恢复，越界时沿用屏幕 clamp。缺少历史或尺寸无效时回退默认值。悬停图表默认 `540×340`，保持不可缩放及贴靠悬浮窗，不写入普通图表几何。几何保存与普通设置草稿隔离，在途设置保存完成时保留较新的图表几何，不产生保存提示或网络重配。

设置窗口默认 `840×595`、最小 `816×578`，允许按 `24:17` 内容比例拖动缩放；列表区域独立滚动。图表接近最小尺寸时使用紧凑布局，但保留普通详情的命令语义。多屏悬停预览优先读取浮窗实时所属显示器，在该屏工作区内先右后左摆放，并向 GPUI 显式传递同一 display ID。

业务与数据兼容验收记录在 [behavior-parity.md](behavior-parity.md)，架构约束见 [architecture.md](architecture.md)。
