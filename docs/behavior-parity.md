# 行为迁移与验收清单

本清单以 `feat/rust` 实施基线 d512531f 的源码和测试为对照。实际执行结果见 [rust-validation.md](rust-validation.md)：151 项回归通过，格式检查与全工作区严格 Clippy 通过，真实行情读取 1049 根 K 线，期货夜盘另行联网验证通过。下表的“待验收”专指尚未完成的桌面交互和平台组合。

| 功能 | 旧实现入口 | Rust 实现 | 验证方式 |
|---|---|---|---|
| 证券身份、旧编码/科创指数 | watchlist_utils / config_manager | domain/security、infrastructure/config/storage | 离线迁移和持久化测试 |
| 报价合并、成本、reset/partial | quote_model | domain/quote、application/presentation、apps/services/quotes | 领域与组装回归 |
| 竞价/昨收/交易时钟 | app_controller、bridge/main | domain/chart/sessions、tdx/projection、application/runtime | 固定时钟与服务端戳测试 |
| 连接池 / 换站 / epoch | bridge/lanes、servers | vendored gotdx-rs、tdx/client | 本地模拟服务、取消、重建池回归 |
| 独立 0x0547 价格推送 | bridge/push | tdx/push、tdx/wire、apps/services/quotes | 固定捕获报文、碎片/变长整数测试、真实链路诊断 |
| 分时 0x123E / 完整分钟量 | bridge/main、timeline_popup | tdx/map/projection、domain/chart/volume、ui-gpui/charts | 字段映射、领域计算与桌面绘制验收 |
| 日周月 / 1049 历史 / 单位 | bridge/main、daily_kline_chart | tdx/map/projection、domain/chart | 映射分页与均线预热测试 |
| 平移、锚点缩放、pinch、刷新保持 | daily_kline_indicators / widget | domain/chart/view、ui-gpui/charts | 算法回归 + macOS/Windows 原生输入待验收 |
| 主悬浮窗布局与列 | floating_window | ui-gpui/floating | 真实渲染、原生尺寸/透明度/层级已验证；完整桌面输入组合待验收 |
| 首列延迟悬停、双击、右键、拖动 | floating_window、right_click_close | ui-gpui/floating/charts/windows | 真实桌面输入待验收 |
| 置顶/置底、穿透、Dock/Space | 原生 Qt 辅助函数 | platform/window/modifiers、ui-gpui/windows | 平台逻辑测试；真实窗口行为待验收 |
| 大盘宽度/历史/15:00 | bridge/market_timeline、quote_provider | tdx/market、apps/services/market | 固定样本、部分失败、真实连通性 |
| THS 分布/成交额/热度/涨跌停池 | quote_provider、limit_pool_provider | infrastructure/ths | 端点解析及本地分页模拟 |
| 分组、自选、成本编辑、排序 | settings_dialog、app_controller | domain/watchlist、application/runtime、ui-gpui/settings | 领域/状态机/文件事务 + 界面待验收 |
| Qt INI 和 YAML 兼容 | config_manager | infrastructure/qt_ini/config/storage | 真实 Qt 样本、往返、坏文档及隐藏项测试 |
| 网卡、代理及 UA | network_utils、bridge/proxy | platform/network、infrastructure/http、tdx/network（gotdx Connector） | 互斥、绑定失败、代理协议、本地模拟 |
| Gist 手动/自动 | settings_dialog、app_controller | infrastructure/gist、application/runtime | 模拟 HTTP；不使用真实凭证测试上传 |
| 更新、版本比较、加速下载 | updater、update_dialog | infrastructure/updater、application/runtime、ui-gpui | 版本/平台选择/取消/截断模拟 |
| 托盘、热键、单实例 | app_controller、main | platform/tray/hotkey/instance | 纯逻辑与临时锁；真实系统菜单/焦点待验收 |
| 日志与关闭 | app_logging、crash_logging | infrastructure/logging、apps/services | 脱敏、有界队列、排空与关闭测试 |
| 原生交付 | CMake、Qt deploy、Go shared | Cargo、scripts/package-*、Rust CI | Mac包签名/包内启动通过；Windows平台层跨编译通过，完整GUI真机待验收 |

旧 Qt/Go 源码及原测试已在 1.0.0-beta.8 之后从工作树移除，完整历史仍保留在 Git 中（提交 `223fe29` 及之前）。Cargo 构建从未加载它们；如需对照旧实现，用 `git show 223fe29:src/...` 等方式查阅。下表的“旧实现入口”保留为历史定位参考。

测试命令及环境限制见 [rust-development.md](rust-development.md)。所有测试结果须记录实际运行输出，不能用静态审阅或未运行的 CI 配置代替。
