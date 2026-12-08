# 旧版本数据迁移

Rust 版本保持已有用户数据位置和语义。启动读取当前配置时会兼容历史键和证券代码，不要求手动转换文件。迁移/保存前备份，错误原文保持不动。

| 内容 | 位置与兼容方式 |
|---|---|
| 自选和分组 | `~/.myStocks/data.yaml`，包含股票、名称、成本、组及组内顺序、`group_all_position` |
| macOS 设置 | 通常 `~/Library/Caches/myStocks/myStocks/settings.ini`，兼容 Qt QStandardPaths 组织/应用名 |
| Windows 设置 | 通常 `%LOCALAPPDATA%/myStocks/myStocks/cache/settings.ini` |
| Linux 历史设置 | `$XDG_CONFIG_HOME/myStocks/myStocks.conf` 或 `~/.config/myStocks/myStocks.conf`；原生桌面支持范围见开发说明 |
| 索引 | `watch/indexes` 独立于 YAML；科创50与科创综指分别保留 |
| Gist | 仅同步 data.yaml，未同步 INI、网络或常用指数设置 |

普通设置读取 `cfg` 优先，历史 `general`/`General` 回退；UI、日志、同步保留原分组。颜色、矩形、列表支持 Qt 类型编码。旧字体粗细、UA 模式、右键关闭、SOCKS 类型、空均线选择等有对应迁移。

股票身份保存为 `tdx:main|ex:市场号:证券代码`。旧 `1.600519`、港股和已知指数编码会映射；无法确认来源的旧条目保留且隐藏，不推测为另一只证券。保存自选或分组时不会删除这些条目。

选中网卡与远端代理互斥，旧配置两者都有时网卡优先，代理参数保留。选中网卡失效直接报错。令牌默认仅会话保留，只有明确记住后持久化，认证信息不会进入请求日志。

设置窗口普通更改保存后生效；“保存自选”、市场页面加减自选和手动同步立即写入。取消设置不会撤销已完成的独立保存或同步。

调试或对比版本请使用 `--data-dir <新目录>`，避免多个版本同时修改同一套文件。旧 C++/Qt 和 Go 实现的历史保留在 Git；Rust 运行时不加载旧桥接动态库。
