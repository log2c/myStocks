# Rust 开发与验证

## 环境

固定 Rust 1.100.0，edition 2024；界面固定 `gpui-kit = 0.13.0`，默认 GPUI Pre。`rust-toolchain.toml` 与 `Cargo.lock` 随项目提交，不追踪 UI 仓库 main。

macOS 需要 Xcode（含 Metal 编译工具）及 Command Line Tools。Windows 使用 Visual Studio 2022 C++ Build Tools、Windows SDK 和 MSVC Rust target。GPUI 需要可用 GPU/图形驱动，系统框架属于正常原生构建依赖。当前 CI 目标为 macOS arm64/x86_64 和 Windows x86_64。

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

## 桌面验收

在两种桌面上分别验证：透明/阅读主题、置顶/置底、托盘常驻、热键冲突、物理 Ctrl/Command、穿透点击、拖动/右键/双击/悬停、日周月切换、图表滚轮与 pinch、多屏负坐标及缩放、退出与重新启动。关闭窗口不等于退出应用。

业务与数据兼容验收记录在 [behavior-parity.md](behavior-parity.md)，架构约束见 [architecture.md](architecture.md)。
