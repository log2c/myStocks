//! Conversions from gotdx protocol replies to the myStocks wire DTOs.
//!
//! The DTOs keep raw field values and calendar interpretation out of the UI;
//! gotdx supplies typed protocol structures, so every projection lives here.
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use gotdx::proto::{
    ExCategoryItem, ExListItem, MACSymbolBarsReply, MACTickChartsReply, MacBoardListReply,
    MacBoardMemberQuoteDynamicItem, MacBoardMembersQuotesDynamicReply, MacBoardMembersReply,
    MacDynamicValue, MacSymbolQuotesReply, Security as GotdxSecurity,
};

use crate::{Error, Result, calendar, dto::*};

pub(crate) fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

pub(crate) fn date(raw: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt((raw / 10000) as i32, raw / 100 % 100, raw % 100)
}

pub(crate) fn date_time(raw_date: u32, raw_clock: u32) -> Option<NaiveDateTime> {
    date(raw_date)?.and_hms_opt(raw_clock / 10000, raw_clock / 100 % 100, raw_clock % 100)
}

fn local_time(minute: u16) -> Option<NaiveTime> {
    NaiveTime::from_hms_opt((minute / 60) as u32 % 24, (minute % 60) as u32, 0)
}

fn dynamic_value(field: &str, value: &MacDynamicValue) -> RawValue {
    match value {
        MacDynamicValue::UInt(value) if field.starts_with("unknown_field_") => {
            RawValue::Unknown(value.to_le_bytes())
        }
        MacDynamicValue::UInt(value) => RawValue::Unsigned(*value),
        MacDynamicValue::Int(value) => RawValue::Signed(*value),
        MacDynamicValue::Float(value) => RawValue::Float(finite(*value)),
    }
}

fn dynamic_quote<F>(
    symbol: Symbol,
    name: String,
    active_fields: &[gotdx::proto::MacDynamicFieldDef],
    value_of: F,
) -> Result<RawQuote>
where
    F: Fn(&str) -> Option<MacDynamicValue>,
{
    let mut fields = std::collections::BTreeMap::new();
    for field in active_fields {
        if let Some(value) = value_of(&field.name) {
            fields.insert(field.bit, dynamic_value(&field.name, &value));
        }
    }
    Ok(RawQuote {
        symbol,
        name,
        fields,
    })
}

fn symbol(family: MarketFamily, market: u16, code: &str) -> Result<Symbol> {
    Symbol::new(family, market, code).map_err(|_| {
        Error::Data("TDX reply contains a symbol outside the supported encoding".into())
    })
}

pub(crate) fn raw_quotes(
    family: MarketFamily,
    requested: FieldBitmap,
    reply: &MacSymbolQuotesReply,
) -> Result<RawQuotePage> {
    let bitmap = FieldBitmap(reply.field_bitmap);
    let items = reply
        .stocks
        .iter()
        .map(|stock| {
            dynamic_quote(
                symbol(family, stock.market, &stock.symbol)?,
                stock.name.clone(),
                &reply.active_fields,
                |name| stock.values.get(name).cloned(),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(RawQuotePage {
        bitmap: if bitmap.bits().next().is_some() {
            bitmap
        } else {
            requested
        },
        total: reply.total,
        items,
    })
}

pub(crate) fn board_member_quotes(
    family: MarketFamily,
    requested: FieldBitmap,
    reply: &MacBoardMembersQuotesDynamicReply,
) -> Result<RawQuotePage> {
    let bitmap = FieldBitmap(reply.field_bitmap);
    let items = reply
        .stocks
        .iter()
        .map(|stock| quote_from_member(family, stock, &reply.active_fields))
        .collect::<Result<Vec<_>>>()?;
    Ok(RawQuotePage {
        bitmap: if bitmap.bits().next().is_some() {
            bitmap
        } else {
            requested
        },
        total: reply.total,
        items,
    })
}

fn quote_from_member(
    family: MarketFamily,
    stock: &MacBoardMemberQuoteDynamicItem,
    active_fields: &[gotdx::proto::MacDynamicFieldDef],
) -> Result<RawQuote> {
    dynamic_quote(
        symbol(family, stock.market, &stock.symbol)?,
        stock.name.clone(),
        active_fields,
        |name| stock.values.get(name).cloned(),
    )
}

pub(crate) fn board_page(reply: &MacBoardListReply) -> Result<BoardPage> {
    let items = reply
        .list
        .iter()
        .map(|board| {
            let leader = if board.symbol_code.is_empty() {
                None
            } else {
                Some(RawQuote {
                    symbol: symbol(MarketFamily::Main, board.symbol_market, &board.symbol_code)?,
                    name: board.symbol_name.clone(),
                    fields: [
                        (
                            Field::Close as u8,
                            RawValue::Float(finite(board.symbol_price)),
                        ),
                        (
                            Field::SpeedPercent as u8,
                            RawValue::Float(finite(board.symbol_rise_speed)),
                        ),
                        (
                            Field::PreClose as u8,
                            RawValue::Float(finite(board.symbol_pre_close)),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                })
            };
            Ok(Board {
                symbol: symbol(MarketFamily::Main, board.market, &board.code)?,
                name: board.name.clone(),
                price: finite(board.price),
                rise_speed: finite(board.rise_speed),
                previous_close: finite(board.pre_close),
                leader,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(BoardPage {
        total: reply.total,
        items,
    })
}

pub(crate) fn board_members(
    family: MarketFamily,
    reply: &MacBoardMembersReply,
) -> Result<(u32, Vec<CatalogEntry>)> {
    let items = reply
        .stocks
        .iter()
        .map(|stock| {
            Ok(CatalogEntry {
                symbol: symbol(family, stock.market, &stock.symbol)?,
                name: stock.name.clone(),
                kind: CatalogKind::Security,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((reply.total, items))
}

pub(crate) fn timeline(symbol_value: &Symbol, reply: &MACTickChartsReply) -> Result<RawTimeline> {
    let count = usize::from(reply.server_count);
    if count > 5 {
        return Err(Error::Data(
            "timeline response carries more than five sessions".into(),
        ));
    }
    let mut dates = [None; 5];
    for (index, value) in dates.iter_mut().enumerate() {
        *value = date(reply.dates[index]);
    }
    let mut days: Vec<_> = (0..count)
        .map(|index| RawTimelineDay {
            date: dates[index],
            previous_close: finite(f64::from(reply.pre_closes[index])),
            ticks: Vec::new(),
        })
        .collect();
    let mut day_index = 0;
    let mut last_minute = None;
    for (minute, price, average, volume) in &reply.raw_ticks {
        if last_minute.is_some_and(|last| {
            calendar::timeline_minute_position(symbol_value, *minute)
                < calendar::timeline_minute_position(symbol_value, last)
                || *minute == last
        }) && day_index + 1 < count
        {
            day_index += 1;
        }
        let tick = RawTick {
            minute: *minute,
            time: local_time(*minute),
            price: finite(*price),
            average: finite(*average),
            volume: *volume,
        };
        let day = days
            .get_mut(day_index)
            .ok_or_else(|| Error::Data("timeline ticks are present without a session".into()))?;
        day.ticks.push(tick);
        last_minute = Some(*minute);
    }
    Ok(RawTimeline {
        symbol: symbol_value.clone(),
        page_size: reply.page_size,
        total: reply.total,
        days,
        snapshot: snapshot(
            &reply.name,
            reply.decimal,
            reply.category,
            reply.vol_unit,
            reply.date_time,
            reply.pre_close,
            reply.open,
            reply.high,
            reply.low,
            reply.close,
            reply.vol,
            reply.amount,
            reply.turnover,
            reply.avg,
            reply.industry,
        ),
    })
}

pub(crate) fn klines(symbol_value: &Symbol, reply: &MACSymbolBarsReply) -> Result<RawKlines> {
    let bars = reply
        .list
        .iter()
        .map(|bar| RawBar {
            date: bar.raw_ymd,
            seconds: bar.raw_seconds,
            time: date(bar.raw_ymd).and_then(|value| {
                if bar.raw_seconds < 86400 {
                    value.and_hms_opt(
                        bar.raw_seconds / 3600,
                        bar.raw_seconds / 60 % 60,
                        bar.raw_seconds % 60,
                    )
                } else {
                    None
                }
            }),
            open: finite(bar.open),
            high: finite(bar.high),
            low: finite(bar.low),
            close: finite(bar.close),
            amount: finite(bar.amount),
            volume: finite(bar.vol),
            float_shares: finite(bar.float_shares),
            previous_close: finite(bar.pre_close),
        })
        .collect();
    Ok(RawKlines {
        symbol: symbol_value.clone(),
        period: reply.period,
        start: reply.start,
        bars,
        snapshot: snapshot(
            &reply.name,
            reply.decimal,
            reply.category,
            reply.vol_unit,
            reply.date_time,
            reply.pre_close,
            reply.open,
            reply.high,
            reply.low,
            reply.close,
            reply.vol,
            reply.amount,
            reply.turnover,
            reply.avg,
            reply.industry,
        ),
    })
}

#[allow(clippy::too_many_arguments)]
fn snapshot(
    name: &str,
    decimals: u8,
    category: u16,
    volume_unit: f64,
    updated_at: NaiveDateTime,
    previous_close: f64,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: u32,
    amount: f64,
    turnover: f64,
    average: f64,
    industry: u32,
) -> Option<RawSnapshot> {
    if name.is_empty() && close == 0.0 {
        return None;
    }
    Some(RawSnapshot {
        name: name.to_owned(),
        decimals,
        category,
        volume_unit: finite(volume_unit),
        updated_at: Some(updated_at),
        previous_close: finite(previous_close),
        open: finite(open),
        high: finite(high),
        low: finite(low),
        close: finite(close),
        volume,
        amount: finite(amount),
        turnover: finite(turnover),
        average: finite(average),
        industry,
    })
}

pub(crate) fn security_for_market(
    family: MarketFamily,
    market: u16,
    value: &GotdxSecurity,
) -> Result<Security> {
    Ok(Security {
        symbol: symbol(family, market, &value.code)?,
        name: value.name.clone(),
        volume_unit: value.vol_unit,
        decimals: u8::try_from(value.decimal_point)
            .ok()
            .filter(|decimals| *decimals <= 8),
        previous_close: finite(value.pre_close),
        unknown: Vec::new(),
    })
}

pub(crate) fn extended_symbol(value: &ExListItem) -> Result<ExtendedSecurity> {
    Ok(ExtendedSecurity {
        symbol: symbol(
            MarketFamily::Extended,
            u16::from(value.category),
            &value.code,
        )?,
        wire_market: value.market,
        name: value.name.clone(),
        raw_metadata: Vec::new(),
    })
}

pub(crate) fn extended_category(value: &ExCategoryItem) -> ExtendedCategory {
    ExtendedCategory {
        goods_type: value.goods_type,
        code: value.code,
        name: value.name.clone(),
        abbreviation: value.abbr.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn field(bit: u8, name: &str, format: &str) -> gotdx::proto::MacDynamicFieldDef {
        gotdx::proto::MacDynamicFieldDef {
            bit,
            name: name.into(),
            format: format.into(),
            description: String::new(),
            aliases: Vec::new(),
        }
    }

    #[test]
    fn dynamic_quotes_keep_field_kinds_names_and_unknowns() {
        let bitmap = FieldBitmap::from_bits([0, 4, 5, 22, 151]);
        let reply = MacSymbolQuotesReply {
            field_bitmap: bitmap.0,
            active_fields: vec![
                field(0, "pre_close", "float32"),
                field(4, "close", "float32"),
                field(5, "vol", "uint32"),
                field(22, "board_strength", "int32"),
                field(151, "unknown_field_151", "uint32"),
            ],
            count: 1,
            total: 1,
            stocks: vec![gotdx::proto::MacSymbolQuoteItem {
                market: 1,
                symbol: "600519".into(),
                name: "贵州茅台".into(),
                values: HashMap::from([
                    (
                        "pre_close".to_string(),
                        gotdx::proto::MacDynamicValue::Float(1354.0),
                    ),
                    (
                        "close".to_string(),
                        gotdx::proto::MacDynamicValue::Float(1392.05),
                    ),
                    (
                        "vol".to_string(),
                        gotdx::proto::MacDynamicValue::UInt(70000),
                    ),
                    (
                        "board_strength".to_string(),
                        gotdx::proto::MacDynamicValue::Int(-15),
                    ),
                    (
                        "unknown_field_151".to_string(),
                        gotdx::proto::MacDynamicValue::UInt(0x0403_0201),
                    ),
                ]),
            }],
        };
        let page = raw_quotes(MarketFamily::Main, bitmap, &reply).unwrap();
        assert_eq!(page.bitmap, bitmap);
        assert_eq!(page.total, 1);
        let row = &page.items[0];
        assert_eq!(row.name, "贵州茅台");
        assert_eq!(row.value(Field::Close), Some(1392.05));
        assert_eq!(row.value(Field::Volume), Some(70000.0));
        assert_eq!(row.value(Field::BoardStrength), Some(-15.0));
        assert_eq!(row.fields.get(&151), Some(&RawValue::Unknown([1, 2, 3, 4])));
    }

    #[test]
    fn mac_bars_keep_leading_previous_close_and_snapshot() {
        let symbol = Symbol::main(1, "600519").unwrap();
        let reply = MACSymbolBarsReply {
            market: 1,
            code: "600519".into(),
            period: 4,
            count: 2,
            start: 0,
            list: vec![
                gotdx::proto::MACSymbolBar {
                    raw_ymd: 20261014,
                    raw_seconds: 0,
                    open: 9.5,
                    high: 10.5,
                    low: 9.0,
                    close: 10.0,
                    amount: 100000.0,
                    vol: 20000.0,
                    float_shares: 1000.0,
                    pre_close: 9.0,
                    ..Default::default()
                },
                gotdx::proto::MACSymbolBar {
                    raw_ymd: 20261015,
                    raw_seconds: 0,
                    open: 10.5,
                    high: 11.5,
                    low: 10.0,
                    close: 11.0,
                    amount: 110000.0,
                    vol: 21000.0,
                    float_shares: 1000.0,
                    pre_close: 10.0,
                    ..Default::default()
                },
            ],
            name: "贵州茅台".into(),
            decimal: 2,
            category: 0,
            vol_unit: 1.0,
            date_time: NaiveDateTime::parse_from_str("2026-10-15 15:00:00", "%Y-%m-%d %H:%M:%S")
                .unwrap(),
            pre_close: 10.0,
            open: 10.5,
            high: 11.5,
            low: 10.0,
            close: 11.0,
            vol: 21000,
            amount: 110000.0,
            turnover: 2.1,
            avg: 10.8,
            industry: 0,
            ..Default::default()
        };
        let raw = klines(&symbol, &reply).unwrap();
        assert_eq!(raw.period, 4);
        assert_eq!(raw.bars.len(), 2);
        assert_eq!(raw.bars[0].previous_close, Some(9.0));
        assert_eq!(raw.bars[1].previous_close, Some(10.0));
        assert_eq!(
            raw.bars[1].time.unwrap().date(),
            NaiveDate::from_ymd_opt(2026, 10, 15).unwrap()
        );
        assert_eq!(raw.snapshot.unwrap().name, "贵州茅台");
    }

    #[test]
    fn tick_charts_split_on_calendar_aware_minutes() {
        let symbol = Symbol::extended(30, "AGL8").unwrap();
        let minutes = [1260, 1439, 0, 150, 540, 900, 1260, 1440];
        let reply = MACTickChartsReply {
            market: symbol.market,
            code: symbol.code.clone(),
            server_count: 2,
            dates: [20260821, 20260824, 0, 0, 0],
            pre_closes: [100.0; 5],
            raw_ticks: minutes
                .iter()
                .map(|minute| (*minute, 101.0, 100.0, 0))
                .collect(),
            page_size: 240,
            total: minutes.len() as u16,
            ..Default::default()
        };
        let raw = timeline(&symbol, &reply).unwrap();
        assert_eq!(raw.days.len(), 2);
        assert_eq!(raw.days[0].ticks.len(), 6);
        assert_eq!(raw.days[1].ticks.len(), 2);
    }
}
