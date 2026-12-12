//! Typed asynchronous API layered over the standard-protocol transport.
//!
//! Construct this wrapper from a connected [`super::StandardClient`], or use
//! [`Client::connect`] to delegate connection setup to that transport. No setup
//! request is sent automatically.

use tokio::net::ToSocketAddrs;

use chrono::{DateTime, FixedOffset, NaiveDate};

use crate::{
    protocol::standard::{
        self, CallAuctionResp, CodeResp, ConnectResp, CountResp, GbbqResp, KlineContext, KlineResp,
        MinuteResp, Request, ResponseBody, TradeContext, TradeResp,
    },
    Error, Result,
};

use super::StandardClient;

#[cfg(feature = "zhb")]
use crate::protocol::standard::Code;

/// High-level asynchronous API for standard TDX market data.
pub struct Client {
    inner: StandardClient,
}

impl Client {
    /// Connect through the standard transport without sending a setup request.
    pub async fn connect(addr: impl ToSocketAddrs) -> Result<Self> {
        Ok(Self::new(StandardClient::connect(addr).await?))
    }

    /// Wrap an already-connected standard transport.
    pub fn new(inner: StandardClient) -> Self {
        Self { inner }
    }

    /// Borrow the underlying transport.
    pub fn inner(&self) -> &StandardClient {
        &self.inner
    }

    /// Recover the underlying transport.
    pub fn into_inner(self) -> StandardClient {
        self.inner
    }

    /// Send the standard connect/setup request and decode its acknowledgement.
    pub async fn setup(&self) -> Result<ConnectResp> {
        match self.send(Request::Connect).await? {
            ResponseBody::Connect(response) => Ok(response),
            _ => Err(unexpected_body("connect")),
        }
    }

    /// Send and decode a standard heartbeat request.
    pub async fn heartbeat(&self) -> Result<()> {
        match self.send(Request::Heartbeat).await? {
            ResponseBody::Heartbeat => Ok(()),
            _ => Err(unexpected_body("heartbeat")),
        }
    }

    /// Query the number of securities listed on an exchange.
    pub async fn get_count(&self, exchange: crate::Exchange) -> Result<CountResp> {
        match self.send(Request::Count { exchange }).await? {
            ResponseBody::Count(response) => Ok(response),
            _ => Err(unexpected_body("count")),
        }
    }

    /// Fetch one page of security codes starting at the supplied index.
    pub async fn get_codes(&self, exchange: crate::Exchange, start: u16) -> Result<CodeResp> {
        match self.send(Request::Codes { exchange, start }).await? {
            ResponseBody::Codes(response) => Ok(response),
            _ => Err(unexpected_body("codes")),
        }
    }

    /// Fetch all codes in 1,000-record pages, including the Beijing report fallback.
    pub async fn get_codes_all(&self, exchange: crate::Exchange) -> Result<CodeResp> {
        if exchange == crate::Exchange::BJ {
            #[cfg(feature = "zhb")]
            {
                return self.get_beijing_codes().await;
            }
            #[cfg(not(feature = "zhb"))]
            {
                return Err(Error::Unsupported(
                    "Beijing code listing requires the `zhb` feature".into(),
                ));
            }
        }

        let page_size = 1000u16;
        let mut start = 0u16;
        let mut output = CodeResp {
            count: 0,
            list: Vec::new(),
        };
        loop {
            let page = self.get_codes(exchange, start).await?;
            output.count = output
                .count
                .checked_add(page.count)
                .ok_or_else(|| Error::InvalidData("security count overflow".into()))?;
            output.list.extend(page.list);
            if page.count < page_size {
                break;
            }
            start = start
                .checked_add(page_size)
                .ok_or_else(|| Error::InvalidData("security page offset overflow".into()))?;
        }
        Ok(output)
    }

    #[cfg(feature = "zhb")]
    async fn get_beijing_codes(&self) -> Result<CodeResp> {
        use crate::protocol::zhb::{
            extract_zhb_zip, parse_tdxbjmore_cfg, FILE_TDXBJMORE, REPORT_ZHB,
        };

        let zip = self.get_report_file(REPORT_ZHB).await?;
        let files = extract_zhb_zip(&zip)?;
        let config = files
            .iter()
            .find(|(name, _)| {
                name.rsplit('/')
                    .next()
                    .is_some_and(|leaf| leaf.eq_ignore_ascii_case(FILE_TDXBJMORE))
            })
            .map(|(_, bytes)| bytes)
            .ok_or_else(|| {
                Error::InvalidData(format!("{REPORT_ZHB} does not contain {FILE_TDXBJMORE}"))
            })?;
        let codes = parse_tdxbjmore_cfg(config)?;
        let count = u16::try_from(codes.len())
            .map_err(|_| Error::InvalidData("Beijing code count exceeds u16".into()))?;
        Ok(CodeResp {
            count,
            list: codes
                .into_iter()
                .map(|code| Code {
                    code: code.code,
                    multiple: 0,
                    name: code.name,
                    decimal: 0,
                    last_price_yuan: 0.0,
                })
                .collect(),
        })
    }

    /// Fetch the TDX report file used by the Beijing code-list fallback.
    ///
    /// The response is read in 30,000-byte chunks and bounded to the ZIP parser's
    /// 64 MiB compressed-input limit. No temporary files are created.
    #[cfg(feature = "zhb")]
    pub async fn get_report_file(&self, file: &str) -> Result<Vec<u8>> {
        use crate::protocol::zhb::MAX_ZHB_ZIP_SIZE;

        const TYPE_BLOCK_INFO: u16 = 0x06b9;
        const CHUNK_SIZE: u32 = 0x7530;
        const FILE_FIELD_SIZE: usize = 100;
        if file.is_empty() || file.len() > FILE_FIELD_SIZE || !file.is_ascii() {
            return Err(Error::InvalidData(
                "report filename must be 1-100 ASCII bytes".into(),
            ));
        }

        let mut output = Vec::new();
        let mut start = 0u32;
        loop {
            let mut data = vec![0; 8 + FILE_FIELD_SIZE];
            data[..4].copy_from_slice(&start.to_le_bytes());
            data[4..8].copy_from_slice(&CHUNK_SIZE.to_le_bytes());
            data[8..8 + file.len()].copy_from_slice(file.as_bytes());
            let frame = crate::protocol::Frame {
                control: 1,
                r#type: TYPE_BLOCK_INFO,
                data,
                ..crate::protocol::Frame::default()
            };
            let response = self.inner.request(&frame).await?;
            if response.r#type != TYPE_BLOCK_INFO {
                return Err(Error::InvalidFrame(format!(
                    "report response type {:#06x} does not match request",
                    response.r#type
                )));
            }
            if response.data.len() < 4 {
                return Err(Error::InvalidData(
                    "report chunk is shorter than its length header".into(),
                ));
            }
            let chunk = &response.data[4..];
            if chunk.is_empty() {
                break;
            }
            if chunk.len() > CHUNK_SIZE as usize {
                return Err(Error::InvalidData(
                    "report chunk exceeds requested size".into(),
                ));
            }
            if output
                .len()
                .checked_add(chunk.len())
                .map_or(true, |size| size > MAX_ZHB_ZIP_SIZE)
            {
                return Err(Error::InvalidData(
                    "report file exceeds configured size limit".into(),
                ));
            }
            output.extend_from_slice(chunk);
            start = start
                .checked_add(
                    u32::try_from(chunk.len())
                        .map_err(|_| Error::InvalidData("report offset overflow".into()))?,
                )
                .ok_or_else(|| Error::InvalidData("report offset overflow".into()))?;
            if chunk.len() < CHUNK_SIZE as usize {
                break;
            }
        }
        Ok(output)
    }

    /// Fetch quotes and attach the caller-supplied timestamp to each quote candle.
    pub async fn get_quotes(
        &self,
        codes: Vec<String>,
        as_of: DateTime<FixedOffset>,
    ) -> Result<Vec<standard::Quote>> {
        match self.send(Request::Quotes { codes, as_of }).await? {
            ResponseBody::Quotes(response) => Ok(response),
            _ => Err(unexpected_body("quotes")),
        }
    }

    /// Fetch the current intraday minute series for a security.
    pub async fn get_minute(&self, code: impl Into<String>) -> Result<MinuteResp> {
        match self.send(Request::Minute { code: code.into() }).await? {
            ResponseBody::Minute(response) => Ok(response),
            _ => Err(unexpected_body("minute")),
        }
    }

    /// Fetch a historical intraday minute series for a security and date.
    pub async fn get_history_minute(
        &self,
        date: NaiveDate,
        code: impl Into<String>,
    ) -> Result<MinuteResp> {
        match self
            .send(Request::HistoryMinute {
                date,
                code: code.into(),
            })
            .await?
        {
            ResponseBody::HistoryMinute(response) => Ok(response),
            _ => Err(unexpected_body("historical minute")),
        }
    }

    /// Fetch one page of current trades using the supplied date/code context.
    pub async fn get_trade(
        &self,
        context: TradeContext,
        start: u16,
        count: u16,
    ) -> Result<TradeResp> {
        match self
            .send(Request::Trade {
                context,
                start,
                count,
            })
            .await?
        {
            ResponseBody::Trade(response) => Ok(response),
            _ => Err(unexpected_body("trade")),
        }
    }

    /// Fetch one page of historical trades using the supplied date/code context.
    pub async fn get_history_trade(
        &self,
        context: TradeContext,
        start: u16,
        count: u16,
    ) -> Result<TradeResp> {
        match self
            .send(Request::HistoryTrade {
                context,
                start,
                count,
            })
            .await?
        {
            ResponseBody::HistoryTrade(response) => Ok(response),
            _ => Err(unexpected_body("historical trade")),
        }
    }

    /// Fetch call-auction records for the supplied date and security.
    pub async fn get_call_auction(
        &self,
        date: NaiveDate,
        code: impl Into<String>,
    ) -> Result<CallAuctionResp> {
        match self
            .send(Request::CallAuction {
                date,
                code: code.into(),
            })
            .await?
        {
            ResponseBody::CallAuction(response) => Ok(response),
            _ => Err(unexpected_body("call auction")),
        }
    }

    /// Fetch one Kline page using the supplied period/code context.
    pub async fn get_kline(
        &self,
        context: KlineContext,
        start: u16,
        count: u16,
    ) -> Result<KlineResp> {
        match self
            .send(Request::Kline {
                context,
                start,
                count,
            })
            .await?
        {
            ResponseBody::Kline(response) => Ok(response),
            _ => Err(unexpected_body("Kline")),
        }
    }

    /// Fetch all Kline pages, restoring chronological order and linking previous closes.
    pub async fn get_kline_all(&self, context: KlineContext) -> Result<KlineResp> {
        const PAGE_SIZE: u16 = 800;
        let mut output = KlineResp {
            count: 0,
            list: Vec::new(),
            breadth: Vec::new(),
        };
        let mut start = 0u16;
        loop {
            let page = self.get_kline(context.clone(), start, PAGE_SIZE).await?;
            if let (Some(newest), Some(previous)) = (output.list.first_mut(), page.list.last()) {
                newest.last = previous.close;
            }
            output.count = output
                .count
                .checked_add(page.count)
                .ok_or_else(|| Error::InvalidData("Kline count overflow".into()))?;
            let mut list = page.list;
            list.append(&mut output.list);
            output.list = list;
            let mut breadth = page.breadth;
            breadth.append(&mut output.breadth);
            output.breadth = breadth;
            if page.count < PAGE_SIZE {
                break;
            }
            start = start
                .checked_add(PAGE_SIZE)
                .ok_or_else(|| Error::InvalidData("Kline page offset overflow".into()))?;
        }
        Ok(output)
    }

    /// Fetch all current trade pages for one code and date context.
    ///
    /// As in the Go API, trades can arrive between pages; use after market close
    /// when a complete snapshot is required.
    pub async fn get_trade_all(&self, context: TradeContext) -> Result<TradeResp> {
        self.get_trade_pages(context, false).await
    }

    /// Fetch all historical trade pages for one code and date context.
    pub async fn get_history_trade_all(&self, context: TradeContext) -> Result<TradeResp> {
        self.get_trade_pages(context, true).await
    }

    async fn get_trade_pages(&self, context: TradeContext, historical: bool) -> Result<TradeResp> {
        const PAGE_SIZE: u16 = 1800;
        let mut output = TradeResp {
            count: 0,
            list: Vec::new(),
        };
        let mut start = 0u16;
        loop {
            let page = if historical {
                self.get_history_trade(context.clone(), start, PAGE_SIZE)
                    .await?
            } else {
                self.get_trade(context.clone(), start, PAGE_SIZE).await?
            };
            output.count = output
                .count
                .checked_add(page.count)
                .ok_or_else(|| Error::InvalidData("trade count overflow".into()))?;
            let mut trades = page.list;
            trades.append(&mut output.list);
            output.list = trades;
            if page.count < PAGE_SIZE {
                break;
            }
            start = start
                .checked_add(PAGE_SIZE)
                .ok_or_else(|| Error::InvalidData("trade page offset overflow".into()))?;
        }
        Ok(output)
    }

    /// Fetch corporate-action and share-capital-change records for a security.
    pub async fn get_gbbq(&self, code: impl Into<String>) -> Result<GbbqResp> {
        match self.send(Request::Gbbq { code: code.into() }).await? {
            ResponseBody::Gbbq(response) => Ok(response),
            _ => Err(unexpected_body("GBBQ")),
        }
    }

    /// Close the underlying transport.
    pub async fn close(&self) -> Result<()> {
        self.inner.close().await
    }

    async fn send(&self, request: Request) -> Result<ResponseBody> {
        let frame = request.frame()?;
        let response = self.inner.request(&frame).await?;
        request.decode_response(&response)
    }
}

fn unexpected_body(request: &str) -> Error {
    Error::InvalidFrame(format!(
        "standard {request} request decoded to an unexpected response body"
    ))
}

impl From<StandardClient> for Client {
    fn from(inner: StandardClient) -> Self {
        Self::new(inner)
    }
}
