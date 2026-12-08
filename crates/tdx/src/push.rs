//! Dedicated mainland 0x0547 stream. Protocol and captured fixture semantics are
//! adapted from the MIT gotdx bridge; this socket never enters a request lane.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

use tokio::{sync::watch, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{
    Error, Result, TdxClient,
    config::RequestOptions,
    dto::*,
    network::{self, Connection, Context},
    protocol::{self, Request},
};

pub const PUSH_MAX_SYMBOLS: usize = 30;

/// Dropping the subscription stops its task and closes its dedicated socket.
pub struct PushSubscription {
    receiver: watch::Receiver<PushSnapshot>,
    stop: CancellationToken,
}
impl PushSubscription {
    pub fn snapshot(&self) -> PushSnapshot {
        self.receiver.borrow().clone()
    }
    /// A watch channel coalesces updates while consumers are busy, bounding memory.
    pub async fn changed(&mut self) -> Option<PushSnapshot> {
        self.receiver.changed().await.ok()?;
        Some(self.receiver.borrow_and_update().clone())
    }
    pub fn cancel(&self) {
        self.stop.cancel();
    }
}
impl Drop for PushSubscription {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

pub fn refresh_interval(value: Duration) -> Duration {
    value.clamp(Duration::from_millis(500), Duration::from_secs(10))
}
pub fn select_targets(targets: &[PushTarget]) -> (Vec<PushTarget>, Vec<Symbol>, Vec<Symbol>) {
    let mut selected = Vec::new();
    let mut unsupported = Vec::new();
    let mut over_limit = Vec::new();
    let mut seen = HashSet::new();
    for target in targets {
        if target.symbol.family != MarketFamily::Main
            || target.symbol.market > u8::MAX as u16
            || target.symbol.code.len() != 6
            || !target.symbol.code.bytes().all(|b| b.is_ascii_digit())
        {
            unsupported.push(target.symbol.clone());
            continue;
        }
        if !seen.insert(target.symbol.clone()) {
            continue;
        }
        if selected.len() == PUSH_MAX_SYMBOLS {
            over_limit.push(target.symbol.clone());
        } else {
            selected.push(target.clone());
        }
    }
    (selected, unsupported, over_limit)
}
pub fn push_request(targets: &[PushTarget]) -> Result<Request> {
    if targets.len() > PUSH_MAX_SYMBOLS {
        return Err(Error::InvalidRequest(
            "push subscription exceeds 30 symbols".into(),
        ));
    }
    let mut payload = (targets.len() as u16).to_le_bytes().to_vec();
    for target in targets {
        if target.symbol.family != MarketFamily::Main
            || target.symbol.market > 255
            || target.symbol.code.len() != 6
            || !target.symbol.code.bytes().all(|v| v.is_ascii_digit())
        {
            return Err(Error::InvalidRequest(
                "push requires six digit mainland symbols".into(),
            ));
        }
        payload.push(target.symbol.market as u8);
        payload.extend_from_slice(target.symbol.code.as_bytes());
        payload.extend_from_slice(&[0; 4]);
    }
    Ok(Request::standard(protocol::PUSH, payload))
}
/// First byte: six magnitude bits and sign; subsequent bytes: seven magnitude bits.
pub fn decode_varint(data: &[u8], offset: &mut usize) -> Result<i64> {
    let first = *data
        .get(*offset)
        .ok_or_else(|| Error::protocol(protocol::PUSH, *offset, "truncated signed varint"))?;
    *offset += 1;
    let negative = first & 0x40 != 0;
    let mut magnitude = (first & 0x3f) as u64;
    let mut continuation = first & 0x80 != 0;
    let mut shift = 6;
    while continuation {
        let byte = *data.get(*offset).ok_or_else(|| {
            Error::protocol(protocol::PUSH, *offset, "unterminated signed varint")
        })?;
        *offset += 1;
        let part = (byte & 0x7f) as u64;
        if shift >= 64 || part > (u64::MAX >> shift) {
            return Err(Error::protocol(
                protocol::PUSH,
                *offset - 1,
                "signed varint overflow",
            ));
        }
        magnitude |= part << shift;
        continuation = byte & 0x80 != 0;
        shift += 7;
    }
    if magnitude > i64::MAX as u64 {
        return Err(Error::protocol(
            protocol::PUSH,
            *offset,
            "signed varint exceeds i64",
        ));
    }
    let value = magnitude as i64;
    Ok(if negative { -value } else { value })
}

pub fn decode_push(
    body: &[u8],
    targets: &[PushTarget],
    updated_at_ms: i64,
) -> Result<Vec<PushQuote>> {
    let bytes: Vec<_> = body.iter().map(|byte| byte ^ 0x93).collect();
    if bytes.len() < 2 {
        return Err(Error::protocol(
            protocol::PUSH,
            0,
            "push payload is too short",
        ));
    }
    let count = u16::from_le_bytes(bytes[..2].try_into().unwrap()) as usize;
    if count == 0 {
        return Ok(Vec::new());
    }
    if count > 100 {
        return Err(Error::protocol(
            protocol::PUSH,
            0,
            "push record count exceeds protocol limit",
        ));
    }
    let records = split_records(&bytes[2..], targets, count)?;
    let index: HashMap<_, _> = targets
        .iter()
        .map(|t| ((t.symbol.market, t.symbol.code.as_str()), t))
        .collect();
    let mut quotes = Vec::new();
    for record in records {
        if record.len() < 9 {
            return Err(Error::protocol(
                protocol::PUSH,
                2,
                "push record is truncated",
            ));
        }
        let code = std::str::from_utf8(&record[1..7])
            .map_err(|_| Error::protocol(protocol::PUSH, 3, "invalid push symbol"))?;
        let Some(target) = index.get(&(record[0] as u16, code)) else {
            continue;
        };
        // Unknown precision must not create a plausible but incorrectly scaled price.
        let Some(decimals) = target.decimals.filter(|d| *d <= 8) else {
            continue;
        };
        let mut offset = 9;
        let mut deltas = [0i64; 5];
        for value in &mut deltas {
            *value = decode_varint(record, &mut offset)?;
        }
        let scale = 10f64.powi(decimals.max(2) as i32);
        let price = deltas[0] as f64 / scale;
        if !price.is_finite() || price <= 0.0 {
            continue;
        }
        let previous_close = deltas[0]
            .checked_add(deltas[1])
            .map(|value| value as f64 / scale)
            .filter(|value| value.is_finite() && *value > 0.0);
        let change = previous_close.map(|previous| price - previous);
        let percent = change
            .zip(previous_close)
            .map(|(change, previous)| change / previous * 100.0)
            .filter(|value| value.is_finite());
        quotes.push(PushQuote {
            symbol: target.symbol.clone(),
            price,
            previous_close,
            change,
            percent,
            updated_at_ms,
        });
    }
    Ok(quotes)
}
fn split_records<'a>(
    bytes: &'a [u8],
    targets: &[PushTarget],
    count: usize,
) -> Result<Vec<&'a [u8]>> {
    if count == 1 {
        return Ok(vec![bytes]);
    }
    let markers: Vec<[u8; 7]> = targets
        .iter()
        .filter_map(|target| {
            if target.symbol.market > 255 || target.symbol.code.len() != 6 {
                return None;
            }
            let mut marker = [0; 7];
            marker[0] = target.symbol.market as u8;
            marker[1..].copy_from_slice(target.symbol.code.as_bytes());
            Some(marker)
        })
        .collect();
    let mut starts = vec![0];
    let mut from = 7;
    while starts.len() < count {
        if from > bytes.len() {
            return Err(Error::protocol(
                protocol::PUSH,
                from,
                "missing push record marker",
            ));
        }
        let next = bytes[from..]
            .windows(7)
            .position(|window| markers.iter().any(|marker| marker == window))
            .map(|offset| offset + from)
            .ok_or_else(|| Error::protocol(protocol::PUSH, from, "missing push record marker"))?;
        // A candidate must contain a header and five varints, reducing accidental
        // matches against binary fields which happen to resemble a symbol tag.
        let mut offset = next + 9;
        for _ in 0..5 {
            decode_varint(bytes, &mut offset)?;
        }
        starts.push(next);
        from = next + 7;
    }
    let mut records = Vec::with_capacity(count);
    for (index, start) in starts.iter().enumerate() {
        records.push(&bytes[*start..starts.get(index + 1).copied().unwrap_or(bytes.len())]);
    }
    Ok(records)
}

impl TdxClient {
    pub async fn subscribe(&self, request: PushRequest) -> Result<PushSubscription> {
        let (mut targets, unsupported, over_limit) = select_targets(&request.targets);
        let missing: Vec<_> = targets
            .iter()
            .filter(|target| target.decimals.is_none())
            .map(|target| target.symbol.clone())
            .collect();
        if !missing.is_empty() {
            let reply = self
                .raw_quotes(&missing, FieldBitmap::new(&[Field::DecimalPoint]))
                .await?;
            for target in &mut targets {
                if target.decimals.is_none() {
                    target.decimals = reply
                        .items
                        .iter()
                        .find(|quote| quote.symbol == target.symbol)
                        .and_then(|quote| quote.unsigned(Field::DecimalPoint))
                        .and_then(|d| u8::try_from(d).ok())
                        .filter(|d| *d <= 8);
                }
            }
        }
        let snapshot = PushSnapshot {
            running: !targets.is_empty(),
            unsupported,
            over_limit,
            last_error: targets
                .iter()
                .any(|target| target.decimals.is_none())
                .then(|| "some push prices are unavailable until quote precision is known".into()),
            ..Default::default()
        };
        let (sender, receiver) = watch::channel(snapshot);
        let stop = self.options.cancellation.child_token();
        let subscription = PushSubscription {
            receiver,
            stop: stop.clone(),
        };
        if targets.is_empty() {
            return Ok(subscription);
        }
        let client = self.clone();
        tokio::spawn(async move {
            client
                .push_loop(targets, request.refresh_interval, sender, stop)
                .await;
        });
        Ok(subscription)
    }
    async fn push_loop(
        &self,
        targets: Vec<PushTarget>,
        interval: Option<Duration>,
        sender: watch::Sender<PushSnapshot>,
        stop: CancellationToken,
    ) {
        let config = self.config();
        let mut backoff = config.push.minimum_backoff;
        loop {
            if stop.is_cancelled() || self.inner.shutdown.is_cancelled() || sender.is_closed() {
                break;
            }
            let config = self.config();
            let options = RequestOptions {
                cancellation: stop.clone(),
                timeout: Some(Duration::from_secs(365 * 86400)),
            };
            let context = Context::new(
                &options,
                self.inner.shutdown.clone(),
                Duration::from_secs(365 * 86400),
            );
            let epoch = self.epoch(MarketFamily::Main);
            let frames_before = sender.borrow().frames;
            let result = self
                .push_session(
                    &targets,
                    refresh_interval(interval.unwrap_or(config.push.refresh_interval)),
                    &sender,
                    &context,
                    epoch,
                )
                .await;
            sender.send_modify(|state| state.connected = false);
            match result {
                Ok(()) if epoch != self.epoch(MarketFamily::Main) => {
                    backoff = config.push.minimum_backoff;
                    continue;
                }
                Ok(()) => {}
                Err(Error::Cancelled | Error::Shutdown) => break,
                Err(error) => {
                    sender.send_modify(|state| state.last_error = Some(error.to_string()))
                }
            }
            let had_frames = sender.borrow().frames > frames_before;
            if had_frames {
                backoff = config.push.minimum_backoff;
            }
            if context
                .run("push reconnect backoff", async {
                    tokio::time::sleep(backoff).await;
                    Ok(())
                })
                .await
                .is_err()
            {
                break;
            }
            backoff = backoff.saturating_mul(2).min(config.push.maximum_backoff);
        }
        sender.send_modify(|state| {
            state.running = false;
            state.connected = false;
        });
    }
    async fn push_session(
        &self,
        targets: &[PushTarget],
        interval: Duration,
        sender: &watch::Sender<PushSnapshot>,
        context: &Context,
        epoch: u64,
    ) -> Result<()> {
        let config = self.config();
        let servers = self
            .server_order(MarketFamily::Main, &config, context)
            .await?;
        let hello = Request::standard(protocol::HELLO, vec![1]);
        let mut connection = None;
        let mut last_error = None;
        for server in servers {
            let result = async {
                let stream =
                    network::connect(&server, &config.network, config.timeouts.connect, context)
                        .await?;
                let mut connection =
                    Connection::new(stream, server.clone(), config.max_response_bytes);
                connection
                    .exchange(&hello, config.timeouts.exchange, context)
                    .await?;
                Ok(connection)
            }
            .await;
            match result {
                Ok(current) => {
                    connection = Some(current);
                    break;
                }
                Err(error) => {
                    if matches!(error, Error::Cancelled | Error::Shutdown) {
                        return Err(error);
                    }
                    if error.is_transport() {
                        self.mark_failure(MarketFamily::Main, &server, &config)
                            .await;
                    }
                    last_error = Some(error);
                }
            }
        }
        let mut connection =
            connection.ok_or_else(|| last_error.unwrap_or(Error::NoServers("main push")))?;
        sender.send_modify(|state| {
            state.connected = true;
            state.last_error = None;
        });
        let request = push_request(targets)?;
        let mut sequence = 0u32;
        let mut next_send = Instant::now();
        let mut quotes = BTreeMap::new();
        loop {
            if epoch != self.epoch(MarketFamily::Main) {
                return Ok(());
            }
            if Instant::now() >= next_send {
                sequence = sequence.wrapping_add(1);
                connection
                    .write(&request, sequence, config.timeouts.exchange, context)
                    .await?;
                sender.send_modify(|state| state.refreshes += 1);
                next_send = Instant::now() + interval;
            }
            let wake = next_send.min(Instant::now() + Duration::from_millis(500));
            // read_frame keeps fragments in Connection.decoder. Cancelling this
            // read at a refresh deadline therefore preserves every received byte.
            let frame = tokio::select! {
                biased;
                _ = context.shutdown.cancelled() => return Err(Error::Shutdown),
                _ = context.request_cancel.cancelled() => return Err(Error::Cancelled),
                _ = tokio::time::sleep_until(wake) => continue,
                result = connection.read_frame() => result,
            }?;
            if frame.method != protocol::PUSH {
                continue;
            }
            next_send = Instant::now() + interval;
            let now = chrono::Utc::now().timestamp_millis();
            let updates = match decode_push(&frame.body, targets, now) {
                Ok(updates) => updates,
                Err(error) => {
                    sender.send_modify(|state| state.last_error = Some(error.to_string()));
                    continue;
                }
            };
            if updates.is_empty() {
                continue;
            }
            for quote in updates {
                quotes.insert(quote.symbol.clone(), quote);
            }
            sender.send_modify(|state| {
                state.quotes = quotes.values().cloned().collect();
                state.updated_at_ms = Some(now);
                state.frames += 1;
                state.last_error = None;
            });
        }
    }
}
