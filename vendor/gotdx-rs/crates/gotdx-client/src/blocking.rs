//! Optional blocking façade over the async client.
//!
//! Each blocking client owns a multi-thread Tokio runtime. Calling it from
//! inside another Tokio runtime is rejected with an error instead of panicking.

use std::time::Duration;

use gotdx_proto::protocols::{
    AuctionData, CompanyCategory, EncryptedQuoteItem, GetHistoryOrdersReply, GetIndexInfoReply,
    GetQuotesListReply, GetQuotesReply, GetSecurityBarsReply, GetSecurityQuotesReply,
    GetTopBoardReply, GetTransactionDataReply, GetVolumeProfileReply, HistoryMinuteTimeData,
    HistoryTransactionData, MinuteTimeData, QuoteListItem, Security, SecurityBar, SecurityQuote,
    TransactionData, UnusualData, XDXRItem,
};
use tokio::runtime::{Builder as RuntimeBuilder, Handle, Runtime};

use crate::error::{Error, Result};
use crate::high::CompanyInfoBundle;
use crate::options::{ClientOptions, Mode};
use crate::{Client as AsyncClient, ClientBuilder as AsyncBuilder};

/// Blocking TDX client.
pub struct Client {
    runtime: Runtime,
    inner: AsyncClient,
}

/// Builder for a blocking client.
#[derive(Clone)]
pub struct ClientBuilder {
    inner: AsyncBuilder,
}

impl Client {
    /// Creates a blocking client from an already-built async client.
    pub fn new(inner: AsyncClient) -> Result<Self> {
        Self::ensure_outside_runtime()?;
        let runtime = RuntimeBuilder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(Error::Io)?;
        Ok(Self { runtime, inner })
    }

    pub fn main() -> ClientBuilder {
        ClientBuilder::new(Mode::Main)
    }

    pub fn ex() -> ClientBuilder {
        ClientBuilder::new(Mode::Ex)
    }

    pub fn mac() -> ClientBuilder {
        ClientBuilder::new(Mode::Mac)
    }

    pub fn mac_ex() -> ClientBuilder {
        ClientBuilder::new(Mode::MacEx)
    }

    /// Returns the underlying async client (usable from an async context).
    pub fn as_async(&self) -> &AsyncClient {
        &self.inner
    }

    pub fn connect(&self) -> Result<()> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(self.inner.connect())
    }

    pub fn disconnect(&self) -> Result<()> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(self.inner.disconnect())
    }

    pub fn current_address(&self) -> Option<String> {
        self.inner.current_address()
    }

    pub fn mode(&self) -> Mode {
        self.inner.mode()
    }

    pub fn stock_count(&self, market: u8) -> Result<u16> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(self.inner.stock_count(market))
    }

    pub fn stock_list(&self, market: u8, start: u32, count: u32) -> Result<Vec<Security>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_list(market, start, count))
    }

    pub fn stock_all(&self, market: u8) -> Result<Vec<Security>> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(self.inner.stock_all(market))
    }

    pub fn stock_quotes_detail(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<Vec<SecurityQuote>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_quotes_detail(markets, codes))
    }

    pub fn stock_quotes_list(
        &self,
        category: u8,
        start: u16,
        count: u16,
        sort_type: u16,
        reverse: bool,
        filter: u16,
    ) -> Result<Vec<QuoteListItem>> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(
            self.inner
                .stock_quotes_list(category, start, count, sort_type, reverse, filter),
        )
    }

    pub fn stock_quotes(&self, markets: &[u8], codes: &[&str]) -> Result<Vec<QuoteListItem>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_quotes(markets, codes))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stock_kline(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
        times: u16,
        adjust: u16,
    ) -> Result<Vec<SecurityBar>> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(
            self.inner
                .stock_kline(category, market, code, start, count, times, adjust),
        )
    }

    pub fn stock_tick_chart(
        &self,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<Vec<MinuteTimeData>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_tick_chart(market, code, start, count))
    }

    pub fn stock_history_tick_chart(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<Vec<HistoryMinuteTimeData>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_history_tick_chart(date, market, code))
    }

    pub fn stock_transaction(
        &self,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<Vec<TransactionData>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_transaction(market, code, start, count))
    }

    pub fn stock_full_transaction(&self, market: u8, code: &str) -> Result<Vec<TransactionData>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_full_transaction(market, code))
    }

    pub fn stock_history_transaction(
        &self,
        date: u32,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<Vec<HistoryTransactionData>> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(
            self.inner
                .stock_history_transaction(date, market, code, start, count),
        )
    }

    pub fn stock_history_full_transaction(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<Vec<HistoryTransactionData>> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(
            self.inner
                .stock_history_full_transaction(date, market, code),
        )
    }

    pub fn stock_index_info(&self, market: u8, code: &str) -> Result<GetIndexInfoReply> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_index_info(market, code))
    }

    pub fn stock_index_momentum(&self, market: u8, code: &str) -> Result<Vec<i64>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_index_momentum(market, code))
    }

    pub fn stock_volume_profile(&self, market: u8, code: &str) -> Result<GetVolumeProfileReply> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_volume_profile(market, code))
    }

    pub fn stock_auction(
        &self,
        market: u8,
        code: &str,
        start: u32,
        count: u32,
    ) -> Result<Vec<AuctionData>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_auction(market, code, start, count))
    }

    pub fn stock_full_auction(&self, market: u8, code: &str) -> Result<Vec<AuctionData>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_full_auction(market, code))
    }

    pub fn stock_top_board(&self, category: u8, size: u8) -> Result<GetTopBoardReply> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_top_board(category, size))
    }

    pub fn stock_unusual(&self, market: u8, start: u32, count: u32) -> Result<Vec<UnusualData>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_unusual(market, start, count))
    }

    pub fn stock_chart_sampling(&self, market: u8, code: &str) -> Result<Vec<f64>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_chart_sampling(market, code))
    }

    pub fn stock_quotes_encrypt(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<Vec<EncryptedQuoteItem>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_quotes_encrypt(markets, codes))
    }

    pub fn stock_list_old(&self, market: u8, start: u16) -> Result<Vec<Security>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_list_old(market, start))
    }

    pub fn stock_history_orders(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<GetHistoryOrdersReply> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_history_orders(date, market, code))
    }

    pub fn stock_company_categories(&self, market: u8, code: &str) -> Result<Vec<CompanyCategory>> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.stock_company_categories(market, code))
    }

    pub fn stock_f10(&self, market: u8, code: &str) -> Result<CompanyInfoBundle> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(self.inner.stock_f10(market, code))
    }

    pub fn stock_xdxr(&self, market: u8, code: &str) -> Result<Vec<XDXRItem>> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(self.inner.stock_xdxr(market, code))
    }

    pub fn get_security_count(
        &self,
        market: u8,
    ) -> Result<gotdx_proto::protocols::GetSecurityCountReply> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(self.inner.get_security_count(market))
    }

    pub fn get_security_list_range(
        &self,
        market: u8,
        start: u32,
        count: u32,
    ) -> Result<gotdx_proto::protocols::GetSecurityListReply> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.get_security_list_range(market, start, count))
    }

    pub fn get_security_quotes(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<GetSecurityQuotesReply> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.get_security_quotes(markets, codes))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get_kline(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
        times: u16,
        adjust: u16,
    ) -> Result<GetSecurityBarsReply> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(
            self.inner
                .get_kline(category, market, code, start, count, times, adjust),
        )
    }

    pub fn get_quotes(&self, markets: &[u8], codes: &[&str]) -> Result<GetQuotesReply> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(self.inner.get_quotes(markets, codes))
    }

    pub fn get_quotes_list(
        &self,
        category: u8,
        start: u16,
        count: u16,
        sort_type: u16,
        reverse: bool,
        filter: u16,
    ) -> Result<GetQuotesListReply> {
        Self::ensure_outside_runtime()?;
        self.runtime.block_on(
            self.inner
                .get_quotes_list(category, start, count, sort_type, reverse, filter),
        )
    }

    pub fn get_transaction_data(
        &self,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<GetTransactionDataReply> {
        Self::ensure_outside_runtime()?;
        self.runtime
            .block_on(self.inner.get_transaction_data(market, code, start, count))
    }

    fn ensure_outside_runtime() -> Result<()> {
        if Handle::try_current().is_ok() {
            return Err(Error::InvalidInput(
                "blocking client cannot be used inside a Tokio runtime".to_string(),
            ));
        }
        Ok(())
    }
}

impl ClientBuilder {
    pub fn new(mode: Mode) -> Self {
        Self {
            inner: AsyncBuilder::new(mode),
        }
    }

    pub fn options(&self) -> &ClientOptions {
        self.inner.options()
    }

    pub fn tcp_address(mut self, address: impl Into<String>) -> Self {
        self.inner = self.inner.tcp_address(address);
        self
    }

    pub fn tcp_address_pool(mut self, addresses: impl IntoIterator<Item = String>) -> Self {
        self.inner = self.inner.tcp_address_pool(addresses);
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.inner = self.inner.timeout(timeout);
        self
    }

    pub fn timeout_secs(mut self, seconds: u64) -> Self {
        self.inner = self.inner.timeout_secs(seconds);
        self
    }

    pub fn pool_size(mut self, size: usize) -> Self {
        self.inner = self.inner.pool_size(size);
        self
    }

    pub fn single_connection_mode(mut self) -> Self {
        self.inner = self.inner.single_connection_mode();
        self
    }

    pub fn empty_node_switch_disabled(mut self, disabled: bool) -> Self {
        self.inner = self.inner.empty_node_switch_disabled(disabled);
        self
    }

    pub fn guard_disabled(mut self, disabled: bool) -> Self {
        self.inner = self.inner.guard_disabled(disabled);
        self
    }

    pub fn guard_config(mut self, fail_threshold: u32, open_timeout: Duration) -> Self {
        self.inner = self.inner.guard_config(fail_threshold, open_timeout);
        self
    }

    /// Builds the blocking client (creates its own runtime).
    pub fn build(self) -> Result<Client> {
        Client::new(self.inner.build())
    }
}
