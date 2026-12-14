//! Conversions from `tdx` protocol replies to the myStocks wire DTOs.
//!
//! The DTOs keep raw field values and calendar interpretation out of the UI;
//! `tdx` supplies typed protocol structures, so every projection lives here.
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use tdx::protocol::{DynamicValue, SecurityEntry};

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

/// Undocumented bits stay addressable; the protocol crate keys values by name.
fn field_bit_of(name: &str) -> Option<u8> {
    match name.strip_prefix("unknown_field_") {
        Some(bit) => bit
            .parse()
            .ok()
            .filter(|bit| *bit <= tdx::protocol::mac::MAX_FIELD_BIT),
        None => tdx::protocol::field_bit(name),
    }
}

fn dynamic_value(field: &str, value: DynamicValue) -> RawValue {
    match value {
        DynamicValue::UInt(value) if field.starts_with("unknown_field_") => {
            RawValue::Unknown(value.to_le_bytes())
        }
        DynamicValue::UInt(value) => RawValue::Unsigned(value),
        DynamicValue::Int(value) => RawValue::Signed(value),
        DynamicValue::Float(value) => RawValue::Float(finite(value)),
    }
}

fn quote(
    family: MarketFamily,
    market: u16,
    code: &str,
    name: &str,
    values: &std::collections::BTreeMap<&'static str, DynamicValue>,
) -> Result<RawQuote> {
    let fields = values
        .iter()
        .filter_map(|(name, value)| {
            field_bit_of(name).map(|bit| (bit, dynamic_value(name, *value)))
        })
        .collect();
    Ok(RawQuote {
        symbol: symbol(family, market, code)?,
        name: name.to_owned(),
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
    reply: &tdx::protocol::mac::MacQuotesReply,
) -> Result<RawQuotePage> {
    let bitmap = FieldBitmap::from_tdx(reply.bitmap);
    let items = reply
        .quotes
        .iter()
        .map(|stock| {
            quote(
                family,
                stock.market,
                &stock.code,
                &stock.name,
                &stock.values,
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
    reply: &tdx::protocol::mac::MacQuotesReply,
) -> Result<RawQuotePage> {
    let bitmap = FieldBitmap::from_tdx(reply.bitmap);
    let items = reply
        .quotes
        .iter()
        .map(|stock| {
            quote(
                family,
                stock.market,
                &stock.code,
                &stock.name,
                &stock.values,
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

pub(crate) fn board_page(reply: &tdx::protocol::mac::MacBoardListReply) -> Result<BoardPage> {
    let items = reply
        .boards
        .iter()
        .map(|board| {
            let leader = match &board.leader {
                Some(leader) => Some(quote(
                    MarketFamily::Main,
                    leader.market,
                    &leader.code,
                    &leader.name,
                    &leader.values,
                )?),
                None => None,
            };
            Ok(Board {
                symbol: symbol(MarketFamily::Main, board.market, &board.code)?,
                name: board.name.clone(),
                price: finite(board.price),
                rise_speed: finite(board.rise_speed),
                previous_close: finite(board.previous_close),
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
    reply: &tdx::protocol::mac::MacBoardMembersReply,
) -> Result<(u32, Vec<CatalogEntry>)> {
    let items = reply
        .members
        .iter()
        .map(|member| {
            Ok(CatalogEntry {
                symbol: symbol(family, member.market, &member.code)?,
                name: member.name.clone(),
                kind: CatalogKind::Security,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((reply.total, items))
}

pub(crate) fn timeline(
    symbol_value: &Symbol,
    reply: &tdx::protocol::mac::MacTickChartsReply,
) -> Result<RawTimeline> {
    let count = usize::from(reply.server_sessions);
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
            previous_close: finite(reply.previous_closes[index]),
            ticks: Vec::new(),
        })
        .collect();
    let mut day_index = 0;
    let mut last_minute = None;
    for tick in &reply.ticks {
        let minute = &tick.minute;
        if last_minute.is_some_and(|last| {
            calendar::timeline_minute_position(symbol_value, *minute)
                < calendar::timeline_minute_position(symbol_value, last)
                || *minute == last
        }) && day_index + 1 < count
        {
            day_index += 1;
        }
        let row = RawTick {
            minute: *minute,
            time: local_time(*minute),
            price: finite(tick.price),
            average: finite(tick.average),
            volume: tick.volume,
        };
        let day = days
            .get_mut(day_index)
            .ok_or_else(|| Error::Data("timeline ticks are present without a session".into()))?;
        day.ticks.push(row);
        last_minute = Some(*minute);
    }
    let snapshot = reply.snapshot.as_ref().and_then(snapshot_of);
    Ok(RawTimeline {
        symbol: symbol_value.clone(),
        page_size: reply.page_size,
        total: reply.total,
        days,
        snapshot,
    })
}

pub(crate) fn klines(
    symbol_value: &Symbol,
    reply: &tdx::protocol::mac::MacBarsReply,
) -> Result<RawKlines> {
    let bars = reply
        .bars
        .iter()
        .map(|bar| RawBar {
            date: bar.date,
            seconds: bar.seconds,
            time: bar.time,
            open: finite(bar.open),
            high: finite(bar.high),
            low: finite(bar.low),
            close: finite(bar.close),
            amount: finite(bar.amount),
            volume: finite(bar.volume),
            float_shares: finite(bar.float_shares),
            previous_close: finite(bar.previous_close),
        })
        .collect();
    Ok(RawKlines {
        symbol: symbol_value.clone(),
        period: reply.period,
        start: reply.start,
        bars,
        snapshot: reply.snapshot.as_ref().and_then(snapshot_of),
    })
}

fn snapshot(value: &tdx::protocol::mac::MacSnapshot) -> Option<RawSnapshot> {
    if value.is_empty() {
        return None;
    }
    Some(RawSnapshot {
        name: value.name.clone(),
        decimals: value.decimals,
        category: value.category,
        volume_unit: finite(value.volume_unit),
        // A missing or zero stamp means "not applicable", not 0001-01-01.
        updated_at: value
            .updated_at
            .filter(|time| time.date() != NaiveDate::default()),
        previous_close: finite(value.previous_close),
        open: finite(value.open),
        high: finite(value.high),
        low: finite(value.low),
        close: finite(value.close),
        volume: value.volume,
        amount: finite(value.amount),
        turnover: finite(value.turnover),
        average: finite(value.avg),
        industry: value.industry,
    })
}

/// A protocol snapshot that the server left blank is reported as absent.
fn snapshot_of(value: &tdx::protocol::mac::MacSnapshot) -> Option<RawSnapshot> {
    snapshot(value)
}

pub(crate) fn security_for_market(
    family: MarketFamily,
    market: u16,
    value: &SecurityEntry,
) -> Result<Security> {
    Ok(Security {
        // The directory reports every listed instrument, including Shanghai-listed
        // Beijing and bond codes; a directory row is not a tradeable symbol on
        // its own, so it is kept as reported.
        symbol: Symbol {
            family,
            market,
            code: value.code.trim().to_ascii_uppercase(),
        },
        name: value.name.clone(),
        volume_unit: value.volume_unit,
        decimals: u8::try_from(value.decimal_point)
            .ok()
            .filter(|decimals| *decimals <= 8),
        previous_close: finite(value.previous_close),
        unknown: Vec::new(),
    })
}

pub(crate) fn extended_symbol(
    value: &tdx::protocol::exhq::ExInstrument,
) -> Result<ExtendedSecurity> {
    Ok(ExtendedSecurity {
        // The category is the directory's grouping key and the market is the
        // server-side venue; both are kept because quotes need the category.
        symbol: symbol(
            MarketFamily::Extended,
            u16::from(value.category),
            &value.code,
        )?,
        wire_market: value.market,
        name: value.name.clone(),
        raw_metadata: value.desc.as_bytes().to_vec(),
    })
}

pub(crate) fn extended_category(value: &tdx::protocol::exhq::ExCategory) -> ExtendedCategory {
    ExtendedCategory {
        goods_type: value.goods_type,
        code: value.code,
        name: value.name.clone(),
        abbreviation: value.abbreviation.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protocol_quote(
        market: u16,
        code: &str,
        name: &str,
        values: &[(&'static str, DynamicValue)],
    ) -> tdx::protocol::mac::MacQuote {
        tdx::protocol::mac::MacQuote {
            market,
            code: code.into(),
            name: name.into(),
            values: values.iter().cloned().collect(),
        }
    }

    #[test]
    fn dynamic_quotes_keep_field_kinds_names_and_unknowns() {
        let bitmap = FieldBitmap::from_bits([0, 4, 5, 22, 151]);
        let reply = tdx::protocol::mac::MacQuotesReply {
            bitmap: bitmap.tdx(),
            total: 1,
            count: 1,
            quotes: vec![protocol_quote(
                1,
                "600519",
                "贵州茅台",
                &[
                    ("pre_close", DynamicValue::Float(1354.0)),
                    ("close", DynamicValue::Float(1392.05)),
                    ("vol", DynamicValue::UInt(70_000)),
                    ("board_strength", DynamicValue::Int(-15)),
                    ("unknown_field_151", DynamicValue::UInt(0x0403_0201)),
                ],
            )],
        };
        let page = raw_quotes(MarketFamily::Main, bitmap, &reply).unwrap();
        assert_eq!(page.bitmap, bitmap);
        assert_eq!(page.total, 1);
        let row = &page.items[0];
        assert_eq!(row.symbol.code, "600519");
        assert_eq!(row.name, "贵州茅台");
        assert_eq!(row.value(Field::Close), Some(1392.05));
        assert_eq!(row.value(Field::Volume), Some(70_000.0));
        assert_eq!(row.value(Field::BoardStrength), Some(-15.0));
        assert_eq!(row.fields.get(&151), Some(&RawValue::Unknown([1, 2, 3, 4])));
    }

    fn protocol_bar(day: u32, close: f64, previous_close: f64) -> tdx::protocol::mac::MacBar {
        tdx::protocol::mac::MacBar {
            date: day,
            seconds: 0,
            time: date(day).and_then(|value| value.and_hms_opt(0, 0, 0)),
            open: close - 0.5,
            high: close + 0.5,
            low: close - 1.0,
            close,
            amount: 100_000.0,
            volume: 20_000.0,
            float_shares: 1_000.0,
            previous_close,
        }
    }

    #[test]
    fn mac_bars_keep_leading_previous_close_and_snapshot() {
        let symbol = Symbol::main(1, "600519").unwrap();
        let reply = tdx::protocol::mac::MacBarsReply {
            market: 1,
            code: "600519".into(),
            period: 4,
            start: 0,
            bars: vec![
                protocol_bar(20_261_014, 10.0, 9.0),
                protocol_bar(20_261_015, 11.0, 10.0),
            ],
            snapshot: Some(tdx::protocol::mac::MacSnapshot {
                name: "贵州茅台".into(),
                decimals: 2,
                volume_unit: 1.0,
                updated_at: Some(
                    NaiveDateTime::parse_from_str("2026-10-15 15:00:00", "%Y-%m-%d %H:%M:%S")
                        .unwrap(),
                ),
                previous_close: 10.0,
                open: 10.5,
                high: 11.5,
                low: 10.0,
                close: 11.0,
                volume: 21_000,
                amount: 110_000.0,
                turnover: 2.1,
                avg: 10.8,
                ..Default::default()
            }),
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
    fn blank_snapshot_is_not_reported() {
        let symbol = Symbol::main(1, "600519").unwrap();
        let reply = tdx::protocol::mac::MacBarsReply {
            market: 1,
            code: "600519".into(),
            period: 4,
            start: 0,
            bars: vec![protocol_bar(20_261_015, 11.0, 10.0)],
            snapshot: Some(tdx::protocol::mac::MacSnapshot::default()),
        };
        assert!(klines(&symbol, &reply).unwrap().snapshot.is_none());
    }

    #[test]
    fn tick_charts_split_on_calendar_aware_minutes() {
        let symbol = Symbol::extended(30, "AGL8").unwrap();
        let minutes = [1260u16, 1439, 0, 150, 540, 900, 1260, 1440];
        let reply = tdx::protocol::mac::MacTickChartsReply {
            market: symbol.market,
            code: symbol.code.clone(),
            server_sessions: 2,
            dates: [20_260_821, 20_260_824, 0, 0, 0],
            previous_closes: [100.0; 5],
            page_size: 240,
            total: minutes.len() as u16,
            ticks: minutes
                .iter()
                .map(|minute| tdx::protocol::mac::MacTick {
                    minute: *minute,
                    price: 101.0,
                    average: 100.0,
                    volume: 0,
                })
                .collect(),
            snapshot: None,
        };
        let raw = timeline(&symbol, &reply).unwrap();
        assert_eq!(raw.days.len(), 2);
        assert_eq!(raw.days[0].ticks.len(), 6);
        assert_eq!(raw.days[1].ticks.len(), 2);
    }

    #[test]
    fn board_rows_map_the_leading_member() {
        let reply = tdx::protocol::mac::MacBoardListReply {
            total: 1,
            boards: vec![tdx::protocol::mac::MacBoard {
                market: 1,
                code: "880001".into(),
                name: "上证指数".into(),
                price: 3_300.0,
                rise_speed: 0.5,
                previous_close: 3_280.0,
                leader: Some(protocol_quote(
                    1,
                    "600519",
                    "贵州茅台",
                    &[("close", DynamicValue::Float(1_392.05))],
                )),
            }],
        };
        let page = board_page(&reply).unwrap();
        assert_eq!(page.total, 1);
        let board = &page.items[0];
        assert_eq!(board.symbol.code, "880001");
        let leader = board.leader.as_ref().unwrap();
        assert_eq!(leader.symbol.code, "600519");
        assert_eq!(leader.value(Field::Close), Some(1_392.05));
    }
}
