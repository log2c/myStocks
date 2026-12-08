//! TDX breadth, distribution fallback, complete-session history and board rankings.
//! HTTP aggregates intentionally belong to the infrastructure crate.
use std::{collections::BTreeMap, time::Duration};

use chrono::{NaiveDateTime, Timelike};
use tokio::time::Instant;

use crate::{
    Error, Result, TdxClient,
    dto::*,
    network::Context,
    projection::{self, china_timestamp},
};

pub const DISTRIBUTION_LABELS: [&str; 11] = [
    "<-10%", "-10~-7%", "-7~-5%", "-5~-3%", "-3~0%", "0%", "0~3%", "3~5%", "5~7%", "7~10%", ">10%",
];
pub fn distribution_bin(percent: f64) -> Option<usize> {
    if !percent.is_finite() {
        return None;
    }
    Some(if percent <= -10.0 {
        0
    } else if percent <= -7.0 {
        1
    } else if percent <= -5.0 {
        2
    } else if percent <= -3.0 {
        3
    } else if percent < 0.0 {
        4
    } else if percent.abs() < 0.000001 {
        5
    } else if percent < 3.0 {
        6
    } else if percent < 5.0 {
        7
    } else if percent < 7.0 {
        8
    } else if percent < 10.0 {
        9
    } else {
        10
    })
}

impl TdxClient {
    pub async fn breadth_universe(&self) -> Result<u32> {
        self.universe_with_context(&self.context()).await
    }
    async fn universe_with_context(&self, context: &Context) -> Result<u32> {
        if let Some((total, at)) = *self.inner.universe.lock().await
            && at.elapsed() < Duration::from_secs(1800)
        {
            return Ok(total);
        }
        let board = Symbol::main(1, "880001")?;
        let reply = self
            .member_quotes_with_context(
                &board,
                BoardMembersRequest {
                    count: 1,
                    sort_field: 0,
                    ..Default::default()
                },
                FieldBitmap::new(&[Field::Close]),
                context,
            )
            .await?;
        if reply.total == 0 || reply.total > 10000 {
            return Err(Error::Data("invalid A-share universe size".into()));
        }
        *self.inner.universe.lock().await = Some((reply.total, Instant::now()));
        Ok(reply.total)
    }
    /// Lightweight breadth from 880001 and a cached membership total.
    /// Distribution and history are independent APIs so callers can prefer THS HTTP.
    pub async fn breadth(&self, force: bool) -> Result<Breadth> {
        let context = self.context();
        if !force
            && let Some((breadth, at)) = self.inner.breadth_cache.lock().await.as_ref()
            && at.elapsed() < Duration::from_secs(30)
        {
            return Ok(breadth.clone());
        }
        let _refresh = context
            .run("wait breadth refresh", async {
                Ok(self.inner.breadth_refresh.lock().await)
            })
            .await?;
        if !force
            && let Some((breadth, at)) = self.inner.breadth_cache.lock().await.as_ref()
            && at.elapsed() < Duration::from_secs(30)
        {
            return Ok(breadth.clone());
        }
        let summary = Symbol::main(1, "880001")?;
        let reply = self
            .raw_quotes_in_lane(&[summary], FieldBitmap::breadth(), LaneKind::Bulk, &context)
            .await?;
        let raw = reply
            .items
            .first()
            .ok_or_else(|| quote_error(&reply, "market breadth"))?;
        let total = self.universe_with_context(&context).await?;
        let result = project_breadth(raw, total)?;
        *self.inner.breadth_cache.lock().await = Some((result.clone(), Instant::now()));
        Ok(result)
    }
    /// Expensive full-market TDX fallback. Infrastructure chooses THS first.
    pub async fn distribution_tdx(&self) -> Result<Distribution> {
        let context = self.context();
        let reply = self
            .member_quotes_with_context(
                &Symbol::main(1, "880001")?,
                BoardMembersRequest {
                    count: 10000,
                    sort_field: 0,
                    ..Default::default()
                },
                FieldBitmap::new(&[Field::Close, Field::PreClose]),
                &context,
            )
            .await?;
        if reply.items.len() != reply.total as usize {
            return Err(Error::Incomplete {
                operation: "TDX breadth distribution",
                received: reply.items.len(),
                expected: reply.total as usize,
            });
        }
        let mut bins = [0u32; 11];
        let mut unclassified = 0;
        for quote in &reply.items {
            let percent = quote
                .value(Field::Close)
                .zip(quote.value(Field::PreClose).filter(|v| *v > 0.0))
                .map(|(price, previous)| (price - previous) / previous * 100.0);
            if let Some(bin) = percent.and_then(distribution_bin) {
                bins[bin] += 1;
            } else {
                unclassified += 1;
            }
        }
        Ok(Distribution {
            buckets: DISTRIBUTION_LABELS
                .into_iter()
                .zip(bins)
                .map(|(bucket, value)| DistributionBucket {
                    bucket: bucket.into(),
                    value,
                })
                .collect(),
            source: "tdx".into(),
            total: reply.total,
            unclassified,
        })
    }
    /// Server-retained full trading session: 880005 rise/fall and 880006 limits.
    pub async fn market_timeline(&self, breadth: &Breadth) -> Result<MarketTimeline> {
        let context = self.context();
        let as_of = breadth
            .updated_at_ms
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|stamp| (stamp + chrono::Duration::hours(8)).naive_utc())
            .ok_or_else(|| Error::Data("breadth has no valid server timestamp".into()))?;
        let query = TimelineRequest { date: 0, days: 1 };
        let rise = self
            .raw_timeline_in_lane(&Symbol::main(1, "880005")?, query, LaneKind::Bulk, &context)
            .await?;
        let limits = self
            .raw_timeline_in_lane(&Symbol::main(1, "880006")?, query, LaneKind::Bulk, &context)
            .await;
        let mut warnings = Vec::new();
        let limits = match limits {
            Ok(raw) => Some(raw),
            Err(error) => {
                if matches!(error, Error::Cancelled | Error::Shutdown) {
                    return Err(error);
                }
                warnings.push(error.to_string());
                None
            }
        };
        let mut points = project_market_timeline(&rise, limits.as_ref(), as_of, breadth.total)?;
        append_breadth_close(&mut points, as_of, breadth);
        Ok(MarketTimeline { points, warnings })
    }
    pub async fn hot_boards(
        &self,
        kind: BoardKind,
        metric: RankMetric,
        order: SortOrder,
        count: usize,
    ) -> Result<Vec<RankItem>> {
        let context = self.context();
        let boards = self.board_list(kind).await?;
        if boards.is_empty() {
            return Err(Error::NoData("boards"));
        }
        let symbols: Vec<_> = boards.into_iter().map(|board| board.symbol).collect();
        let reply = self
            .raw_quotes_in_lane(&symbols, FieldBitmap::ranking(), LaneKind::Bulk, &context)
            .await?;
        if !reply.missing.is_empty() {
            return Err(Error::Incomplete {
                operation: "board ranking",
                received: reply.items.len(),
                expected: symbols.len(),
            });
        }
        let mut items: Vec<_> = reply.items.into_iter().map(projection::rank).collect();
        projection::rank_items(&mut items, metric, order);
        items.truncate(if count == 0 { 10 } else { count.min(10000) });
        Ok(items)
    }
    pub async fn ranked_members(
        &self,
        board: &Symbol,
        query: BoardMembersRequest,
    ) -> Result<Vec<RankItem>> {
        let reply = self
            .board_member_quotes(board, query, FieldBitmap::ranking())
            .await?;
        Ok(reply.items.into_iter().map(projection::rank).collect())
    }
}
fn quote_error(reply: &RawQuoteBatch, operation: &'static str) -> Error {
    if let Some(failure) = reply.failures.first() {
        Error::Data(failure.message.clone())
    } else {
        Error::NoData(operation)
    }
}
pub fn project_breadth(raw: &RawQuote, total: u32) -> Result<Breadth> {
    if raw.symbol.family != MarketFamily::Main
        || raw.symbol.market != 1
        || raw.symbol.code != "880001"
    {
        return Err(Error::Data("wrong breadth instrument".into()));
    }
    let up = raw
        .unsigned(Field::UpCount)
        .ok_or_else(|| Error::Data("missing breadth up count".into()))?;
    let down = raw
        .unsigned(Field::DownCount)
        .ok_or_else(|| Error::Data("missing breadth down count".into()))?;
    let flat = up
        .checked_add(down)
        .and_then(|sum| total.checked_sub(sum))
        .ok_or_else(|| Error::Data("breadth counts exceed universe".into()))?;
    let limit_up = raw
        .unsigned(Field::LimitUpCount)
        .filter(|count| *count <= up);
    let limit_down = raw
        .unsigned(Field::LimitDownCount)
        .filter(|count| *count <= down);
    let updated_at_ms = raw
        .unsigned(Field::ServerDate)
        .zip(raw.unsigned(Field::ServerTime))
        .and_then(|(date, time)| crate::protocol::date_time(date, time))
        .map(china_timestamp);
    Ok(Breadth {
        total,
        up,
        down,
        flat,
        limit_up,
        limit_down,
        updated_at_ms,
    })
}
fn valid_count(value: Option<f64>, total: u32) -> Option<u32> {
    value
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= total as f64 && v.fract() == 0.0)
        .map(|v| v as u32)
}
fn trading_time(value: NaiveDateTime) -> bool {
    let minute = value.hour() * 60 + value.minute();
    (570..=690).contains(&minute) || (780..=900).contains(&minute)
}
pub fn project_market_timeline(
    rise_fall: &RawTimeline,
    limits: Option<&RawTimeline>,
    as_of: NaiveDateTime,
    total: u32,
) -> Result<Vec<BreadthPoint>> {
    if rise_fall.symbol != Symbol::main(1, "880005")? || total == 0 {
        return Err(Error::Data(
            "invalid breadth timeline instrument or universe".into(),
        ));
    }
    let day = rise_fall
        .days
        .iter()
        .filter(|day| day.date.is_some_and(|date| date <= as_of.date()) && !day.ticks.is_empty())
        .max_by_key(|day| day.date)
        .ok_or(Error::NoData("breadth trading session"))?;
    let date = day.date.ok_or(Error::NoData("breadth date"))?;
    let mut limit_by_time = BTreeMap::new();
    if let Some(limits) = limits.filter(|raw| {
        raw.symbol.family == MarketFamily::Main
            && raw.symbol.market == 1
            && raw.symbol.code == "880006"
    }) {
        for session in &limits.days {
            if session.date == Some(date) {
                for tick in &session.ticks {
                    if let Some(time) = tick.time {
                        limit_by_time.insert(time, tick);
                    }
                }
            }
        }
    }
    let mut by_time = BTreeMap::new();
    for tick in &day.ticks {
        let Some(time) = tick.time else {
            continue;
        };
        let datetime = date.and_time(time);
        if !trading_time(datetime) || datetime > as_of {
            continue;
        }
        let (Some(up), Some(down)) = (
            valid_count(tick.price, total),
            valid_count(tick.average, total),
        ) else {
            continue;
        };
        if up + down == 0 || up + down > total {
            continue;
        }
        let limits = limit_by_time.get(&time);
        let point = BreadthPoint {
            timestamp_ms: china_timestamp(datetime),
            rise_count: up,
            fall_count: down,
            limit_up_count: limits.and_then(|tick| valid_count(tick.price, up)),
            limit_down_count: limits.and_then(|tick| valid_count(tick.average, down)),
        };
        by_time.insert(point.timestamp_ms, point);
    }
    if by_time.is_empty() {
        return Err(Error::NoData("breadth timeline"));
    }
    Ok(by_time.into_values().collect())
}
pub fn append_breadth_close(
    points: &mut Vec<BreadthPoint>,
    updated: NaiveDateTime,
    breadth: &Breadth,
) {
    let Some(last) = points.last() else {
        return;
    };
    if breadth.up + breadth.down == 0 {
        return;
    }
    let close = updated.date().and_hms_opt(15, 0, 0).unwrap();
    let last_date = chrono::DateTime::from_timestamp_millis(last.timestamp_ms)
        .map(|stamp| (stamp + chrono::Duration::hours(8)).date_naive());
    if updated < close || last_date != Some(updated.date()) {
        return;
    }
    let point = BreadthPoint {
        timestamp_ms: china_timestamp(close),
        rise_count: breadth.up,
        fall_count: breadth.down,
        limit_up_count: breadth.limit_up,
        limit_down_count: breadth.limit_down,
    };
    if last.timestamp_ms == point.timestamp_ms {
        *points.last_mut().unwrap() = point;
    } else if last.timestamp_ms < point.timestamp_ms {
        points.push(point);
    }
}
