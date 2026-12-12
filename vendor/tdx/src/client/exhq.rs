//! Typed asynchronous API layered over the extended-market transport.
//!
//! Wrap a connected [`super::ExtendedClient`] with [`Client::new`]. Setup is
//! explicit and sent as an untracked write because the server's acknowledgement
//! is intentionally not awaited by the ExHq transport API.

use tokio::net::ToSocketAddrs;

use crate::{
    protocol::{exhq as protocol, Frame},
    Result,
};

use super::ExtendedClient;
/// High-level asynchronous API for ExHq market data.
pub struct Client {
    inner: ExtendedClient,
}

impl Client {
    /// Connect to the ExHq server without sending setup automatically.
    pub async fn connect(addr: impl ToSocketAddrs) -> Result<Self> {
        Ok(Self::new(ExtendedClient::connect(addr).await?))
    }

    /// Wrap an already-connected extended-market transport.
    pub fn new(inner: ExtendedClient) -> Self {
        Self { inner }
    }

    /// Borrow the underlying transport.
    pub fn inner(&self) -> &ExtendedClient {
        &self.inner
    }

    /// Recover the underlying transport.
    pub fn into_inner(self) -> ExtendedClient {
        self.inner
    }

    /// Send the ExHq setup handshake without registering or awaiting a response.
    pub async fn setup(&self) -> Result<()> {
        self.inner.write_untracked(&protocol::frame_setup()).await
    }

    /// Send the login handshake without awaiting its reply.
    ///
    /// Extended servers expect it once per connection before count/list/detail
    /// requests, so a caller that owns the connection should send it first.
    pub async fn login(&self) -> Result<()> {
        let frame = protocol::frame_setup();
        let request_id = self.inner.send_untracked(&frame).await?;
        // The reply carries the request identifier; drop it so a reused value
        // can never satisfy a later request.
        self.inner.discard_reply(request_id);
        Ok(())
    }

    /// Fetch the ExHq market table.
    pub async fn markets(&self) -> Result<protocol::ExPage<protocol::ExMarket>> {
        let response = self.send(protocol::frame_markets()).await?;
        protocol::decode_markets(&response)
    }

    /// Fetch total instrument count and the decoder-preserved envelope.
    pub async fn count(&self) -> Result<protocol::ExCount> {
        let response = self.send(protocol::frame_count()).await?;
        protocol::decode_count(&response)
    }

    /// Fetch the extended category (goods-type) table.
    pub async fn categories(&self) -> Result<protocol::ExPage<protocol::ExCategory>> {
        let response = self.send(protocol::frame_category_list()).await?;
        protocol::decode_category_list(&response)
    }

    /// Fetch one page of instruments.
    pub async fn instruments(
        &self,
        start: u32,
        count: u16,
    ) -> Result<protocol::ExPage<protocol::ExInstrument>> {
        let response = self.send(protocol::frame_instrument(start, count)).await?;
        protocol::decode_instrument(&response)
    }

    /// Fetch the five-level quote for one market and symbol.
    pub async fn quote(&self, market: u8, code: &str) -> Result<protocol::ExQuote> {
        let response = self.send(protocol::frame_quote(market, code)?).await?;
        protocol::decode_quote(&response)
    }

    /// Fetch one page of batch quotes; category 2 is Hong Kong and 3 is futures.
    pub async fn quote_list(
        &self,
        market: u8,
        category: u8,
        start: u16,
        count: u16,
    ) -> Result<protocol::ExPage<protocol::ExQuoteListItem>> {
        let response = self
            .send(protocol::frame_quote_list(market, start, count))
            .await?;
        protocol::decode_quote_list(&response, protocol::ExQuoteListCache { category })
    }

    /// Fetch one bar page, retaining the category for timestamp decoding.
    pub async fn bars(
        &self,
        category: u8,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<protocol::ExPage<protocol::ExKline>> {
        let response = self
            .send(protocol::frame_bars(category, market, code, start, count)?)
            .await?;
        protocol::decode_bars(&response, protocol::ExBarsCache { category })
    }

    /// Fetch current minute observations.
    pub async fn minute(
        &self,
        market: u8,
        code: &str,
    ) -> Result<protocol::ExPage<protocol::ExMinuteTick>> {
        let response = self.send(protocol::frame_minute(market, code)?).await?;
        protocol::decode_minute(&response)
    }

    /// Fetch historical minute observations for a YYYYMMDD date.
    pub async fn hist_minute(
        &self,
        market: u8,
        code: &str,
        date: u32,
    ) -> Result<protocol::ExPage<protocol::ExMinuteTick>> {
        let response = self
            .send(protocol::frame_hist_minute(market, code, date)?)
            .await?;
        protocol::decode_hist_minute(&response)
    }

    /// Fetch current trades, retaining the requested market for trade decoding.
    pub async fn trade(
        &self,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<protocol::ExPage<protocol::ExTradeTick>> {
        let response = self
            .send(protocol::frame_trade(market, code, start, count)?)
            .await?;
        protocol::decode_trade(&response, protocol::ExTradeCache { market })
    }

    /// Fetch historical trades for a YYYYMMDD date.
    pub async fn hist_trade(
        &self,
        market: u8,
        code: &str,
        date: u32,
        start: u16,
        count: u16,
    ) -> Result<protocol::ExPage<protocol::ExTradeTick>> {
        let response = self
            .send(protocol::frame_hist_trade(
                market, code, date, start, count,
            )?)
            .await?;
        protocol::decode_hist_trade(&response, protocol::ExTradeCache { market })
    }

    /// Fetch the historical bar range between two YYYYMMDD date words.
    pub async fn bars_range(
        &self,
        market: u8,
        code: &str,
        date: u32,
        date2: u32,
    ) -> Result<protocol::ExPage<protocol::ExRangeKline>> {
        let response = self
            .send(protocol::frame_bars_range(market, code, date, date2)?)
            .await?;
        protocol::decode_bars_range(&response)
    }

    /// Close the underlying transport.
    pub async fn close(&self) -> Result<()> {
        self.inner.close().await
    }

    async fn send(&self, frame: Frame) -> Result<crate::protocol::Response> {
        self.inner.request(&frame).await
    }
}

impl From<ExtendedClient> for Client {
    fn from(inner: ExtendedClient) -> Self {
        Self::new(inner)
    }
}
