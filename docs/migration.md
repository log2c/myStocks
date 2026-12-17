# 配置与自选数据持久化

运行时配置保存在平台配置目录的 `config.toml`，自选与分组保存在 `~/.myStocks/watchlist.yaml`。隔离运行目录分别使用 `config/config.toml` 与 `data/watchlist.yaml`。

配置由领域配置类型序列化为 TOML；自选由领域 Watchlist 类型序列化为 YAML。两种格式都不兼容旧 Qt INI 或旧 YAML 结构，不执行自动迁移。格式错误或字段类型不符时保留原文件并报告错误。写入采用同目录临时文件、锁、原子替换及 `.bak` 备份。

证券标识使用当前规范 `SecurityId` 语义。已支持证券照常读取；新类型文档中可解析的未支持证券仍以领域占位符保留，不会按旧格式推断映射。行情令牌仅在启用记住令牌时持久化。

Gist 同步只传输 `watchlist.yaml`，不上传配置、网络凭据或本地常用指数设置。
