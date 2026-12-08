# 期货交易日历

`futures-trade-calendar.db.gz` 为原 gotdx 所带 SQLite 交易日历的 gzip 压缩资产，Rust 运行时直接以内存只读方式加载，不在用户目录写入数据库。

- 来源：`bensema/gotdx` 固定实现参考 `d2b25b9`。
- 原 SQLite SHA-256：`04ad17113bdcc49c22ac0d4d32e487de23fb0d4a58d71fae1cbf0dea7907ca22`。
- 原大小：3,923,968 bytes；压缩后：531,706 bytes。
- 交易所：SHFE、DCE、CZCE、CFFEX、INE。
- 当前记录覆盖到 2027-12-31。缺失交易日返回错误，禁止猜测自然日前一日。

夜盘 21:00 后映射到 `pretrade_date`，凌晨至 05:00 映射到其后一个自然日；跨周末和长假使用同一条交易日记录。日/周/月 K 线的 00:00 保留服务器交易日含义。连续合约先规范 `L8` 后缀再识别品种交易所。

更新流程：从经过核实的同一数据来源取得新版数据库；核对 schema `futures_trade_calendar(exchange,cal_date,is_open,pretrade_date,...)`、交易所、日期范围和样本；用 `gzip -n -9` 生成确定性压缩文件替换本资产；更新此文档的 SHA-256、大小与覆盖范围，并运行 `cargo test -p mystocks-tdx --locked`。不得从运行中的用户数据库或未知下载直接执行脚本。

来源许可声明见上层 `LICENSE`（保留 gotdx MIT 版权）；项目其他代码仍使用根目录 LICENSE。
