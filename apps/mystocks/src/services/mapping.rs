//! Concrete adapters between the application ports and the domain/TDX DTOs.

use mystocks_application::{
    ports::{ChartData, ServiceError, ServiceResult},
    ui::{
        Candle, Cell, ChartPeriod, ChartTradePeriod, QuoteRow, RankedRow, TimelinePoint,
        TimelineSession, Tone,
    },
};
use mystocks_domain::{
    Config, MarketBreadthCounts, MarketFamily, QuotePatch, QuoteSnapshot, SecurityId, WatchItem,
};
use mystocks_infrastructure::eastmoney::EastMoneyMemberItem;
use mystocks_tdx::{self as tdx, Field, FieldBitmap};
use std::{collections::BTreeSet, time::Duration};

pub(super) fn symbol(id: &SecurityId) -> ServiceResult<tdx::Symbol> {
    let family = match id.family() {
        MarketFamily::Main => tdx::MarketFamily::Main,
        MarketFamily::Ex => tdx::MarketFamily::Extended,
        MarketFamily::Legacy => {
            return Err(ServiceError::new(format!(
                "旧来源尚无经过验证的通达信映射：{id}"
            )));
        }
    };
    tdx::Symbol::new(family, id.market(), id.symbol()).map_err(tdx_error)
}

pub(super) fn security(symbol: &tdx::Symbol) -> ServiceResult<SecurityId> {
    SecurityId::new(
        match symbol.family {
            tdx::MarketFamily::Main => MarketFamily::Main,
            tdx::MarketFamily::Extended => MarketFamily::Ex,
        },
        symbol.market,
        &symbol.code,
    )
    .map_err(|error| ServiceError::new(error.to_string()))
}

pub(super) fn tdx_error(error: tdx::Error) -> ServiceError {
    ServiceError {
        retryable: error.is_transport(),
        message: format!("通达信：{error}"),
    }
}

pub(super) fn infrastructure_error(error: mystocks_infrastructure::Error) -> ServiceError {
    use mystocks_infrastructure::Error;
    let retryable = matches!(
        error,
        Error::Network { .. }
            | Error::HttpStatusReason {
                status: 408 | 429 | 500..=599,
                ..
            }
            | Error::ConcurrentModification(_)
    );
    ServiceError {
        message: error.to_string(),
        retryable,
    }
}

pub(super) fn quote_bitmap(include_breadth: bool) -> FieldBitmap {
    let mut bits: BTreeSet<_> = FieldBitmap::quotes().bits().collect();
    bits.insert(Field::DecimalPoint as u8);
    if include_breadth {
        bits.extend(FieldBitmap::breadth().bits());
    }
    FieldBitmap::from_bits(bits)
}

pub(super) fn quote_patch(raw: &tdx::RawQuote, item: &WatchItem) -> QuotePatch {
    let quote = tdx::projection::quote(raw, tdx::projection::china_now());
    QuotePatch {
        security: item.security.clone(),
        name: tdx::projection::instrument_name(&raw.symbol, &quote.name),
        price: mystocks_domain::finite(quote.price),
        pct: mystocks_domain::finite(quote.percent),
        change: mystocks_domain::finite(quote.change),
        cost: item.cost,
        rise_speed: mystocks_domain::finite(quote.rise_speed),
        pre_close: mystocks_domain::positive(quote.previous_close),
        reset_data: Some(quote.reset_data),
        updated_at_ms: quote.updated_at.map(tdx::projection::china_timestamp),
        partial: false,
    }
}

pub(super) fn push_patch(quote: &tdx::PushQuote) -> ServiceResult<QuotePatch> {
    Ok(QuotePatch {
        price: mystocks_domain::positive(Some(quote.price)),
        pct: mystocks_domain::finite(quote.percent),
        change: mystocks_domain::finite(quote.change),
        pre_close: mystocks_domain::positive(quote.previous_close),
        updated_at_ms: Some(quote.updated_at_ms),
        ..QuotePatch::price_only(security(&quote.symbol)?, Some(quote.price))
    })
}

pub(super) fn breadth(value: &tdx::Breadth) -> MarketBreadthCounts {
    MarketBreadthCounts {
        up_count: Some(value.up),
        flat_count: Some(value.flat),
        down_count: Some(value.down),
        limit_up_count: value.limit_up,
        limit_down_count: value.limit_down,
        last_updated_at_ms: value.updated_at_ms,
    }
}

pub(super) fn timeline(value: tdx::Timeline) -> ChartData {
    let trade_periods = if !value.trade_periods.is_empty() {
        value
            .trade_periods
            .iter()
            .map(|period| ChartTradePeriod {
                begin_ms: tdx::projection::china_timestamp(period.begin),
                end_ms: tdx::projection::china_timestamp(period.end),
            })
            .collect()
    } else {
        let market = if value.symbol.family == tdx::MarketFamily::Main {
            mystocks_domain::TimelineMarket::Ashare
        } else if value.symbol.is_hong_kong() {
            mystocks_domain::TimelineMarket::HongKong
        } else {
            mystocks_domain::TimelineMarket::Unknown
        };
        mystocks_domain::TradingSchedule::for_market(market, false)
            .periods_on(value.date)
            .into_iter()
            .map(|period| ChartTradePeriod {
                begin_ms: period.begin.timestamp_millis(),
                end_ms: period.end.timestamp_millis(),
            })
            .collect()
    };
    let cross_date = value
        .points
        .iter()
        .any(|point| point.time.date() != value.date);
    ChartData {
        instrument_name: value
            .name
            .as_deref()
            .and_then(|name| tdx::projection::instrument_name(&value.symbol, name)),
        pre_close: value.previous_close,
        timeline_high: value.high,
        timeline_low: value.low,
        quote_updated_at_ms: value.updated_at.map(tdx::projection::china_timestamp),
        trade_periods,
        timeline: value
            .points
            .into_iter()
            .map(|point| TimelinePoint {
                timestamp: tdx::projection::china_timestamp(point.time),
                label: point
                    .time
                    .format(if cross_date { "%m-%d %H:%M" } else { "%H:%M" })
                    .to_string(),
                price: point.price,
                average: point.average,
                volume: f64::from(point.volume),
            })
            .collect(),
        ..ChartData::default()
    }
}

/// 多日只聚合真实返回的数据；每日映射仍由单日分时负责。
pub(super) fn timeline_days(mut values: Vec<tdx::Timeline>) -> ChartData {
    values.sort_by_key(|value| value.date);
    let mut result = ChartData::default();
    for (index, value) in values.into_iter().enumerate() {
        let date = value.date.format("%Y-%m-%d").to_string();
        // 使用点自己的自然日，不能用期货交易日覆盖夜盘日期。
        let labels: Vec<_> = value
            .points
            .iter()
            .map(|point| point.time.format("%m-%d %H:%M").to_string())
            .collect();
        let mut day = timeline(value);
        if day.instrument_name.is_some() {
            result.instrument_name = day.instrument_name.take();
        }
        if index == 0 {
            result.pre_close = day.pre_close;
        }
        let begin = day
            .trade_periods
            .first()
            .map(|period| period.begin_ms)
            .or_else(|| day.timeline.first().map(|point| point.timestamp));
        let end = day
            .trade_periods
            .last()
            .map(|period| period.end_ms)
            .or_else(|| day.timeline.last().map(|point| point.timestamp));
        if let Some((begin_ms, end_ms)) = begin.zip(end) {
            result.timeline_sessions.push(TimelineSession {
                date,
                begin_ms,
                end_ms,
                previous_close: day.pre_close,
            });
        }
        for (point, label) in day.timeline.iter_mut().zip(labels) {
            point.label = label;
        }
        result.quote_updated_at_ms = day.quote_updated_at_ms;
        result.timeline.extend(day.timeline);
        result.trade_periods.extend(day.trade_periods);
    }
    // 单日快照 high/low 不是五日极值，UI 从全部实际价格点回退。
    result.timeline_high = None;
    result.timeline_low = None;
    result
}

pub(super) fn klines(value: tdx::KlineSeries) -> ServiceResult<ChartData> {
    let candles: Vec<_> = value
        .bars
        .into_iter()
        .filter_map(|bar| {
            let (open, high, low, close) = (
                mystocks_domain::positive(bar.open)?,
                mystocks_domain::positive(bar.high)?,
                mystocks_domain::positive(bar.low)?,
                mystocks_domain::positive(bar.close)?,
            );
            if high < low || high < open.max(close) || low > open.min(close) {
                return None;
            }
            Some(Candle {
                timestamp: tdx::projection::china_timestamp(bar.time),
                label: bar.time.format("%Y-%m-%d").to_string(),
                open,
                high,
                low,
                close,
                volume: mystocks_domain::finite(bar.volume)
                    .filter(|v| *v >= 0.0)
                    .unwrap_or(0.0),
                amount: mystocks_domain::finite(bar.amount),
                turnover: mystocks_domain::finite(bar.turnover),
                pre_close: mystocks_domain::positive(bar.previous_close),
            })
        })
        .collect();
    if candles.is_empty() {
        return Err(ServiceError::new("通达信未返回有效的 K 线 OHLC 数据"));
    }
    Ok(ChartData {
        instrument_name: value
            .name
            .as_deref()
            .and_then(|name| tdx::projection::instrument_name(&value.symbol, name)),
        pre_close: candles.last().and_then(|bar| bar.pre_close),
        candles,
        total_shares: value.shares.total,
        float_shares: value.shares.float,
        ..ChartData::default()
    })
}

pub(super) fn kline_period(period: ChartPeriod) -> tdx::KlinePeriod {
    match period {
        ChartPeriod::Week => tdx::KlinePeriod::Weekly,
        ChartPeriod::Month => tdx::KlinePeriod::Monthly,
        _ => tdx::KlinePeriod::Daily,
    }
}

pub(super) fn kline_adjustment(raw: &str) -> tdx::Adjustment {
    match mystocks_domain::normalize_kline_adjustment(raw) {
        "none" => tdx::Adjustment::None,
        "backward" => tdx::Adjustment::Backward,
        _ => tdx::Adjustment::Forward,
    }
}

pub(super) fn ranked(value: tdx::RankItem) -> RankedRow {
    RankedRow {
        code: value.symbol.canonical(),
        name: value.name,
        price: value.price,
        pct: value.percent,
        net_inflow: value.main_net_inflow,
        year_pct: value.year_percent,
        market_cap: value.market_cap,
        turnover: value.turnover,
        board: value.symbol.family == tdx::MarketFamily::Main
            && value.symbol.code.starts_with("88"),
        ..RankedRow::default()
    }
}

/// 东方财富板块成分：把 f13 市场编号换成 TDX 规范代码后复用排行榜行结构。
pub(super) fn eastmoney_member(value: EastMoneyMemberItem) -> RankedRow {
    RankedRow {
        code: member_code(value.market, &value.code),
        name: value.name,
        price: value.price,
        pct: value.pct,
        market_cap: value.market_cap,
        year_pct: value.year_pct,
        ..RankedRow::default()
    }
}

/// 东方财富 f13：0=深/北、1=沪、2=北。北交所代码必须落到 TDX market 2，
/// 否则报价、涨跌停与成本价都会被当成深市/沪市证券。
fn member_code(market: Option<u16>, symbol: &str) -> String {
    let symbol = symbol.trim().to_ascii_uppercase();
    let market = match market {
        Some(2) => Some(2),
        Some(1) => Some(1),
        Some(0) => Some(if is_beijing_symbol(&symbol) { 2 } else { 0 }),
        _ => None,
    };
    market
        .and_then(|market| SecurityId::new(MarketFamily::Main, market, &symbol).ok())
        .map(|id| id.canonical())
        .or_else(|| SecurityId::parse(&symbol).ok().map(|id| id.canonical()))
        .unwrap_or(symbol)
}

fn is_beijing_symbol(symbol: &str) -> bool {
    symbol.len() == 6
        && symbol.bytes().all(|c| c.is_ascii_digit())
        && (symbol.starts_with(['4', '8']) || symbol.starts_with("92"))
}

fn tone(value: Option<f64>) -> Tone {
    match value {
        Some(value) if value > 0.0 => Tone::Up,
        Some(value) if value < 0.0 => Tone::Down,
        _ => Tone::Neutral,
    }
}
fn cell(value: Option<f64>, digits: usize, signed: bool, suffix: &str, color: Tone) -> Cell {
    let value = mystocks_domain::finite(value);
    let text = match value {
        Some(value) if value > 0.0 && signed => format!("+{value:.digits$}{suffix}"),
        Some(value) => format!("{value:.digits$}{suffix}"),
        None => "--".into(),
    };
    Cell {
        text,
        tone: color,
        value,
    }
}
pub(super) fn index_row(value: &QuoteSnapshot) -> QuoteRow {
    let color = if value.reset_data {
        Tone::Neutral
    } else {
        tone(value.pct)
    };
    let pct = if value.reset_data { None } else { value.pct };
    let change = if value.reset_data { None } else { value.change };
    QuoteRow {
        code: value.security.canonical(),
        name: value.name.clone(),
        is_index: true,
        flash: false,
        cells: vec![
            Cell {
                text: value.security.symbol().into(),
                ..Cell::default()
            },
            Cell {
                text: value.name.clone(),
                ..Cell::default()
            },
            cell(value.price, 3, false, "", color),
            cell(pct, 2, true, "%", color),
            cell(change, 3, true, "", color),
            Cell {
                text: value.indicator().symbol().into(),
                tone: color,
                value: Some(f64::from(value.indicator().level())),
            },
            cell(value.cost, 3, false, "", Tone::Neutral),
            cell(
                value.cost_return_pct(),
                2,
                true,
                "%",
                tone(value.cost_return_pct()),
            ),
            cell(value.breakeven_gain_pct(), 2, false, "%", Tone::Warning),
            cell(None, 2, true, "%", Tone::Neutral),
        ],
    }
}

pub(super) fn tdx_config(config: &Config) -> ServiceResult<tdx::Config> {
    let mut network = config.network.clone();
    network.normalize();
    network
        .validate()
        .map_err(|error| ServiceError::new(error.to_string()))?;
    let mut result = tdx::Config {
        main: server_pool(
            config.tdx.main_auto_select,
            &config.tdx.main_server,
            &config.tdx.main_server_pool,
            tdx::default_main_servers(),
        )?,
        extended: server_pool(
            config.tdx.ex_auto_select,
            &config.tdx.ex_server,
            &config.tdx.ex_server_pool,
            tdx::default_extended_servers(),
        )?,
        ..Default::default()
    };
    if !network.network_interface.is_empty() {
        let interface = mystocks_platform::network::resolve_interface(&network.network_interface)
            .map_err(|error| ServiceError::new(format!("网卡绑定失败：{error}")))?;
        result.network.interface = Some(interface.stable_id);
    } else if network.proxy_active() {
        let credentials = (!network.proxy_user.is_empty() || !network.proxy_password.is_empty())
            .then(|| tdx::Credentials {
                username: tdx::SecretString::new(&network.proxy_user),
                password: tdx::SecretString::new(&network.proxy_password),
            });
        let host = network.proxy_host.trim_matches(['[', ']']).to_owned();
        result.network.proxy = if network.proxy_type == "socks5" {
            tdx::Proxy::Socks5 {
                host,
                port: network.proxy_port as u16,
                credentials,
                remote_dns: true,
            }
        } else {
            tdx::Proxy::HttpConnect {
                host,
                port: network.proxy_port as u16,
                credentials,
            }
        };
    }
    result.push.refresh_interval =
        Duration::from_millis(config.refresh.poll_ms.clamp(500, 10000) as u64);
    result.validate().map_err(tdx_error)?;
    Ok(result)
}

fn server_pool(
    automatic: bool,
    selected: &str,
    addresses: &[String],
    defaults: Vec<tdx::Server>,
) -> ServiceResult<tdx::ServerPool> {
    if !automatic {
        if selected.trim().is_empty() {
            return Err(ServiceError::new("手动行情节点尚未选择地址"));
        }
        return tdx::Server::parse(selected)
            .map(tdx::ServerPool::fixed)
            .map_err(tdx_error);
    }
    let mut seen = BTreeSet::new();
    let mut servers = Vec::new();
    for address in addresses {
        let mut server = tdx::Server::parse(address).map_err(tdx_error)?;
        if server.name.is_empty()
            && let Some(default) = defaults
                .iter()
                .find(|default| default.address() == server.address())
        {
            server.name = default.name.clone();
        }
        if seen.insert(server.address()) {
            servers.push(server);
        }
    }
    Ok(tdx::ServerPool::custom(if addresses.is_empty() {
        defaults
    } else {
        servers
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn configured_pools_never_add_hidden_fallbacks_and_secrets_are_redacted() {
        let mut config = Config::default();
        config.tdx.main_server_pool = vec!["127.0.0.1:17709".into(), "127.0.0.1:17709".into()];
        config.network.proxy_type = "socks5".into();
        config.network.proxy_host = "localhost".into();
        config.network.proxy_port = 1080;
        config.network.proxy_user = "private-user".into();
        config.network.proxy_password = "private-password".into();
        let mapped = tdx_config(&config).unwrap();
        assert_eq!(mapped.main.servers.len(), 1);
        assert_eq!(mapped.main.servers[0].port, 17709);
        assert!(!format!("{mapped:?}").contains("private-password"));
        config.tdx.main_auto_select = false;
        assert!(tdx_config(&config).is_err());
        config.tdx.main_server = "127.0.0.2:17709".into();
        assert_eq!(
            tdx_config(&config).unwrap().main.servers[0].host,
            "127.0.0.2"
        );
    }

    #[test]
    fn quote_patch_uses_only_real_api_names_without_watch_item_fallback() {
        for api_symbol in [
            tdx::Symbol::main(1, "600519").unwrap(),
            tdx::Symbol::extended(31, "00700").unwrap(),
            tdx::Symbol::extended(30, "AGL8").unwrap(),
        ] {
            let item = WatchItem {
                security: security(&api_symbol).unwrap(),
                name: "我的自选别名".into(),
                cost: Some(80.0),
            };
            let mut raw = tdx::RawQuote {
                symbol: api_symbol.clone(),
                name: String::new(),
                fields: BTreeMap::from([
                    (Field::Close as u8, tdx::RawValue::Float(Some(101.0))),
                    (Field::PreClose as u8, tdx::RawValue::Float(Some(100.0))),
                ]),
            };
            for name in [
                String::new(),
                " \t\u{3000}".into(),
                format!(" {} ", api_symbol.code),
                api_symbol.code.to_ascii_lowercase(),
                api_symbol.canonical(),
                format!(" {} ", api_symbol.canonical().to_ascii_uppercase()),
                "tdx:unknown-placeholder".into(),
            ] {
                raw.name = name;
                let patch = quote_patch(&raw, &item);
                assert_eq!(patch.name, None, "{api_symbol}: {:?}", raw.name);
                assert_eq!(patch.price, Some(101.0));
                assert_eq!(patch.pre_close, Some(100.0));
                assert_eq!(patch.cost, item.cost);
            }
            raw.name = " \t测试API名称\u{3000}".into();
            assert_eq!(
                quote_patch(&raw, &item).name.as_deref(),
                Some("测试API名称")
            );
        }
    }

    #[test]
    fn price_push_preserves_name_speed_and_cost_in_domain_merge() {
        let id = SecurityId::parse("sh600519").unwrap();
        let mut snapshot = QuoteSnapshot::from_watch_item(&WatchItem {
            security: id.clone(),
            name: "茅台".into(),
            cost: Some(150.0),
        });
        snapshot.rise_speed = Some(0.3);
        let patch = push_patch(&tdx::PushQuote {
            symbol: symbol(&id).unwrap(),
            price: 200.0,
            previous_close: Some(190.0),
            change: Some(10.0),
            percent: Some(10.0 / 190.0 * 100.0),
            updated_at_ms: 42,
        })
        .unwrap();
        snapshot.apply_patch(&patch);
        assert_eq!(snapshot.name, "茅台");
        assert_eq!(snapshot.cost, Some(150.0));
        assert_eq!(snapshot.rise_speed, Some(0.3));
        assert!(patch.partial);
        assert_eq!(snapshot.price, Some(200.0));
    }

    #[test]
    fn timeline_keeps_full_u32_volume_and_china_timestamp() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let datetime = date.and_hms_opt(9, 30, 0).unwrap();
        let result = timeline(tdx::Timeline {
            symbol: tdx::Symbol::main(1, "600519").unwrap(),
            name: Some("  分时测试名称  ".into()),
            date,
            previous_close: Some(100.0),
            high: Some(110.0),
            low: Some(90.0),
            updated_at: Some(datetime),
            trade_periods: Vec::new(),
            points: vec![tdx::TimelinePoint {
                time: datetime,
                price: 101.0,
                average: None,
                volume: u32::MAX,
            }],
        });
        assert_eq!(result.instrument_name.as_deref(), Some("分时测试名称"));
        assert_eq!(result.timeline_high, Some(110.0));
        assert_eq!(result.timeline_low, Some(90.0));
        assert_eq!(
            result.quote_updated_at_ms,
            Some(tdx::projection::china_timestamp(datetime))
        );
        assert_eq!(result.timeline[0].volume, f64::from(u32::MAX));
        assert_eq!(
            result.timeline[0].timestamp,
            datetime.and_utc().timestamp_millis() - 8 * 3600 * 1000
        );
    }

    #[test]
    fn five_day_mapping_preserves_sessions_and_first_previous_close() {
        let day = |date: chrono::NaiveDate, previous_close, price| tdx::Timeline {
            symbol: tdx::Symbol::main(1, "600519").unwrap(),
            name: Some("  分时测试名称  ".into()),
            date,
            previous_close: Some(previous_close),
            high: Some(price + 10.),
            low: Some(price - 10.),
            updated_at: Some(date.and_hms_opt(15, 0, 0).unwrap()),
            trade_periods: Vec::new(),
            points: vec![tdx::TimelinePoint {
                time: date.and_hms_opt(9, 30, 0).unwrap(),
                price,
                average: None,
                volume: 1,
            }],
        };
        let friday = chrono::NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        let monday = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let result = timeline_days(vec![day(monday, 110., 115.), day(friday, 100., 105.)]);
        assert_eq!(result.pre_close, Some(100.));
        assert_eq!(result.timeline_sessions.len(), 2);
        assert_eq!(result.timeline_sessions[0].date, "2026-12-04");
        assert_eq!(result.timeline_sessions[1].previous_close, Some(110.));
        assert_eq!(result.trade_periods.len(), 4);
        assert_eq!(result.timeline[0].label, "12-04 09:30");
        assert_eq!(result.timeline[1].label, "12-07 09:30");
        assert_eq!(result.timeline_high, None);
        assert_eq!(result.timeline_low, None);
        assert!(result.timeline_sessions[1].begin_ms > result.timeline_sessions[0].end_ms);
        assert_eq!(
            result.quote_updated_at_ms,
            Some(tdx::projection::china_timestamp(
                monday.and_hms_opt(15, 0, 0).unwrap()
            ))
        );
        let mut latest = day(monday, 110., 115.);
        latest.updated_at = None;
        let missing = timeline_days(vec![day(friday, 100., 105.), latest]);
        assert_eq!(missing.quote_updated_at_ms, None);

        let mut older = day(friday, 100., 105.);
        older.name = Some("较早API名称".into());
        let mut newer = day(monday, 110., 115.);
        newer.name = Some("  最新API名称  ".into());
        newer.updated_at = None;
        let tuesday = chrono::NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        for missing_name in [
            None,
            Some(" \t"),
            Some(" 600519 "),
            Some(" TDX:main:1:600519 "),
        ] {
            let mut latest = day(tuesday, 115., 116.);
            latest.name = missing_name.map(str::to_owned);
            assert_eq!(timeline(latest.clone()).instrument_name, None);
            let result = timeline_days(vec![latest, newer.clone(), older.clone()]);
            assert_eq!(result.instrument_name.as_deref(), Some("最新API名称"));
            assert_eq!(result.pre_close, Some(100.));
            assert_eq!(result.timeline_sessions.len(), 3);
        }
        newer.name = None;
        assert_eq!(
            timeline_days(vec![newer.clone(), older])
                .instrument_name
                .as_deref(),
            Some("较早API名称")
        );
        assert_eq!(timeline_days(vec![newer]).instrument_name, None);
        assert_eq!(timeline_days(vec![]).instrument_name, None);
    }

    #[test]
    fn futures_trade_periods_reach_application_with_natural_day_labels() {
        let trade_date = chrono::NaiveDate::from_ymd_opt(2026, 8, 24).unwrap();
        let evening = chrono::NaiveDate::from_ymd_opt(2026, 8, 21)
            .unwrap()
            .and_hms_opt(21, 0, 0)
            .unwrap();
        let midnight = chrono::NaiveDate::from_ymd_opt(2026, 8, 22)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        let periods = vec![
            tdx::TradePeriod {
                begin: evening,
                end: evening + chrono::Duration::hours(1),
            },
            tdx::TradePeriod {
                begin: midnight,
                end: midnight + chrono::Duration::hours(2),
            },
        ];
        let result = timeline(tdx::Timeline {
            symbol: tdx::Symbol::extended(30, "AGL8").unwrap(),
            name: Some("期货测试名称".into()),
            date: trade_date,
            previous_close: Some(100.0),
            high: None,
            low: None,
            updated_at: None,
            trade_periods: periods.clone(),
            points: [evening, midnight]
                .into_iter()
                .map(|time| tdx::TimelinePoint {
                    time,
                    price: 101.0,
                    average: Some(100.5),
                    volume: 1,
                })
                .collect(),
        });
        assert_eq!(result.instrument_name.as_deref(), Some("期货测试名称"));
        assert_eq!(result.trade_periods.len(), 2);
        assert_eq!(
            result.trade_periods[0].begin_ms,
            tdx::projection::china_timestamp(periods[0].begin)
        );
        assert_eq!(
            result.trade_periods[1].end_ms,
            tdx::projection::china_timestamp(periods[1].end)
        );
        assert_eq!(result.timeline[0].label, "08-21 21:00");
        assert_eq!(result.timeline[1].label, "08-22 00:00");
    }

    #[test]
    fn stocks_keep_full_day_and_hong_kong_lunch_periods() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 8, 24).unwrap();
        for (symbol, close) in [
            (tdx::Symbol::main(1, "600519").unwrap(), 15),
            (tdx::Symbol::extended(31, "00700").unwrap(), 16),
        ] {
            let result = timeline(tdx::Timeline {
                symbol,
                name: None,
                date,
                previous_close: Some(100.0),
                high: None,
                low: None,
                updated_at: None,
                points: vec![],
                trade_periods: vec![],
            });
            assert_eq!(result.trade_periods.len(), 2);
            assert_eq!(
                result.trade_periods[1].end_ms,
                tdx::projection::china_timestamp(date.and_hms_opt(close, 0, 0).unwrap())
            );
        }
    }

    #[test]
    fn klines_map_api_identity_alongside_existing_candle_and_share_fields() {
        let time = chrono::NaiveDate::from_ymd_opt(2026, 8, 24)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        let mut series = tdx::KlineSeries {
            symbol: tdx::Symbol::main(1, "600519").unwrap(),
            name: None,
            period: tdx::KlinePeriod::Daily,
            bars: vec![tdx::Bar {
                time,
                open: Some(100.0),
                high: Some(110.0),
                low: Some(90.0),
                close: Some(105.0),
                volume: Some(1000.0),
                amount: Some(100_000.0),
                turnover: Some(1.5),
                previous_close: Some(99.0),
            }],
            shares: tdx::ShareCounts {
                total: Some(200.0),
                float: Some(100.0),
                market_cap: None,
            },
        };
        for (name, expected) in [
            (None, None),
            (Some(" \t"), None),
            (Some(" 600519 "), None),
            (Some(" TDX:main:1:600519 "), None),
            (Some("  K线测试名称  "), Some("K线测试名称")),
        ] {
            series.name = name.map(str::to_owned);
            let result = klines(series.clone()).unwrap();
            assert_eq!(result.instrument_name.as_deref(), expected);
            assert_eq!(result.candles.len(), 1);
            assert_eq!(
                result.candles[0].timestamp,
                tdx::projection::china_timestamp(time)
            );
            assert_eq!(result.candles[0].close, 105.0);
            assert_eq!(result.candles[0].volume, 1000.0);
            assert_eq!(result.candles[0].turnover, Some(1.5));
            assert_eq!(result.pre_close, Some(99.0));
            assert_eq!(result.total_shares, Some(200.0));
            assert_eq!(result.float_shares, Some(100.0));
        }
    }

    #[test]
    fn eastmoney_members_map_to_canonical_mainland_codes() {
        let row = |market, code: &str| {
            eastmoney_member(EastMoneyMemberItem {
                code: code.into(),
                name: "证券".into(),
                market,
                price: Some(1.),
                pct: Some(2.),
                market_cap: None,
                year_pct: None,
            })
        };
        for (market, code, expected) in [
            (Some(1), "600000", "tdx:main:1:600000"),
            (Some(0), "000001", "tdx:main:0:000001"),
            (Some(0), "300750", "tdx:main:0:300750"),
            (Some(1), "688981", "tdx:main:1:688981"),
            (Some(0), "920002", "tdx:main:2:920002"),
            (Some(2), "830799", "tdx:main:2:830799"),
            (None, "600519", "tdx:main:1:600519"),
            (None, "000858", "tdx:main:0:000858"),
        ] {
            assert_eq!(row(market, code).code, expected, "{market:?} {code}");
        }
        let mapped = row(Some(0), "920002");
        assert_eq!(mapped.price, Some(1.));
        assert_eq!(mapped.pct, Some(2.));
        assert_eq!(mapped.market_cap, None);
        assert!(!mapped.board);
    }

    #[test]
    fn batch_bitmap_includes_reset_metadata_precision_and_breadth() {
        // The MAC name is a fixed response header, not an extra request field bit.
        assert_eq!(
            quote_bitmap(false).bits().collect::<Vec<_>>(),
            vec![0, 1, 4, 5, 19, 20, 31, 37]
        );
        let bitmap = quote_bitmap(true);
        for field in [
            Field::Close,
            Field::Open,
            Field::Volume,
            Field::PreClose,
            Field::DecimalPoint,
            Field::UpCount,
            Field::DownCount,
        ] {
            assert!(bitmap.bits().any(|bit| bit == field as u8));
        }
        let _ = BTreeMap::<u8, tdx::RawValue>::new();
    }
}
