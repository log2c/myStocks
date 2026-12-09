//! High-level `Stock*` methods with decimal-point correction and turnover.

use std::collections::{HashMap, HashSet};

use chrono::{Datelike, NaiveTime};

use gotdx_proto::protocols::{
    AuctionData, CompanyCategory, EncryptedQuoteItem, GetFinanceInfoReply, GetHistoryOrdersReply,
    GetHistoryTransactionDataWithTransReply, GetIndexBarsReply, GetIndexInfoReply,
    GetQuotesListReply, GetQuotesReply, GetSecurityBarsReply, GetSecurityQuotesReply,
    GetTopBoardReply, GetTransactionDataReply, GetVolumeProfileReply, HistoryMinuteTimeData,
    HistoryOrderData, HistoryTransactionData, MinuteTimeData, QuoteListItem, RawDataReply,
    Security, SecurityBar, SecurityQuote, TransactionData, UnusualData, XDXRItem,
};

use crate::block::{
    parse_block_flat, parse_block_groups, parse_csv, parse_table, BlockFlatItem, BlockGroup,
};
use crate::client::Client;
use crate::error::Result;

type Key = (u8, String);

/// One F10 section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompanyInfoSection {
    pub name: String,
    pub content: String,
}

/// Aggregated F10 response.
#[derive(Debug, Clone, Default)]
pub struct CompanyInfoBundle {
    pub sections: Vec<CompanyInfoSection>,
    pub xdxr: Vec<XDXRItem>,
    pub finance: Option<GetFinanceInfoReply>,
}

impl Client {
    /// Returns the market security count.
    pub async fn stock_count(&self, market: u8) -> Result<u16> {
        Ok(self.get_security_count(market).await?.count)
    }

    async fn load_decimal_map(&self, keys: &[Key]) -> HashMap<Key, i8> {
        let mut out = HashMap::with_capacity(keys.len());
        let mut missing_markets = HashSet::new();
        {
            let cache = self
                .inner()
                .decimal
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for key in keys {
                if key.1.is_empty() {
                    continue;
                }
                if let Some(decimal) = cache.points.get(key) {
                    out.insert(key.clone(), *decimal);
                } else if !cache.loaded.contains(&key.0) {
                    missing_markets.insert(key.0);
                }
            }
        }
        for market in missing_markets {
            self.load_decimal_market(market).await;
        }
        {
            let cache = self
                .inner()
                .decimal
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for key in keys {
                if key.1.is_empty() || out.contains_key(key) {
                    continue;
                }
                if let Some(decimal) = cache.points.get(key) {
                    out.insert(key.clone(), *decimal);
                }
            }
        }
        out
    }

    async fn load_decimal_market(&self, market: u8) {
        if self
            .inner()
            .decimal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .loaded
            .contains(&market)
        {
            return;
        }
        let page_size = u32::from(gotdx_types::constants::DefaultSecurityListCount);
        let mut start = 0u32;
        loop {
            let reply = match self.get_security_list_range(market, start, page_size).await {
                Ok(reply) => reply,
                Err(_) => return,
            };
            {
                let mut cache = self
                    .inner()
                    .decimal
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                for item in &reply.list {
                    if item.code.is_empty() {
                        continue;
                    }
                    cache
                        .points
                        .insert((market, item.code.clone()), item.decimal_point);
                }
            }
            if reply.list.is_empty() || u32::from(reply.count) < page_size {
                break;
            }
            start = start.saturating_add(page_size);
        }
        self.inner()
            .decimal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .loaded
            .insert(market);
    }

    async fn load_float_shares_map(&self, keys: &[Key]) -> HashMap<Key, f64> {
        let mut out = HashMap::with_capacity(keys.len());
        let mut seen = HashSet::with_capacity(keys.len());
        for key in keys {
            if key.1.is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            if let Ok(finance) = self.get_finance_info(key.0, &key.1).await {
                if finance.float_shares > 0.0 {
                    out.insert(key.clone(), f64::from(finance.float_shares));
                }
            }
        }
        out
    }

    /// Returns one page of securities (no decimal/turnover adjustment needed).
    pub async fn stock_list(&self, market: u8, start: u32, count: u32) -> Result<Vec<Security>> {
        Ok(self
            .get_security_list_range(market, start, count)
            .await?
            .list)
    }

    /// Returns all securities of a market, paging until a short page.
    pub async fn stock_all(&self, market: u8) -> Result<Vec<Security>> {
        let mut out = Vec::new();
        let page_size = 1000u32;
        let mut start = 0u32;
        loop {
            let reply = self
                .get_security_list_range(market, start, page_size)
                .await?;
            let count = reply.count;
            out.extend(reply.list);
            if u32::from(count) < page_size {
                break;
            }
            start = start.saturating_add(page_size);
        }
        Ok(out)
    }

    /// Detailed five-level quotes with decimal and turnover correction.
    pub async fn stock_quotes_detail(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<Vec<SecurityQuote>> {
        let reply = self.get_security_quotes(markets, codes).await?;
        let keys: Vec<Key> = markets
            .iter()
            .copied()
            .zip(codes.iter().copied())
            .filter(|(_, code)| !code.is_empty())
            .map(|(market, code)| (market, code.to_string()))
            .collect();
        let decimals = self.load_decimal_map(&keys).await;
        let shares = self.load_float_shares_map(&keys).await;
        let mut list = reply.list;
        apply_decimal_to_security_quotes(&mut list, &decimals);
        apply_turnover_to_security_quotes(&mut list, &shares);
        Ok(list)
    }

    /// Sorted quote list with decimal and turnover correction.
    pub async fn stock_quotes_list(
        &self,
        category: u8,
        start: u16,
        count: u16,
        sort_type: u16,
        reverse: bool,
        filter: u16,
    ) -> Result<Vec<QuoteListItem>> {
        let reply = self
            .get_quotes_list(category, start, count, sort_type, reverse, filter)
            .await?;
        decorate_quote_list(self, reply.list).await
    }

    /// Batch quote snapshots with decimal and turnover correction.
    pub async fn stock_quotes(&self, markets: &[u8], codes: &[&str]) -> Result<Vec<QuoteListItem>> {
        let reply = self.get_quotes(markets, codes).await?;
        decorate_quote_list(self, reply.list).await
    }

    /// Daily/period K-lines with turnover correction.
    #[allow(clippy::too_many_arguments)]
    pub async fn stock_kline(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
        times: u16,
        adjust: u16,
    ) -> Result<Vec<SecurityBar>> {
        let reply = self
            .get_kline(category, market, code, start, count, times, adjust)
            .await?;
        let mut list = reply.list;
        apply_turnover_to_bars(
            &mut list,
            self.load_float_shares_map(&[(market, code.to_string())])
                .await
                .get(&(market, code.to_string()))
                .copied()
                .unwrap_or(0.0),
        );
        Ok(list)
    }

    /// Fetches K-lines until the predicate returns true, then returns the
    /// collected prefix (newest page first, matching Go `StockFullKLine`).
    #[allow(clippy::too_many_arguments)]
    pub async fn stock_full_kline_until<F>(
        &self,
        category: u16,
        market: u8,
        code: &str,
        times: u16,
        adjust: u16,
        mut predicate: F,
    ) -> Result<Vec<SecurityBar>>
    where
        F: FnMut(&SecurityBar) -> bool,
    {
        let mut collected: Vec<SecurityBar> = Vec::new();
        let page = 20u16;
        let mut start = 0u16;
        loop {
            let reply = self
                .get_kline(category, market, code, start, page, times, adjust)
                .await?;
            let count = reply.count;
            let list = reply.list;
            let mut hit = None;
            for index in (0..list.len()).rev() {
                if predicate(&list[index]) {
                    hit = Some(index);
                    break;
                }
            }
            if let Some(index) = hit {
                let mut merged = list[index..].to_vec();
                merged.extend(collected);
                apply_turnover_to_bars(
                    &mut merged,
                    self.load_float_shares_map(&[(market, code.to_string())])
                        .await
                        .get(&(market, code.to_string()))
                        .copied()
                        .unwrap_or(0.0),
                );
                return Ok(merged);
            }
            let mut merged = list;
            merged.extend(collected);
            collected = merged;
            if count < page {
                break;
            }
            start = start.saturating_add(page);
        }
        apply_turnover_to_bars(
            &mut collected,
            self.load_float_shares_map(&[(market, code.to_string())])
                .await
                .get(&(market, code.to_string()))
                .copied()
                .unwrap_or(0.0),
        );
        Ok(collected)
    }

    /// Today's tick chart.
    pub async fn stock_tick_chart(
        &self,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<Vec<MinuteTimeData>> {
        Ok(self.get_tick_chart(market, code, start, count).await?.list)
    }

    /// Historical tick chart.
    pub async fn stock_history_tick_chart(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<Vec<HistoryMinuteTimeData>> {
        Ok(self
            .get_history_minute_time_data(date, market, code)
            .await?
            .list)
    }

    /// Today's transactions for a page.
    pub async fn stock_transaction(
        &self,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<Vec<TransactionData>> {
        Ok(self
            .get_transaction_data(market, code, start, count)
            .await?
            .list)
    }

    /// Today's full transactions, newest page prepended.
    pub async fn stock_full_transaction(
        &self,
        market: u8,
        code: &str,
    ) -> Result<Vec<TransactionData>> {
        let page = 600u16;
        let mut out = Vec::new();
        let mut start = 0u16;
        loop {
            let reply = self.get_transaction_data(market, code, start, page).await?;
            let count = reply.count;
            let mut merged = reply.list;
            merged.extend(out);
            out = merged;
            if count < page {
                break;
            }
            start = start.saturating_add(page);
        }
        Ok(out)
    }

    /// Historical transactions for a page.
    pub async fn stock_history_transaction(
        &self,
        date: u32,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<Vec<HistoryTransactionData>> {
        Ok(self
            .get_history_transaction_data(date, market, code, start, count)
            .await?
            .list)
    }

    /// Historical full transactions, newest page prepended.
    pub async fn stock_history_full_transaction(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<Vec<HistoryTransactionData>> {
        let page = 600u16;
        let mut out = Vec::new();
        let mut start = 0u16;
        loop {
            let reply = self
                .get_history_transaction_data(date, market, code, start, page)
                .await?;
            let count = reply.count;
            let mut merged = reply.list;
            merged.extend(out);
            out = merged;
            if count < page {
                break;
            }
            start = start.saturating_add(page);
        }
        Ok(out)
    }

    /// Index info.
    pub async fn stock_index_info(&self, market: u8, code: &str) -> Result<GetIndexInfoReply> {
        self.get_index_info(market, code).await
    }

    /// Index momentum values.
    pub async fn stock_index_momentum(&self, market: u8, code: &str) -> Result<Vec<i64>> {
        Ok(self.get_index_momentum(market, code).await?.values)
    }

    /// Volume profile with turnover correction.
    pub async fn stock_volume_profile(
        &self,
        market: u8,
        code: &str,
    ) -> Result<GetVolumeProfileReply> {
        let mut reply = self.get_volume_profile(market, code).await?;
        if let Some(shares) = self
            .load_float_shares_map(&[(market, code.to_string())])
            .await
            .get(&(market, code.to_string()))
            .copied()
        {
            if shares > 0.0 {
                reply.turnover = round2(reply.vol as f64 * 10000.0 / shares);
            }
        }
        Ok(reply)
    }

    /// Downloads a full remote file in chunks.
    pub async fn download_full_file(&self, filename: &str, size: u32) -> Result<Vec<u8>> {
        let limit = if size == 0 {
            self.get_file_meta(filename)
                .await
                .map(|meta| meta.size)
                .unwrap_or(0)
        } else {
            size
        };
        let mut result = Vec::new();
        let mut downloaded = 0u32;
        loop {
            let reply = self
                .download_file(
                    filename,
                    downloaded,
                    u32::from(gotdx_types::constants::DefaultDownloadSize),
                )
                .await?;
            if reply.size == 0 {
                break;
            }
            result.extend_from_slice(&reply.data);
            downloaded = downloaded.saturating_add(reply.size);
            if limit != 0 && downloaded >= limit {
                break;
            }
        }
        Ok(result)
    }

    /// Downloads a full block file and returns its bytes.
    pub async fn get_block_file(&self, filename: &str) -> Result<Vec<u8>> {
        let meta = self.get_file_meta(filename).await?;
        self.download_full_file(filename, meta.size).await
    }

    /// Downloads a pipe-delimited table file.
    pub async fn get_table_file(&self, filename: &str) -> Result<Vec<Vec<String>>> {
        let content = self.download_full_file(filename, 0).await?;
        Ok(parse_table(&String::from_utf8_lossy(&content)))
    }

    /// Downloads and parses a CSV file.
    pub async fn get_csv_file(&self, filename: &str) -> Result<Vec<Vec<String>>> {
        let content = self.download_full_file(filename, 0).await?;
        Ok(parse_csv(&String::from_utf8_lossy(&content)))
    }

    /// Downloads and flattens a block file.
    pub async fn get_parsed_block_file(&self, filename: &str) -> Result<Vec<BlockFlatItem>> {
        let content = self.get_block_file(filename).await?;
        parse_block_flat(&content)
    }

    /// Downloads and groups a block file.
    pub async fn get_grouped_block_file(&self, filename: &str) -> Result<Vec<BlockGroup>> {
        let content = self.get_block_file(filename).await?;
        parse_block_groups(&content)
    }

    /// Alias of [`Client::get_parsed_block_file`].
    pub async fn stock_block(&self, filename: &str) -> Result<Vec<BlockFlatItem>> {
        self.get_parsed_block_file(filename).await
    }

    /// Alias of [`Client::get_grouped_block_file`].
    pub async fn stock_grouped_block(&self, filename: &str) -> Result<Vec<BlockGroup>> {
        self.get_grouped_block_file(filename).await
    }

    /// Feature452 experimental records.
    pub async fn stock_feature452(
        &self,
        start: u32,
        count: u32,
    ) -> Result<Vec<gotdx_proto::protocols::SecurityFeature452Item>> {
        Ok(self.get_security_feature452(start, count).await?.list)
    }

    /// Offset-encoded K-lines with turnover correction.
    #[allow(clippy::too_many_arguments)]
    pub async fn stock_kline_offset(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
        times: u16,
        adjust: u16,
    ) -> Result<Vec<SecurityBar>> {
        let reply = self
            .get_security_bars_offset(category, market, code, start, count, times, adjust)
            .await?;
        let mut list = reply.list;
        apply_turnover_to_bars(
            &mut list,
            self.load_float_shares_map(&[(market, code.to_string())])
                .await
                .get(&(market, code.to_string()))
                .copied()
                .unwrap_or(0.0),
        );
        Ok(list)
    }

    /// Direction-aware historical transactions for one page.
    pub async fn stock_history_transaction_with_trans(
        &self,
        date: u32,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<GetHistoryTransactionDataWithTransReply> {
        self.get_history_transaction_data_with_trans(date, market, code, start, count)
            .await
    }

    /// Direction-aware historical transactions, all pages.
    pub async fn stock_history_full_transaction_with_trans(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<Vec<gotdx_proto::protocols::HistoryTransactionDataWithTrans>> {
        let page = 600u16;
        let mut out = Vec::new();
        let mut start = 0u16;
        loop {
            let reply = self
                .get_history_transaction_data_with_trans(date, market, code, start, page)
                .await?;
            let count = reply.count;
            let mut merged = reply.list;
            merged.extend(out);
            out = merged;
            if count < page {
                break;
            }
            start = start.saturating_add(page);
        }
        Ok(out)
    }

    async fn execute_raw_protocol(
        &self,
        protocol: &impl gotdx_proto::protocols::Protocol<Reply = RawDataReply>,
    ) -> Result<RawDataReply> {
        self.execute(protocol).await
    }

    #[allow(non_snake_case)]
    pub async fn GetTodoB(&self) -> Result<RawDataReply> {
        self.main_todo_b().await
    }

    #[allow(non_snake_case)]
    pub async fn GetTodoFDE(&self) -> Result<RawDataReply> {
        self.main_todo_fde().await
    }

    #[allow(non_snake_case)]
    pub async fn GetClient264B(&self) -> Result<RawDataReply> {
        self.main_client_264b().await
    }

    #[allow(non_snake_case)]
    pub async fn GetClient26AC(&self) -> Result<RawDataReply> {
        self.main_client_26ac().await
    }

    #[allow(non_snake_case)]
    pub async fn GetClient26AD(&self) -> Result<RawDataReply> {
        self.main_client_26ad().await
    }

    #[allow(non_snake_case)]
    pub async fn GetClient26AE(&self) -> Result<RawDataReply> {
        self.main_client_26ae().await
    }

    #[allow(non_snake_case)]
    pub async fn GetClient26B1(&self) -> Result<RawDataReply> {
        self.main_client_26b1().await
    }

    #[allow(non_snake_case)]
    pub async fn GetHistoryTickChart(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<Vec<HistoryMinuteTimeData>> {
        self.stock_history_tick_chart(date, market, code).await
    }

    pub async fn main_todo_b(&self) -> Result<RawDataReply> {
        let protocol = gotdx_proto::protocols::todo_b();
        self.execute_raw_protocol(&protocol).await
    }

    pub async fn main_todo_fde(&self) -> Result<RawDataReply> {
        let protocol = gotdx_proto::protocols::todo_fde();
        self.execute_raw_protocol(&protocol).await
    }

    pub async fn main_client_264b(&self) -> Result<RawDataReply> {
        let protocol = gotdx_proto::protocols::client_264b();
        self.execute_raw_protocol(&protocol).await
    }

    pub async fn main_client_26ac(&self) -> Result<RawDataReply> {
        let protocol = gotdx_proto::protocols::client_26ac();
        self.execute_raw_protocol(&protocol).await
    }

    pub async fn main_client_26ad(&self) -> Result<RawDataReply> {
        let protocol = gotdx_proto::protocols::client_26ad();
        self.execute_raw_protocol(&protocol).await
    }

    pub async fn main_client_26ae(&self) -> Result<RawDataReply> {
        let protocol = gotdx_proto::protocols::client_26ae();
        self.execute_raw_protocol(&protocol).await
    }

    pub async fn main_client_26b1(&self) -> Result<RawDataReply> {
        let protocol = gotdx_proto::protocols::client_26b1();
        self.execute_raw_protocol(&protocol).await
    }

    /// Reconstructs the missing 09:30 one-minute bar for 1-minute/ExHQ
    /// categories, mirroring Go `StockKLine930`. Errors are reported as `Err`
    /// but, like Go, a missing heartbeat/transaction simply leaves the list
    /// unchanged.
    pub async fn stock_kline_930(
        &self,
        category: u16,
        market: u8,
        code: &str,
        reply: &mut gotdx_proto::protocols::GetSecurityBarsReply,
    ) -> Result<()> {
        if category != 1 && category != 7 {
            return Ok(());
        }
        let Some(info) = self.get_server_heartbeat().await.ok() else {
            return Ok(());
        };
        let target = NaiveTime::from_hms_opt(9, 31, 0).expect("valid");
        let mut list = Vec::with_capacity(reply.list.len() + 1);
        for mut bar in reply.list.drain(..) {
            if bar.date_time.time() == target {
                let date_num = format!(
                    "{:04}{:02}{:02}",
                    bar.date_time.year(),
                    bar.date_time.month(),
                    bar.date_time.day()
                )
                .parse::<u32>()
                .unwrap_or(0);
                let first = if date_num == info.date {
                    self.stock_full_transaction(market, code)
                        .await
                        .ok()
                        .and_then(|items| items.first().map(|item| (item.price, item.vol)))
                } else {
                    self.stock_history_full_transaction(date_num, market, code)
                        .await
                        .ok()
                        .and_then(|items| items.first().map(|item| (item.price, item.vol)))
                };
                if let Some((price, vol)) = first {
                    let dt = bar
                        .date_time
                        .date()
                        .and_hms_opt(9, 30, 0)
                        .unwrap_or(bar.date_time);
                    let mut built = SecurityBar {
                        open: price,
                        high: price,
                        low: price,
                        close: price,
                        pre_close: bar.pre_close,
                        vol: vol as f64,
                        amount: vol as f64 * price * 100.0,
                        year: dt.year(),
                        month: dt.month() as i32,
                        day: dt.day() as i32,
                        hour: 9,
                        minute: 30,
                        date_time: dt,
                        ..Default::default()
                    };
                    built.rise_rate = built.rise_rate();
                    built.rise_price = built.rise_price();
                    list.push(built);
                    bar.pre_close = price;
                }
            }
            list.push(bar);
        }
        reply.count = list.len() as u16;
        reply.list = list;
        Ok(())
    }

    /// Go-compatible alias of [`Client::stock_kline_930`].
    #[allow(non_snake_case)]
    pub async fn StockKLine930(
        &self,
        category: u16,
        market: u8,
        code: &str,
        reply: &mut gotdx_proto::protocols::GetSecurityBarsReply,
    ) -> Result<()> {
        self.stock_kline_930(category, market, code, reply).await
    }

    /// Returns F10 categories for one security.
    pub async fn stock_company_categories(
        &self,
        market: u8,
        code: &str,
    ) -> Result<Vec<CompanyCategory>> {
        Ok(self.get_company_categories(market, code).await?.categories)
    }

    /// Aggregated F10 bundle: sections (hard error on any failure), plus
    /// best-effort XDXR and finance data.
    #[allow(non_snake_case)]
    pub async fn GetCompanyInfo(&self, market: u8, code: &str) -> Result<CompanyInfoBundle> {
        self.stock_f10(market, code).await
    }

    pub async fn stock_f10(&self, market: u8, code: &str) -> Result<CompanyInfoBundle> {
        let categories = self.get_company_categories(market, code).await?;
        let mut sections = Vec::with_capacity(categories.categories.len());
        for category in &categories.categories {
            let content = self
                .get_company_content(
                    market,
                    code,
                    &category.filename,
                    category.start,
                    category.length,
                )
                .await?;
            sections.push(CompanyInfoSection {
                name: category.name.clone(),
                content: content.content,
            });
        }
        let xdxr = self
            .get_xdxr_info(market, code)
            .await
            .map(|reply| reply.list)
            .unwrap_or_default();
        let finance = self.get_finance_info(market, code).await.ok();
        Ok(CompanyInfoBundle {
            sections,
            xdxr,
            finance,
        })
    }

    /// Returns dividend / share-change history.
    pub async fn stock_xdxr(&self, market: u8, code: &str) -> Result<Vec<XDXRItem>> {
        Ok(self.get_xdxr_info(market, code).await?.list)
    }

    /// Auction records for one page.
    pub async fn stock_auction(
        &self,
        market: u8,
        code: &str,
        start: u32,
        count: u32,
    ) -> Result<Vec<AuctionData>> {
        Ok(self.get_auction(market, code, start, count).await?.list)
    }

    /// All auction records, newest page prepended.
    pub async fn stock_full_auction(&self, market: u8, code: &str) -> Result<Vec<AuctionData>> {
        let page = 50u32;
        let mut out = Vec::new();
        let mut start = 0u32;
        loop {
            let reply = self.get_auction(market, code, start, page).await?;
            let count = reply.count;
            let mut merged = reply.list;
            merged.extend(out);
            out = merged;
            if u32::from(count) < page {
                break;
            }
            start = start.saturating_add(page);
        }
        Ok(out)
    }

    /// Top-board rankings.
    pub async fn stock_top_board(&self, category: u8, size: u8) -> Result<GetTopBoardReply> {
        self.get_top_board(category, size).await
    }

    /// Unusual-event monitoring list.
    pub async fn stock_unusual(
        &self,
        market: u8,
        start: u32,
        count: u32,
    ) -> Result<Vec<UnusualData>> {
        Ok(self.get_unusual(market, start, count).await?.list)
    }

    /// Chart-sampling price curve.
    pub async fn stock_chart_sampling(&self, market: u8, code: &str) -> Result<Vec<f64>> {
        Ok(self.get_chart_sampling(market, code).await?.prices)
    }

    /// Encrypted quote snapshots.
    pub async fn stock_quotes_encrypt(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<Vec<EncryptedQuoteItem>> {
        Ok(self.get_quotes_encrypt(markets, codes).await?.list)
    }

    /// Old-format security list.
    pub async fn stock_list_old(&self, market: u8, start: u16) -> Result<Vec<Security>> {
        Ok(self.get_security_list_old(market, start).await?.list)
    }

    /// Historical order-book levels.
    pub async fn stock_history_orders(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<GetHistoryOrdersReply> {
        self.get_history_orders(date, market, code).await
    }

    /// Historical order-book levels as a list.
    pub async fn stock_history_orders_list(
        &self,
        date: u32,
        market: u8,
        code: &str,
    ) -> Result<Vec<HistoryOrderData>> {
        Ok(self.get_history_orders(date, market, code).await?.list)
    }

    /// Returns K-line data with turnover (no 09:30 reconstruction yet).
    pub async fn stock_full_kline(
        &self,
        category: u16,
        market: u8,
        code: &str,
        times: u16,
        adjust: u16,
    ) -> Result<Vec<SecurityBar>> {
        self.stock_full_kline_until(category, market, code, times, adjust, |_| false)
            .await
    }

    /// Returns index bars for a page.
    pub async fn stock_index_bars(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<GetIndexBarsReply> {
        self.get_index_bars(category, market, code, start, count)
            .await
    }

    /// Alias returning the detailed quote list.
    pub async fn stock_quotes_detail_raw(
        &self,
        markets: &[u8],
        codes: &[&str],
    ) -> Result<GetSecurityQuotesReply> {
        self.get_security_quotes(markets, codes).await
    }

    /// Alias returning the sorted quote-list reply.
    pub async fn stock_quotes_list_raw(
        &self,
        category: u8,
        start: u16,
        count: u16,
        sort_type: u16,
        reverse: bool,
        filter: u16,
    ) -> Result<GetQuotesListReply> {
        self.get_quotes_list(category, start, count, sort_type, reverse, filter)
            .await
    }

    /// Alias returning the batch quote reply.
    pub async fn stock_quotes_raw(&self, markets: &[u8], codes: &[&str]) -> Result<GetQuotesReply> {
        self.get_quotes(markets, codes).await
    }

    /// Alias returning the K-line reply.
    #[allow(clippy::too_many_arguments)]
    pub async fn stock_kline_raw(
        &self,
        category: u16,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
        times: u16,
        adjust: u16,
    ) -> Result<GetSecurityBarsReply> {
        self.get_kline(category, market, code, start, count, times, adjust)
            .await
    }

    /// Alias returning today's transaction reply.
    pub async fn stock_transaction_raw(
        &self,
        market: u8,
        code: &str,
        start: u16,
        count: u16,
    ) -> Result<GetTransactionDataReply> {
        self.get_transaction_data(market, code, start, count).await
    }
}

async fn decorate_quote_list(
    client: &Client,
    mut list: Vec<QuoteListItem>,
) -> Result<Vec<QuoteListItem>> {
    let keys: Vec<Key> = list
        .iter()
        .map(|item| (item.market, item.code.clone()))
        .collect();
    let decimals = client.load_decimal_map(&keys).await;
    let shares = client.load_float_shares_map(&keys).await;
    apply_decimal_to_quote_list(&mut list, &decimals);
    apply_turnover_to_quote_list(&mut list, &shares);
    Ok(list)
}

fn decimal_price_factor(decimal: i8, current_divisor: f64) -> f64 {
    if !(0..=8).contains(&decimal) {
        return 1.0;
    }
    let divisor = 10f64.powi(i32::from(decimal));
    if divisor == 0.0 {
        return 1.0;
    }
    current_divisor / divisor
}

fn apply_decimal_to_security_quotes(items: &mut [SecurityQuote], decimals: &HashMap<Key, i8>) {
    for item in items.iter_mut() {
        let Some(decimal) = decimals.get(&(item.market, item.code.clone())) else {
            continue;
        };
        let factor = decimal_price_factor(*decimal, 100.0);
        if factor == 1.0 {
            continue;
        }
        item.close *= factor;
        item.price *= factor;
        item.pre_close *= factor;
        item.open *= factor;
        item.high *= factor;
        item.low *= factor;
        item.neg_price *= factor;
        for level in &mut item.bid_levels {
            level.price *= factor;
        }
        for level in &mut item.ask_levels {
            level.price *= factor;
        }
        item.bid1 *= factor;
        item.bid2 *= factor;
        item.bid3 *= factor;
        item.bid4 *= factor;
        item.bid5 *= factor;
        item.ask1 *= factor;
        item.ask2 *= factor;
        item.ask3 *= factor;
        item.ask4 *= factor;
        item.ask5 *= factor;
    }
}

fn apply_decimal_to_quote_list(items: &mut [QuoteListItem], decimals: &HashMap<Key, i8>) {
    for item in items.iter_mut() {
        let Some(decimal) = decimals.get(&(item.market, item.code.clone())) else {
            continue;
        };
        let factor = decimal_price_factor(*decimal, 100.0);
        if factor == 1.0 {
            continue;
        }
        item.close *= factor;
        item.price *= factor;
        item.pre_close *= factor;
        item.open *= factor;
        item.high *= factor;
        item.low *= factor;
        item.neg_price *= factor;
        for level in &mut item.bid_levels {
            level.price *= factor;
        }
        for level in &mut item.ask_levels {
            level.price *= factor;
        }
    }
}

fn apply_turnover_to_security_quotes(items: &mut [SecurityQuote], shares: &HashMap<Key, f64>) {
    for item in items.iter_mut() {
        if let Some(float_shares) = shares.get(&(item.market, item.code.clone())) {
            if *float_shares > 0.0 {
                item.turnover = round2(item.vol as f64 * 10000.0 / float_shares);
            }
        }
    }
}

fn apply_turnover_to_quote_list(items: &mut [QuoteListItem], shares: &HashMap<Key, f64>) {
    for item in items.iter_mut() {
        if let Some(float_shares) = shares.get(&(item.market, item.code.clone())) {
            if *float_shares > 0.0 {
                item.turnover = round2(item.vol as f64 * 10000.0 / float_shares);
            }
        }
    }
}

fn apply_turnover_to_bars(items: &mut [SecurityBar], float_shares: f64) {
    if float_shares <= 0.0 {
        return;
    }
    for item in items.iter_mut() {
        item.turnover = round2(item.vol * 100.0 / float_shares);
    }
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
